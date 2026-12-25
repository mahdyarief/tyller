//! `RemoteWorkspace`: the `Workspace` trait served by a `tyller-agent` at the
//! other end of a byte stream.
//!
//! Calls are synchronous for the caller and concurrent on the wire: each call
//! takes an id, writes its request, and waits for the reply that one reader
//! thread routes back to it. A call gives up at its deadline (and tells the
//! agent to stop). When the stream ends or breaks, every waiting call and
//! every later one fails with `ConnectionAborted`.
//!
//! Terminals (`pty_open`) get their output as `PtyEvent`s on a channel of
//! their own, which the reader thread only feeds; the agent stops reading a
//! terminal while `PTY_WINDOW` bytes of it are uncredited (`pty_credit`), so
//! a channel holds at most that much. When the stream ends, every open
//! terminal gets an `Exit` with the reason. A host's terminal can speak before
//! the reply that names it; those first frames wait for `pty_open` to return.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tyller_workspace_core::confined::{ConfinedError, ConfinedOutcome, ConfinedRead};
use tyller_workspace_core::env::WorkspaceEnv;
use tyller_workspace_core::exec::capture::Captured;
use tyller_workspace_core::exec::ExecSpec;
use tyller_workspace_core::grep::{GlobRequest, GlobResponse, GrepRequest, GrepResponse};
use tyller_workspace_core::index::FileIndex;
use tyller_workspace_core::workspace::{
    DirEntry, Meta, ReadOutcome, ReadRequest, Workspace, WriteOutcome,
};

use crate::frame::{read_frame, write_frame, FrameError, MAX_FRAME};
use crate::handshake::{
    negotiate, Hello, Session, CAP_HOST, CAP_HOST_DETACHED, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY,
    CAP_WORKSPACE,
};
use crate::message::{
    decode, encode, Browse, Call, CallId, Envelope, PtyId, PtySpec, Reply, WireError, WireExecSpec,
    PTY_CHUNK, PTY_WINDOW,
};

/// The largest file an upload sends: one `WriteAtomic` frame, with room
/// for the envelope under `MAX_FRAME` (32 MiB).
pub const MAX_UPLOAD_FILE: u64 = 30 * 1024 * 1024;
const _: () = assert!((MAX_UPLOAD_FILE as usize) < MAX_FRAME);

#[derive(Clone, Debug)]
pub struct Options {
    pub program: String,
    pub version: String,
    /// How long to wait for the agent's `Hello` and for `SetRoots`.
    pub connect_timeout: Duration,
    /// The deadline of a file operation.
    pub call_timeout: Duration,
    /// The deadline of a walk: grep, glob, listing files.
    pub walk_timeout: Duration,
    /// How often a waiting walk checks whether its caller cancelled it.
    pub poll: Duration,
    /// Capabilities this client needs from the peer beyond
    /// `workspace.v1`. The version is never compared: a host one release
    /// older keeps serving as long as it offers what is required
    /// (`host.v1`, ...), which is what Task 4.8 buys.
    pub required: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            program: "tyller".into(),
            version: String::new(),
            connect_timeout: Duration::from_secs(15),
            call_timeout: Duration::from_secs(60),
            walk_timeout: Duration::from_secs(600),
            poll: Duration::from_millis(50),
            required: Vec::new(),
        }
    }
}

type Waiter = mpsc::Sender<Result<Reply, WireError>>;

/// What a terminal on the server sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyEvent {
    /// Output; credit it back (`pty_credit`) once it is consumed.
    Data(Vec<u8>),
    /// The last event: the process ended (`code`), or the terminal was
    /// ended (`reason`: closed, the session or the connection ended).
    Exit {
        code: Option<u32>,
        reason: Option<String>,
    },
}

/// What the reader thread shares with callers. It holds no writer, so
/// dropping the `RemoteWorkspace` closes the agent's input.
#[derive(Default)]
struct Shared {
    calls: Mutex<HashMap<CallId, Waiter>>,
    pings: Mutex<HashMap<u64, mpsc::Sender<()>>>,
    /// Why the connection ended; set once, before the waiters are dropped.
    closed: Mutex<Option<String>>,
    /// Gets each `Changed` the agent pushes.
    on_changed: Mutex<Option<OnChanged>>,
    ptys: Mutex<Ptys>,
}

/// Ids held beyond one per outstanding open: frames of a terminal that was
/// just detached may still be on their way.
const MAX_STRAY_PTYS: usize = 16;

#[derive(Default)]
struct Ptys {
    /// Open terminals' channels.
    open: HashMap<PtyId, mpsc::Sender<PtyEvent>>,
    /// How many `pty_open` calls are waiting.
    opening: usize,
    /// What arrived for ids no channel has yet, while an open is waiting: a
    /// host picks the id, and the terminal's first frames can overtake the
    /// reply that names it.
    early: HashMap<PtyId, Early>,
}

#[derive(Default)]
struct Early {
    bytes: Vec<u8>,
    exit: Option<PtyEvent>,
}

impl Ptys {
    fn data(&mut self, id: PtyId, bytes: Vec<u8>) {
        if let Some(pty) = self.open.get(&id) {
            let _ = pty.send(PtyEvent::Data(bytes));
        } else if let Some(early) = self.early(id) {
            // Nothing is credited yet, so a new terminal never sends more.
            if early.bytes.len() + bytes.len() <= PTY_WINDOW as usize {
                early.bytes.extend(bytes);
            }
        }
    }

    fn exit(&mut self, id: PtyId, exit: PtyEvent) {
        if let Some(pty) = self.open.remove(&id) {
            let _ = pty.send(exit);
        } else if let Some(early) = self.early(id) {
            early.exit = Some(exit);
        }
    }

    fn early(&mut self, id: PtyId) -> Option<&mut Early> {
        let room = self.early.len() < self.opening + MAX_STRAY_PTYS;
        if self.opening == 0 || !(room || self.early.contains_key(&id)) {
            return None;
        }
        Some(self.early.entry(id).or_default())
    }
}

/// Receives the paths of an `Envelope::Changed`, on the reader thread: it
/// must only hand them off.
pub type OnChanged = Arc<dyn Fn(Vec<String>) + Send + Sync>;

impl Shared {
    fn close(&self, why: String) {
        self.closed.lock().unwrap().get_or_insert(why);
        // Dropping the senders wakes every waiter with `Disconnected`.
        self.calls.lock().unwrap().clear();
        self.pings.lock().unwrap().clear();
        let reason = self.aborted().to_string();
        for (_, pty) in self.ptys.lock().unwrap().open.drain() {
            let _ = pty.send(PtyEvent::Exit {
                code: None,
                reason: Some(reason.clone()),
            });
        }
    }

    /// Ends one waiting `pty_open`. A terminal that `opened` gets what came
    /// before its reply, then its live frames.
    fn finish_open(&self, opened: Option<(PtyId, mpsc::Sender<PtyEvent>)>) {
        // Held to the end, so `close` cannot miss a channel added here.
        let closed = self.closed.lock().unwrap();
        let mut ptys = self.ptys.lock().unwrap();
        ptys.opening -= 1;
        if let Some((id, events)) = opened {
            let early = ptys.early.remove(&id).unwrap_or_default();
            for chunk in early.bytes.chunks(PTY_CHUNK) {
                let _ = events.send(PtyEvent::Data(chunk.to_vec()));
            }
            let exit = early.exit.or_else(|| {
                closed.is_some().then(|| PtyEvent::Exit {
                    code: None,
                    reason: Some(aborted(closed.clone()).to_string()),
                })
            });
            match exit {
                Some(exit) => {
                    let _ = events.send(exit);
                }
                None => {
                    ptys.open.insert(id, events);
                }
            }
        }
        if ptys.opening == 0 {
            ptys.early.clear();
        }
    }

    fn aborted(&self) -> io::Error {
        aborted(self.closed.lock().unwrap().clone())
    }
}

fn aborted(why: Option<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionAborted,
        format!(
            "the connection to the agent ended: {}",
            why.unwrap_or_else(|| "closed".into())
        ),
    )
}

pub struct RemoteWorkspace {
    env: WorkspaceEnv,
    session: Session,
    options: Options,
    writer: Mutex<Box<dyn Write + Send>>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
}

impl RemoteWorkspace {
    /// Exchanges `Hello`s, requires the workspace capability, and sets the
    /// roots the agent will confine this session to.
    pub fn connect(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        env: WorkspaceEnv,
        roots: Vec<String>,
        options: Options,
    ) -> io::Result<Self> {
        // Offer the host capabilities by default: negotiation only keeps
        // them when the peer offers them too, so a non-host agent still
        // negotiates workspace/pty only (and host calls stay refused).
        let mut offered: Vec<&str> = vec![
            CAP_WORKSPACE,
            CAP_PTY,
            crate::handshake::CAP_SHELLS,
            CAP_HOST,
            CAP_HOST_REPLAY,
            CAP_HOST_EXIT_MEMORY,
            CAP_HOST_DETACHED,
        ];
        offered.extend(options.required.iter().map(String::as_str));
        let ours = Hello::local(&options.program, &options.version, &offered);
        let mut writer: Box<dyn Write + Send> = Box::new(writer);
        send_on(&mut writer, &Envelope::Hello(ours.clone()))?;

        let shared = Arc::new(Shared::default());
        let (hello_tx, hello_rx) = mpsc::channel();
        {
            let shared = shared.clone();
            thread::Builder::new()
                .name("tyller-remote-reader".into())
                .spawn(move || read_loop(reader, &shared, hello_tx))?;
        }
        let theirs = match hello_rx.recv_timeout(options.connect_timeout) {
            Ok(Ok(hello)) => hello,
            Ok(Err(error)) => return Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the agent did not answer the handshake",
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(shared.aborted()),
        };
        let mut required: Vec<&str> = vec![CAP_WORKSPACE];
        required.extend(options.required.iter().map(String::as_str));
        let session = negotiate(&ours, &theirs, &required)
            .map_err(|e| io::Error::new(io::ErrorKind::Unsupported, e.to_string()))?;

        let workspace = Self {
            env,
            session,
            options,
            writer: Mutex::new(writer),
            shared,
            next_id: AtomicU64::new(1),
        };
        let deadline = workspace.options.connect_timeout;
        match workspace
            .call(Call::SetRoots { roots }, deadline, None)
            .map_err(io::Error::from)?
        {
            Reply::Unit => Ok(workspace),
            other => Err(unexpected(&other)),
        }
    }

    /// What was agreed with the agent, including its `Hello`.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Replaces the roots the agent confines this session to (an empty list
    /// refuses every path).
    pub fn set_roots(&self, roots: Vec<String>) -> io::Result<()> {
        let deadline = self.options.connect_timeout;
        match self
            .call(Call::SetRoots { roots }, deadline, None)
            .map_err(io::Error::from)?
        {
            Reply::Unit => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    pub fn shells(&self) -> io::Result<Vec<String>> {
        if !self.session.has(crate::handshake::CAP_SHELLS) {return Ok(Vec::new())}
        match self.op(Call::ListShells)? {
            Reply::Shells(paths) => Ok(paths),
            other=> Err(unexpected(&other)),
        }
    }

    /// The agent user's home directory, canonical.
    pub fn home(&self) -> io::Result<String> {
        match self.op(Call::Home)? {
            Reply::Path(home) => Ok(home),
            other => Err(unexpected(&other)),
        }
    }

    /// A directory's canonical path and its subdirectories' names, outside
    /// the roots (what a folder picker shows).
    pub fn browse_dirs(&self, path: &str) -> io::Result<Browse> {
        match self.op(Call::BrowseDirs { path: path.into() })? {
            Reply::Browse(browse) => Ok(browse),
            other => Err(unexpected(&other)),
        }
    }

    /// Replaces the watched set on the server (`Call::SetWatch`); changes
    /// arrive at the `on_changed` callback.
    pub fn set_watch(&self, dirs: Vec<String>, files: Vec<String>) -> io::Result<()> {
        match self.op(Call::SetWatch { dirs, files })? {
            Reply::Unit => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    /// Where the agent's `Changed` pushes go from now on.
    pub fn on_changed(&self, callback: OnChanged) {
        *self.shared.on_changed.lock().unwrap() = Some(callback);
    }

    /// Starts a terminal on the server; returns its id, the program it runs
    /// and its events, including any that arrived before the reply.
    pub fn pty_open(&self, spec: PtySpec) -> io::Result<(PtyId, String, mpsc::Receiver<PtyEvent>)> {
        if !self.session.has(CAP_PTY) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the agent on this server does not run terminals",
            ));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.register(|shared| shared.ptys.lock().unwrap().opening += 1)?;
        match self.op(Call::PtyOpen { id, spec }) {
            Ok(Reply::PtyOpened {
                program,
                id: given,
            }) => {
                // A host mints the id; a connection-scoped agent keeps the
                // one the client chose.
                let id = given.unwrap_or(id);
                self.shared.finish_open(Some((id, tx)));
                Ok((id, program, rx))
            }
            Ok(other) => {
                self.shared.finish_open(None);
                let _ = self.send(&Envelope::PtyClose { id });
                Err(unexpected(&other))
            }
            Err(error) => {
                self.shared.finish_open(None);
                Err(error)
            }
        }
    }

    /// Keystrokes (or a paste, sent in frames of at most `PTY_CHUNK`).
    pub fn pty_write(&self, id: PtyId, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(PTY_CHUNK) {
            self.send(&Envelope::PtyWrite {
                id,
                bytes: chunk.to_vec(),
            })?;
        }
        Ok(())
    }

    pub fn pty_resize(&self, id: PtyId, cols: u16, rows: u16) -> io::Result<()> {
        self.send(&Envelope::PtyResize { id, cols, rows })
    }

    /// Gives back `bytes` of the terminal's window once they are consumed.
    pub fn pty_credit(&self, id: PtyId, bytes: u64) -> io::Result<()> {
        self.send(&Envelope::PtyCredit { id, bytes })
    }

    /// Kills the terminal's process; its `Exit` still arrives. Works in
    /// both modes: a stdio agent serves `PtyClose` too (closing a terminal
    /// it opened for this connection); host-mode list/attach/detach are
    /// the operations gated on `host.v1`.
    pub fn pty_close(&self, id: PtyId) -> io::Result<()> {
        self.send(&Envelope::PtyClose { id })
    }

    /// Conditional detached close; unsupported hosts fail closed through the
    /// normal protocol error path, with no ordinary-close fallback.
    pub fn pty_close_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: String,
    ) -> io::Result<()> {
        match self.op(Call::PtyCloseDetached { id, started_ms, instance })? {
            Reply::Unit => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    fn require_host(&self) -> io::Result<()> {
        if self.session.has(CAP_HOST) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the agent on this server does not run the host protocol (host.v1)",
            ))
        }
    }

    /// The host's terminals (protocol 5, `host.v1`).
    pub fn host_list(&self) -> io::Result<Vec<crate::message::PtyInfo>> {
        self.require_host()?;
        match self.op(Call::HostList)? {
            Reply::HostPtys(ptys) => Ok(ptys),
            other => Err(unexpected(&other)),
        }
    }

    /// Attaches to a host terminal from `after_seq` (0: everything retained);
    /// returns the snapshot, and live events keep arriving on the channel
    /// registered by `pty_attach_events`.
    pub fn pty_attach(&self, id: PtyId, after_seq: u64) -> io::Result<crate::message::PtySnapshot> {
        self.require_host()?;
        match self.op(Call::PtyAttach { id, after_seq })? {
            Reply::PtySnapshot(snapshot) => Ok(snapshot),
            other => Err(unexpected(&other)),
        }
    }

    /// Claims a detached session exclusively using its stable identity.
    pub fn pty_attach_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: String,
        after_seq: u64,
    ) -> io::Result<crate::message::PtySnapshot> {
        self.require_host()?;
        match self.op(Call::PtyAttachDetached { id, started_ms, instance, after_seq })? {
            Reply::PtySnapshot(snapshot) => Ok(snapshot),
            other => Err(unexpected(&other)),
        }
    }

    /// Claims the size for this client (protocol 5).
    pub fn pty_claim_size(&self, id: PtyId, cols: u16, rows: u16) -> io::Result<crate::message::PtySizeReply> {
        match self.op(Call::PtyClaimSize { id, cols, rows })? {
            Reply::PtySize(reply) => Ok(reply),
            other => Err(unexpected(&other)),
        }
    }

    /// Stops expecting frames for a terminal; the shell keeps running.
    pub fn pty_detach(&self, id: PtyId) -> io::Result<()> {
        self.require_host()?;
        self.send(&Envelope::PtyDetach { id })?;
        self.shared.ptys.lock().unwrap().open.remove(&id);
        Ok(())
    }

    /// The channel live events for `id` arrive on; call before `pty_attach`
    /// so no `PtyData` is missed between the snapshot and registration.
    /// (The protocol client registers channels in `pty_open`; an attach to
    /// an existing terminal registers here.)
    pub fn pty_attach_events(&self, id: PtyId) -> io::Result<mpsc::Receiver<PtyEvent>> {
        self.require_host()?;
        let (tx, rx) = mpsc::channel();
        self.register(|shared| shared.ptys.lock().unwrap().open.insert(id, tx))?;
        Ok(rx)
    }

    /// Whether the stream has ended; every call fails from then on.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.lock().unwrap().is_some()
    }

    /// Round-trip time to the agent, or an error if it does not answer
    /// within `timeout`.
    pub fn ping(&self, timeout: Duration) -> io::Result<Duration> {
        let nonce = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.register(|shared| shared.pings.lock().unwrap().insert(nonce, tx))?;
        let started = Instant::now();
        if let Err(error) = self.send(&Envelope::Ping { nonce }) {
            self.shared.pings.lock().unwrap().remove(&nonce);
            return Err(error);
        }
        match rx.recv_timeout(timeout) {
            Ok(()) => Ok(started.elapsed()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.shared.pings.lock().unwrap().remove(&nonce);
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the agent did not answer a ping",
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(self.shared.aborted()),
        }
    }

    /// Adds a waiter unless the connection has already ended, checked under
    /// the same lock `close` takes, so no waiter is left behind.
    fn register<T>(&self, insert: impl FnOnce(&Shared) -> T) -> io::Result<()> {
        let closed = self.shared.closed.lock().unwrap();
        if closed.is_some() {
            drop(closed);
            return Err(self.shared.aborted());
        }
        insert(&self.shared);
        drop(closed);
        Ok(())
    }

    /// Sends `call` and waits for its reply until `deadline` passes. With
    /// `cancel`, a walk polls it and asks the agent to stop when it turns
    /// true, then still waits for the (cancelled) reply.
    fn call(
        &self,
        call: Call,
        deadline: Duration,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<Reply, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let body = encode(&Envelope::Request { id, call })
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        if body.len() > MAX_FRAME {
            return Err(CallError::Transport(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the request is {} bytes, over the {MAX_FRAME}-byte frame limit",
                    body.len()
                ),
            )));
        }
        let (tx, rx) = mpsc::channel();
        self.register(|shared| shared.calls.lock().unwrap().insert(id, tx))?;
        if let Err(error) = self.write_body(&body) {
            self.shared.calls.lock().unwrap().remove(&id);
            return Err(error.into());
        }

        let until = Instant::now() + deadline;
        let mut cancelled = false;
        loop {
            let now = Instant::now();
            if now >= until {
                self.shared.calls.lock().unwrap().remove(&id);
                let _ = self.send(&Envelope::Cancel { id });
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("the agent did not answer within {deadline:?}"),
                )
                .into());
            }
            let wait = match cancel {
                Some(_) => self.options.poll.min(until - now),
                None => until - now,
            };
            match rx.recv_timeout(wait) {
                Ok(Ok(reply)) => return Ok(reply),
                Ok(Err(error)) => return Err(CallError::Agent(error)),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(self.shared.aborted().into())
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(cancel) = cancel {
                        if !cancelled && cancel() {
                            cancelled = true;
                            let _ = self.send(&Envelope::Cancel { id });
                        }
                    }
                }
            }
        }
    }

    fn send(&self, envelope: &Envelope) -> io::Result<()> {
        let body = encode(envelope)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        self.write_body(&body)
    }

    fn write_body(&self, body: &[u8]) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap();
        write_frame(&mut *writer, body, MAX_FRAME).map_err(|error| {
            let why = error.to_string();
            self.shared.close(format!("cannot write: {why}"));
            self.shared.aborted()
        })
    }

    fn op(&self, call: Call) -> io::Result<Reply> {
        self.call(call, self.options.call_timeout, None)
            .map_err(io::Error::from)
    }
}

/// How a call failed: the agent answered with an error, or the call never
/// got an answer (deadline, broken connection, a request too large).
enum CallError {
    Agent(WireError),
    Transport(io::Error),
}

impl From<io::Error> for CallError {
    fn from(error: io::Error) -> Self {
        Self::Transport(error)
    }
}

impl From<CallError> for io::Error {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Agent(error) => error.into_io(),
            CallError::Transport(error) => error,
        }
    }
}

fn unexpected(reply: &Reply) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the agent answered with an unexpected reply: {reply:?}"),
    )
}

fn send_on(writer: &mut Box<dyn Write + Send>, envelope: &Envelope) -> io::Result<()> {
    let body =
        encode(envelope).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    write_frame(writer, &body, MAX_FRAME).map_err(frame_error)
}

fn frame_error(error: FrameError) -> io::Error {
    match error {
        FrameError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
    }
}

/// Reads the agent's `Hello`, hands it over, then routes every reply to its
/// waiter until the stream ends.
fn read_loop(mut reader: impl Read, shared: &Shared, hello: mpsc::Sender<io::Result<Hello>>) {
    let next = |reader: &mut dyn Read| -> io::Result<Option<Envelope>> {
        match read_frame(&mut &mut *reader, MAX_FRAME).map_err(frame_error)? {
            Some(body) => decode(&body)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            None => Ok(None),
        }
    };
    match next(&mut reader) {
        Ok(Some(Envelope::Hello(theirs))) => {
            let _ = hello.send(Ok(theirs));
        }
        Ok(Some(other)) => {
            let why = format!("the agent did not start with Hello: {other:?}");
            shared.close(why.clone());
            let _ = hello.send(Err(io::Error::new(io::ErrorKind::InvalidData, why)));
            return;
        }
        Ok(None) => {
            shared.close("the agent closed the stream before its Hello".into());
            return;
        }
        Err(error) => {
            shared.close(error.to_string());
            let _ = hello.send(Err(error));
            return;
        }
    }
    drop(hello);
    loop {
        match next(&mut reader) {
            Ok(Some(Envelope::Response { id, result })) => {
                // Absent when the caller gave up (deadline); dropped then.
                if let Some(waiter) = shared.calls.lock().unwrap().remove(&id) {
                    let _ = waiter.send(result);
                }
            }
            Ok(Some(Envelope::Pong { nonce })) => {
                if let Some(waiter) = shared.pings.lock().unwrap().remove(&nonce) {
                    let _ = waiter.send(());
                }
            }
            Ok(Some(Envelope::Changed { paths })) => {
                let callback = shared.on_changed.lock().unwrap().clone();
                if let Some(callback) = callback {
                    callback(paths);
                }
            }
            Ok(Some(Envelope::PtyData { id, bytes, .. })) => {
                shared.ptys.lock().unwrap().data(id, bytes);
            }
            Ok(Some(Envelope::PtyExit { id, code, reason })) => {
                let exit = PtyEvent::Exit { code, reason };
                shared.ptys.lock().unwrap().exit(id, exit);
            }
            Ok(Some(other)) => {
                shared.close(format!("unexpected message from the agent: {other:?}"));
                return;
            }
            Ok(None) => {
                shared.close("the agent closed the stream".into());
                return;
            }
            Err(error) => {
                shared.close(error.to_string());
                return;
            }
        }
    }
}

macro_rules! expect {
    ($reply:expr, $variant:ident) => {
        match $reply {
            Reply::$variant(value) => Ok(value),
            other => Err(unexpected(&other)),
        }
    };
}

fn unit(reply: Reply) -> io::Result<()> {
    match reply {
        Reply::Unit => Ok(()),
        other => Err(unexpected(&other)),
    }
}

impl Workspace for RemoteWorkspace {
    fn env(&self) -> &WorkspaceEnv {
        &self.env
    }

    fn metadata(&self, path: &str) -> io::Result<Meta> {
        let reply = self.op(Call::Metadata { path: path.into() })?;
        expect!(reply, Meta)
    }

    fn symlink_metadata(&self, path: &str) -> io::Result<Meta> {
        let reply = self.op(Call::SymlinkMetadata { path: path.into() })?;
        expect!(reply, Meta)
    }

    fn canonicalize(&self, path: &str) -> io::Result<String> {
        let reply = self.op(Call::Canonicalize { path: path.into() })?;
        expect!(reply, Path)
    }

    fn read_link(&self, path: &str) -> io::Result<String> {
        let reply = self.op(Call::ReadLink { path: path.into() })?;
        expect!(reply, Path)
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        let reply = self.op(Call::ReadDir { path: path.into() })?;
        expect!(reply, Entries)
    }

    fn read(&self, path: &str, request: ReadRequest) -> io::Result<ReadOutcome> {
        let reply = self.op(Call::Read {
            path: path.into(),
            request,
        })?;
        expect!(reply, Read)
    }

    fn read_confined(
        &self,
        path: &str,
        request: &ConfinedRead,
    ) -> Result<ConfinedOutcome, ConfinedError> {
        let call = Call::ReadConfined {
            path: path.into(),
            request: request.clone(),
        };
        match self.call(call, self.options.call_timeout, None) {
            Ok(Reply::Confined(outcome)) => Ok(outcome),
            Ok(other) => Err(ConfinedError::Io(unexpected(&other))),
            Err(CallError::Agent(error)) => Err(error.into_confined()),
            Err(CallError::Transport(error)) => Err(ConfinedError::Io(error)),
        }
    }

    fn write_atomic(&self, path: &str, bytes: &[u8]) -> io::Result<WriteOutcome> {
        let call = Call::WriteAtomic {
            path: path.into(),
            bytes: bytes.to_vec(),
        };
        let reply = self.op(call)?;
        expect!(reply, Written)
    }

    fn create_file(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::CreateFile { path: path.into() })?)
    }

    fn create_dir_all(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::CreateDirAll { path: path.into() })?)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        unit(self.op(Call::Rename {
            from: from.into(),
            to: to.into(),
        })?)
    }

    fn replace_file(&self, from: &str, to: &str) -> io::Result<()> {
        unit(self.op(Call::ReplaceFile {
            from: from.into(),
            to: to.into(),
        })?)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::RemoveFile { path: path.into() })?)
    }

    fn remove_dir_all(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::RemoveDirAll { path: path.into() })?)
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        let reply = self.op(Call::CopyFile {
            from: from.into(),
            to: to.into(),
        })?;
        expect!(reply, Copied)
    }

    /// An upload: staged on the server and published with a no-replace
    /// rename (`upload_item`). Each file crosses in one frame, so files are
    /// capped below the frame limit.
    fn import(
        &self,
        source: &Path,
        dest_dir: &str,
        rename_on_conflict: bool,
    ) -> io::Result<String> {
        tyller_workspace_core::import::upload_item(
            self,
            source,
            dest_dir,
            rename_on_conflict,
            MAX_UPLOAD_FILE,
        )
    }

    fn grep(
        &self,
        request: &GrepRequest,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<GrepResponse, String> {
        // Cancelled before it starts: answered here, as the host would.
        if cancel() {
            return Ok(GrepResponse {
                hits: Vec::new(),
                truncated: false,
                files_scanned: 0,
                cancelled: true,
            });
        }
        let call = Call::Grep {
            request: request.clone(),
        };
        match self.call(call, self.options.walk_timeout, Some(cancel)) {
            Ok(Reply::Grep(response)) => Ok(response),
            Ok(other) => Err(unexpected(&other).to_string()),
            // A search error (`WireError::Message`) keeps its text as is.
            Err(CallError::Agent(error)) => Err(error.into_io().to_string()),
            Err(CallError::Transport(error)) => Err(error.to_string()),
        }
    }

    fn glob(&self, request: &GlobRequest) -> Result<GlobResponse, String> {
        let call = Call::Glob {
            request: request.clone(),
        };
        match self.call(call, self.options.walk_timeout, None) {
            Ok(Reply::Glob(response)) => Ok(response),
            Ok(other) => Err(unexpected(&other).to_string()),
            // A search error (`WireError::Message`) keeps its text as is.
            Err(CallError::Agent(error)) => Err(error.into_io().to_string()),
            Err(CallError::Transport(error)) => Err(error.to_string()),
        }
    }

    /// `None` when cancelled, and also when the listing fails on the way:
    /// the trait has no error to give, and the finder shows no files either
    /// way.
    fn list_files(
        &self,
        root: &str,
        show_hidden: bool,
        max_depth: Option<usize>,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<FileIndex> {
        if cancelled() {
            return None;
        }
        let call = Call::ListFiles {
            root: root.into(),
            show_hidden,
            max_depth: max_depth.map(|depth| depth as u64),
        };
        match self.call(call, self.options.walk_timeout, Some(cancelled)) {
            Ok(Reply::Files(files)) => files,
            _ => None,
        }
    }

    fn exec(&self, spec: ExecSpec) -> io::Result<Captured> {
        let deadline = spec.timeout + self.options.call_timeout;
        let wire = WireExecSpec::try_from(&spec)?;
        let reply = self
            .call(Call::Exec { spec: wire }, deadline, None)
            .map_err(io::Error::from)?;
        expect!(reply, Exec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{PipeReader, PipeWriter};
    use std::sync::atomic::AtomicBool;
    use tyller_workspace_core::confined::Confine;
    use tyller_workspace_core::grep::GrepPattern;
    use tyller_workspace_core::workspace::EntryKind;

    /// The agent's end of the pipes, driven by hand.
    struct Fake {
        from_client: PipeReader,
        to_client: Option<PipeWriter>,
    }

    impl Fake {
        fn recv(&mut self) -> Option<Envelope> {
            read_frame(&mut self.from_client, MAX_FRAME)
                .unwrap()
                .map(|body| decode(&body).unwrap())
        }

        fn send(&mut self, envelope: &Envelope) {
            let body = encode(envelope).unwrap();
            write_frame(self.to_client.as_mut().unwrap(), &body, MAX_FRAME).unwrap();
        }

        fn request(&mut self) -> (CallId, Call) {
            match self.recv() {
                Some(Envelope::Request { id, call }) => (id, call),
                other => panic!("expected a request, got {other:?}"),
            }
        }

        fn reply(&mut self, id: CallId, result: Result<Reply, WireError>) {
            self.send(&Envelope::Response { id, result });
        }
    }

    fn agent_hello(capabilities: &[&str]) -> Hello {
        Hello::local("tyller-agent", "0.0.0-fake", capabilities)
    }

    fn options() -> Options {
        Options {
            connect_timeout: Duration::from_secs(5),
            call_timeout: Duration::from_secs(5),
            walk_timeout: Duration::from_secs(5),
            poll: Duration::from_millis(5),
            ..Options::default()
        }
    }

    /// Connects through pipes; `script` plays the agent's side of the
    /// handshake and `SetRoots`.
    fn connect_with(
        options: Options,
        capabilities: &[&str],
    ) -> (io::Result<RemoteWorkspace>, Fake) {
        let (from_client, client_out) = io::pipe().unwrap();
        let (client_in, to_client) = io::pipe().unwrap();
        let mut fake = Fake {
            from_client,
            to_client: Some(to_client),
        };
        let capabilities: Vec<String> = capabilities.iter().map(|c| c.to_string()).collect();
        let handle = thread::spawn(move || {
            let caps: Vec<&str> = capabilities.iter().map(String::as_str).collect();
            let Some(Envelope::Hello(_)) = fake.recv() else {
                panic!("the client says Hello")
            };
            fake.send(&Envelope::Hello(agent_hello(&caps)));
            if caps.contains(&CAP_WORKSPACE) {
                // A refused handshake sends no SetRoots at all.
                match fake.recv() {
                    Some(Envelope::Request { id, call }) => {
                        assert_eq!(
                            call,
                            Call::SetRoots {
                                roots: vec!["/srv/repo".into()]
                            }
                        );
                        fake.reply(id, Ok(Reply::Unit));
                    }
                    None => {}
                    other => panic!("expected SetRoots, got {other:?}"),
                }
            }
            fake
        });
        let ws = RemoteWorkspace::connect(
            client_in,
            client_out,
            WorkspaceEnv::Local,
            vec!["/srv/repo".into()],
            options,
        );
        (ws, handle.join().unwrap())
    }

    fn connect() -> (RemoteWorkspace, Fake) {
        let (ws, fake) = connect_with(options(), &[CAP_WORKSPACE]);
        (ws.unwrap(), fake)
    }

    fn meta(len: u64) -> Meta {
        Meta {
            kind: EntryKind::File,
            len,
            mtime_ms: 0,
            readonly: false,
            token: len.to_string(),
        }
    }

    #[test]
    fn connecting_shakes_hands_and_sets_the_roots() {
        let (ws, _fake) = connect();
        assert_eq!(ws.session().peer.program, "tyller-agent");
        assert!(ws.session().has(CAP_WORKSPACE));
    }

    #[test]
    fn host_operations_without_the_host_capability_are_refused_before_the_wire() {
        use crate::handshake::CAP_HOST;
        // CAP_WORKSPACE only: no host.v1 was negotiated.
        let (ws, mut fake) = connect();
        // pty_close is NOT refused here: stdio agents serve it (see
        // pty_close docs), so only the host-mode operations are gated.
        for error in [
            ws.host_list().unwrap_err(),
            ws.pty_attach(3, 0).unwrap_err(),
            ws.pty_detach(3).unwrap_err(),
        ] {
            assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
            assert!(error.to_string().contains(CAP_HOST), "{error}");
        }
        assert!(ws.pty_attach_events(3).is_err());
        // Nothing reached the agent: the next frame is a fresh metadata call.
        let ws = Arc::new(ws);
        let next = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/srv/repo/a").map(|m| m.len))
        };
        let (id, call) = fake.request();
        assert_eq!(
            call,
            Call::Metadata {
                path: "/srv/repo/a".into()
            },
            "a refused host operation sent nothing"
        );
        fake.reply(id, Ok(Reply::Meta(meta(1))));
        assert_eq!(next.join().unwrap().unwrap(), 1);
        let _ = &mut fake;
    }

    #[test]
    fn a_v6_peer_is_refused_at_connect() {
        let (from_client, client_out) = io::pipe().unwrap();
        let (client_in, to_client) = io::pipe().unwrap();
        let peer = thread::spawn(move || {
            let mut fake = Fake {
                from_client,
                to_client: Some(to_client),
            };
            let Some(Envelope::Hello(_)) = fake.recv() else {
                panic!("the client says Hello")
            };
            let mut hello = agent_hello(&[CAP_WORKSPACE]);
            hello.protocol = crate::handshake::PROTOCOL_VERSION + 1;
            fake.send(&Envelope::Hello(hello));
        });
        let error = RemoteWorkspace::connect(
            client_in,
            client_out,
            WorkspaceEnv::Local,
            vec!["/srv/repo".into()],
            options(),
        )
        .err()
        .unwrap();
        peer.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
        assert!(error.to_string().contains("speaks 5"), "{error}");
    }

    #[test]
    fn an_agent_without_the_workspace_is_refused() {
        let (ws, _fake) = connect_with(options(), &[]);
        let error = ws.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains(CAP_WORKSPACE), "{error}");
    }

    #[test]
    fn a_host_of_another_version_serves_when_it_offers_what_is_required() {
        use crate::handshake::CAP_HOST;
        let mut opts = options();
        opts.required = vec![CAP_HOST.into()];
        // The fake says 0.0.0-fake; the app's version is never compared.
        let (ws, _fake) = connect_with(opts, &[CAP_WORKSPACE, CAP_HOST]);
        let ws = ws.expect("a different version with host.v1 is accepted");
        assert!(ws.session().has(CAP_HOST));
    }

    #[test]
    fn a_host_without_the_required_capability_is_refused() {
        use crate::handshake::CAP_HOST;
        let mut opts = options();
        opts.required = vec![CAP_HOST.into()];
        let (ws, _fake) = connect_with(opts, &[CAP_WORKSPACE]);
        let error = ws.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains(CAP_HOST), "{error}");
    }

    #[test]
    fn an_agent_that_never_says_hello_times_out() {
        let (from_client, client_out) = io::pipe().unwrap();
        let (client_in, _to_client) = io::pipe().unwrap();
        let mut opts = options();
        opts.connect_timeout = Duration::from_millis(100);
        let error =
            RemoteWorkspace::connect(client_in, client_out, WorkspaceEnv::Local, vec![], opts)
                .err()
                .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        drop(from_client);
    }

    #[test]
    fn replies_reach_their_own_caller_when_they_arrive_out_of_order() {
        let (ws, mut fake) = connect();
        let ws = Arc::new(ws);
        let callers: Vec<_> = ["/srv/repo/a", "/srv/repo/bb"]
            .into_iter()
            .map(|path| {
                let ws = ws.clone();
                thread::spawn(move || ws.metadata(path).unwrap().len)
            })
            .collect();
        let first = fake.request();
        let second = fake.request();
        // Answer the later request first; each length is its path's length.
        for (id, call) in [second, first] {
            let Call::Metadata { path } = call else {
                panic!("metadata")
            };
            fake.reply(id, Ok(Reply::Meta(meta(path.len() as u64))));
        }
        let lens: Vec<u64> = callers.into_iter().map(|c| c.join().unwrap()).collect();
        assert_eq!(
            lens,
            ["/srv/repo/a".len() as u64, "/srv/repo/bb".len() as u64]
        );
    }

    #[test]
    fn a_dropped_connection_fails_the_waiting_call_and_every_later_one() {
        let (ws, mut fake) = connect();
        let ws = Arc::new(ws);
        let waiting = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/srv/repo/a"))
        };
        fake.request();
        drop(fake.to_client.take());
        let error = waiting.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        let later = ws.read_dir("/srv/repo").unwrap_err();
        assert_eq!(later.kind(), io::ErrorKind::ConnectionAborted);
        assert!(later.to_string().contains("closed"), "{later}");
        assert_eq!(
            ws.ping(Duration::from_secs(1)).unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
    }

    #[test]
    fn an_oversize_write_fails_before_anything_is_sent() {
        let (ws, mut fake) = connect();
        let error = ws
            .write_atomic("/srv/repo/big", &vec![0; MAX_FRAME + 1])
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let ws = Arc::new(ws);
        let next = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/srv/repo/a"))
        };
        let (id, call) = fake.request();
        assert_eq!(
            call,
            Call::Metadata {
                path: "/srv/repo/a".into()
            },
            "nothing came before it"
        );
        fake.reply(id, Ok(Reply::Meta(meta(1))));
        next.join().unwrap().unwrap();
    }

    #[test]
    fn a_call_past_its_deadline_times_out_and_is_cancelled() {
        let mut opts = options();
        opts.call_timeout = Duration::from_millis(100);
        let (ws, mut fake) = connect_with(opts, &[CAP_WORKSPACE]);
        let ws = ws.unwrap();
        let error = ws.metadata("/srv/repo/slow").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        let (id, _) = fake.request();
        assert_eq!(fake.recv(), Some(Envelope::Cancel { id }));
        // A late reply is dropped, and the connection still works.
        fake.reply(id, Ok(Reply::Meta(meta(0))));
        let ws = Arc::new(ws);
        let next = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/srv/repo/a").map(|m| m.len))
        };
        let (id, _) = fake.request();
        fake.reply(id, Ok(Reply::Meta(meta(7))));
        assert_eq!(next.join().unwrap().unwrap(), 7);
    }

    #[test]
    fn a_cancelled_grep_tells_the_agent_and_takes_its_answer() {
        let (ws, mut fake) = connect();
        let ws = Arc::new(ws);
        let stop = Arc::new(AtomicBool::new(false));
        let search = {
            let (ws, stop) = (ws.clone(), stop.clone());
            thread::spawn(move || {
                let request = GrepRequest {
                    root: "/srv/repo".into(),
                    pattern: GrepPattern::Literal { text: "x".into() },
                    globs: Vec::new(),
                    max_results: None,
                };
                ws.grep(&request, &|| stop.load(Ordering::Relaxed))
            })
        };
        let (id, _) = fake.request();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(fake.recv(), Some(Envelope::Cancel { id }));
        let answer = GrepResponse {
            hits: Vec::new(),
            truncated: false,
            files_scanned: 3,
            cancelled: true,
        };
        fake.reply(id, Ok(Reply::Grep(answer.clone())));
        assert_eq!(search.join().unwrap(), Ok(answer));
    }

    #[test]
    fn a_walk_cancelled_before_it_starts_is_not_sent() {
        let (ws, mut fake) = connect();
        let request = GrepRequest {
            root: "/srv/repo".into(),
            pattern: GrepPattern::Literal { text: "x".into() },
            globs: Vec::new(),
            max_results: None,
        };
        let stopped = ws.grep(&request, &|| true).unwrap();
        assert!(stopped.cancelled && stopped.hits.is_empty());
        assert!(ws.list_files("/srv/repo", false, None, &|| true).is_none());
        let ws = Arc::new(ws);
        let next = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/srv/repo/a"))
        };
        let (id, call) = fake.request();
        assert_eq!(
            call,
            Call::Metadata {
                path: "/srv/repo/a".into()
            },
            "nothing came before it"
        );
        fake.reply(id, Ok(Reply::Meta(meta(1))));
        next.join().unwrap().unwrap();
    }

    #[test]
    fn the_agents_errors_come_back_as_the_same_errors() {
        let (ws, mut fake) = connect();
        let ws = Arc::new(ws);
        let run = |fake: &mut Fake, result: Result<Reply, WireError>| {
            let (id, _) = fake.request();
            fake.reply(id, result);
        };

        let call = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/srv/repo/x"))
        };
        let gone = io::Error::new(io::ErrorKind::NotFound, "No such file or directory");
        run(&mut fake, Err(WireError::from_io(&gone)));
        let error = call.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(error.to_string(), gone.to_string());

        let call = {
            let ws = ws.clone();
            thread::spawn(move || {
                let request = ConfinedRead {
                    roots: vec![Confine {
                        path: "/srv/repo".into(),
                        subtree: true,
                    }],
                    secret_policy: true,
                    offset: 0,
                    limit: 16,
                };
                ws.read_confined("/srv/repo/.env", &request)
            })
        };
        run(
            &mut fake,
            Err(WireError::from(&ConfinedError::Refused(
                "refused a file that may hold secrets".into(),
            ))),
        );
        assert!(matches!(
            call.join().unwrap(),
            Err(ConfinedError::Refused(why)) if why == "refused a file that may hold secrets"
        ));

        let call = {
            let ws = ws.clone();
            thread::spawn(move || {
                ws.glob(&GlobRequest {
                    root: "/srv/repo".into(),
                    pattern: "[".into(),
                    max_results: None,
                })
            })
        };
        run(&mut fake, Err(WireError::Message("invalid glob".into())));
        assert_eq!(call.join().unwrap(), Err("invalid glob".to_string()));

        let call = {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata("/etc/passwd"))
        };
        run(
            &mut fake,
            Err(WireError::Protocol(
                "`/etc/passwd` is outside this session's roots".into(),
            )),
        );
        assert_eq!(
            call.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn ping_measures_a_round_trip() {
        let (ws, mut fake) = connect();
        let ws = Arc::new(ws);
        let ping = {
            let ws = ws.clone();
            thread::spawn(move || ws.ping(Duration::from_secs(5)))
        };
        let Some(Envelope::Ping { nonce }) = fake.recv() else {
            panic!("a ping")
        };
        fake.send(&Envelope::Pong { nonce });
        ping.join().unwrap().unwrap();
        assert_eq!(
            ws.ping(Duration::from_millis(50)).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    fn spec() -> PtySpec {
        PtySpec {
            cwd: None,
            cols: 80,
            rows: 24,
            command: None,
            env: Vec::new(),
            blocks: false,
        }
    }

    fn data(id: PtyId, bytes: &[u8]) -> Envelope {
        Envelope::PtyData {
            id,
            seq: 1,
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn output_and_exit_before_the_open_reply_reach_their_own_terminal() {
        let caps = [CAP_WORKSPACE, CAP_PTY, CAP_HOST];
        let (ws, mut fake) = connect_with(options(), &caps);
        let ws = Arc::new(ws.unwrap());
        let mut open = || {
            let ws = ws.clone();
            let caller = thread::spawn(move || ws.pty_open(spec()).unwrap());
            let (call, Call::PtyOpen { id, .. }) = fake.request() else {
                panic!("an open")
            };
            (caller, call, id)
        };
        let (first, first_call, _) = open();
        let (second, second_call, second_id) = open();
        // The host's own ids may equal an id this client chose for another open.
        let opened = |id| {
            Ok(Reply::PtyOpened {
                program: "sh".into(),
                id: Some(id),
            })
        };
        let exit = |id| Envelope::PtyExit {
            id,
            code: Some(3),
            reason: None,
        };
        fake.send(&data(second_id, b"one "));
        fake.send(&data(second_id, b"two"));
        fake.send(&exit(second_id));
        fake.reply(first_call, opened(second_id));
        fake.send(&data(900, b"early"));
        fake.reply(second_call, opened(900));

        let collect = |events: mpsc::Receiver<PtyEvent>| {
            let mut out = Vec::new();
            loop {
                match events.recv_timeout(Duration::from_secs(2)).expect("an event") {
                    PtyEvent::Data(bytes) => out.extend(bytes),
                    PtyEvent::Exit { code, .. } => return (out, code),
                }
            }
        };
        let (id, _, events) = first.join().unwrap();
        assert_eq!(id, second_id);
        assert_eq!(collect(events), (b"one two".to_vec(), Some(3)));
        let (id, _, events) = second.join().unwrap();
        assert_eq!(id, 900);
        fake.send(&data(900, b" late"));
        fake.send(&exit(900));
        assert_eq!(collect(events), (b"early late".to_vec(), Some(3)));
    }

    #[test]
    fn frames_of_unknown_terminals_are_bounded_and_dropped_with_the_last_open() {
        let mut opts = options();
        opts.call_timeout = Duration::from_millis(300);
        let (ws, mut fake) = connect_with(opts, &[CAP_WORKSPACE, CAP_PTY, CAP_HOST]);
        let ws = Arc::new(ws.unwrap());
        // A pong comes after every frame sent before it was handled.
        let settle = |fake: &mut Fake| {
            let ping = {
                let ws = ws.clone();
                thread::spawn(move || ws.ping(Duration::from_secs(5)).unwrap())
            };
            loop {
                match fake.recv() {
                    Some(Envelope::Ping { nonce }) => break fake.send(&Envelope::Pong { nonce }),
                    Some(Envelope::Cancel { .. }) => {}
                    other => panic!("a ping, got {other:?}"),
                }
            }
            ping.join().unwrap();
        };
        let held = || ws.shared.ptys.lock().unwrap().early.len();

        fake.send(&data(1000, b"nobody is opening"));
        settle(&mut fake);
        assert_eq!(held(), 0);

        // One open fails, the next one is never answered.
        for answered in [true, false] {
            let caller = {
                let ws = ws.clone();
                thread::spawn(move || ws.pty_open(spec()).map(|_| ()).unwrap_err().kind())
            };
            let (call, _) = fake.request();
            for id in 1000..1100 {
                fake.send(&data(id, b"x"));
            }
            if answered {
                let gone = io::Error::from(io::ErrorKind::NotFound);
                fake.reply(call, Err(WireError::from_io(&gone)));
            }
            let kind = if answered { io::ErrorKind::NotFound } else { io::ErrorKind::TimedOut };
            assert_eq!(caller.join().unwrap(), kind);
            settle(&mut fake);
            assert_eq!((held(), ws.shared.ptys.lock().unwrap().opening), (0, 0));
        }

        let mut ptys = Ptys { opening: 1, ..Ptys::default() };
        for id in 0..100 {
            ptys.data(id, vec![0; PTY_CHUNK]);
        }
        for _ in 0..100 {
            ptys.data(0, vec![0; PTY_CHUNK]);
        }
        assert_eq!(ptys.early.len(), 1 + MAX_STRAY_PTYS);
        assert_eq!(ptys.early[&0].bytes.len(), PTY_WINDOW as usize);
    }

    #[test]
    fn dropping_the_workspace_closes_the_agents_input() {
        let (ws, mut fake) = connect();
        drop(ws);
        assert_eq!(fake.recv(), None);
    }
}

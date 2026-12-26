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

mod pty;
mod reader;
mod shared;
mod workspace;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(test)]
use tyller_workspace_core::confined::{ConfinedError, ConfinedRead};
use tyller_workspace_core::env::WorkspaceEnv;
#[cfg(test)]
use tyller_workspace_core::grep::{GlobRequest, GrepRequest, GrepResponse};
#[cfg(test)]
use tyller_workspace_core::workspace::{Meta, Workspace};

#[cfg(test)]
use crate::frame::read_frame;
use crate::frame::{write_frame, FrameError, MAX_FRAME};
use crate::handshake::{
    negotiate, Hello, Session, CAP_HOST, CAP_HOST_DETACHED, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY,
    CAP_PTY, CAP_WORKSPACE,
};
#[cfg(test)]
use crate::message::{decode, PtySpec, PTY_CHUNK, PTY_WINDOW};
use crate::message::{encode, Browse, Call, CallId, Envelope, PtyId, Reply, WireError};

use reader::read_loop;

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

/// Receives the paths of an `Envelope::Changed`, on the reader thread: it
/// must only hand them off.
pub type OnChanged = Arc<dyn Fn(Vec<String>) + Send + Sync>;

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
        if !self.session.has(crate::handshake::CAP_SHELLS) {
            return Ok(Vec::new());
        }
        match self.op(Call::ListShells)? {
            Reply::Shells(paths) => Ok(paths),
            other => Err(unexpected(&other)),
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

pub fn frame_error(error: FrameError) -> io::Error {
    match error {
        FrameError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
    }
}

#[cfg(test)]
mod tests;

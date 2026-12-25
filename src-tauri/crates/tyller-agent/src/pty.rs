//! Terminals on the server (`Call::PtyOpen` and the `Pty*` envelopes).
//!
//! Each terminal is a portable-pty pair with three threads of its own, never
//! a request worker: one writes keystrokes, one waits for the process, one
//! reads output. The reader sends at most `PTY_CHUNK` bytes a frame and stops
//! reading while `PTY_WINDOW` bytes are uncredited, so a flood waits in the
//! terminal (as it would locally) instead of filling the stream that file
//! replies share. `PtyExit` follows the last `PtyData`: the waiter takes the
//! reader's last word (or gives up on it after `DRAIN` without output, when
//! a background process still holds the terminal) before it reports the
//! end. Output waiting only for the client's credit is not given up on.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
#[cfg(unix)]
use tyller_pty_core::integration;
use tyller_pty_core::replay::{ReplayEvent as CoreEvent, ReplayLog};
use tyller_remote_protocol::message::{
    Envelope, PtyEvent, PtyExitInfo, PtyFacts, PtyId, PtyInfo, PtySizeReply, PtySnapshot, PtySpec,
    PTY_CHUNK, PTY_WINDOW,
};

/// Sends an envelope to the client; it may be gone, which the read loop
/// notices on its own.
pub type Emit = Arc<dyn Fn(Envelope) + Send + Sync>;

/// How long an ended process's terminal may stay quiet before `PtyExit`
/// gives up on the rest of its output.
const DRAIN: Duration = Duration::from_secs(2);

/// Bytes sent and not yet credited, and whether the terminal has ended.
#[derive(Default)]
struct Window {
    state: Mutex<(u64, bool)>,
    changed: Condvar,
    /// Every byte sent so far, to tell a terminal still draining from one
    /// that has gone quiet.
    sent: AtomicU64,
}

impl Window {
    fn sent(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }

    /// The reader waits only for the client's credit.
    fn is_full(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.0 >= PTY_WINDOW && !state.1
    }

    /// Waits for room in the window and returns how much there is (a
    /// read may take no more, so the window is never exceeded); `None` once
    /// the terminal has ended. A credit that lands later only adds room.
    fn wait_for_room(&self) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        while state.0 >= PTY_WINDOW && !state.1 {
            state = self.changed.wait(state).unwrap();
        }
        (!state.1).then(|| PTY_WINDOW - state.0)
    }

    fn credit(&self, bytes: u64) {
        let mut state = self.state.lock().unwrap();
        state.0 = state.0.saturating_sub(bytes);
        self.changed.notify_all();
    }

    fn end(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

struct Pty {
    id: PtyId,
    input: mpsc::Sender<Vec<u8>>,
    /// Dropped when the process ends (on Windows that is what ends the
    /// reader); `None` from then on.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    window: Window,
    /// Held while a `PtyData` or the `PtyExit` is sent; true once the exit
    /// has been, so nothing follows it.
    ended: Mutex<bool>,
    /// Why it ended, when it did not end by itself.
    reason: Mutex<Option<String>>,
    /// The bounded record a client attaches with (`PtyAttach`, protocol 5).
    replay: Mutex<ReplayLog>,
    /// What `HostList` shows, and what changes while the shell runs.
    info: Mutex<PtyState>,
    /// Clients attached right now: an envelope goes to every one of them.
    /// A client that leaves takes away only its own entry.
    clients: Mutex<BTreeMap<ClientId, Emit>>,
}

/// Who is attached; a connection gets one, the process keeps counting.
pub type ClientId = u64;

struct PtyState {
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    title: Option<String>,
    agent: Option<String>,
    exit: Option<PtyExitInfo>,
    /// The client that last typed or claimed: only it resizes, and a client
    /// that detaches leaves no controller behind.
    controller: Option<ClientId>,
    started_ms: u64,
}

impl Pty {
    fn kill(&self, reason: &str) {
        self.reason
            .lock()
            .unwrap()
            .get_or_insert_with(|| reason.to_string());
        let _ = self.killer.lock().unwrap().kill();
    }

    /// One envelope to every client attached right now.
    fn send(&self, envelope: &Envelope) {
        self.send_locked(envelope);
    }

    /// Records the output and streams it. The replay lock is held across
    /// both, so an attach either sees the chunk in its snapshot or receives
    /// it live, never neither and never both.
    fn push_output(&self, bytes: &[u8]) -> u64 {
        let mut log = self.replay.lock().unwrap();
        let seq = log.push_output(bytes).unwrap_or_else(|_| log.sequence());
        self.send_locked(&Envelope::PtyData {
            id: self.id,
            seq,
            bytes: bytes.to_vec(),
        });
        seq
    }

    /// Sends without taking any pty lock except the client map (caller may
    /// already hold the replay lock).
    fn send_locked(&self, envelope: &Envelope) {
        let clients: Vec<Emit> = self.clients.lock().unwrap().values().cloned().collect();
        for emit in clients {
            emit(envelope.clone());
        }
    }

    fn facts(&self) -> PtyFacts {
        let info = self.info.lock().unwrap();
        PtyFacts {
            cwd: info.cwd.clone(),
            title: info.title.clone(),
            agent: info.agent.clone(),
        }
    }

    fn listable(&self) -> PtyInfo {
        let info = self.info.lock().unwrap();
        PtyInfo {
            id: self.id,
            cols: info.cols,
            rows: info.rows,
            cwd: info.cwd.clone(),
            title: info.title.clone(),
            agent: info.agent.clone(),
            exit: info.exit.clone(),
            clients: self.clients.lock().unwrap().len() as u32,
            started_ms: info.started_ms,
        }
    }

    /// The events after `after_seq` (0: everything still retained), with the
    /// sequence live data continues at. Caller must hold `replay`.
    fn snapshot_locked(&self, log: &ReplayLog, after_seq: u64) -> PtySnapshot {
        let events = if after_seq == 0 {
            log.replay_all().unwrap_or_default()
        } else {
            log.replay_after(after_seq).unwrap_or_default()
        };
        let mut events: Vec<PtyEvent> = events
            .into_iter()
            .map(|event| match event {
                CoreEvent::Output { bytes } => PtyEvent::Output { bytes },
                CoreEvent::Resize { cols, rows } => PtyEvent::Resize { cols, rows },
            })
            .collect();
        let mut truncated = after_seq == 0 && !log.is_complete();
        if after_seq > 0 && events.is_empty() && log.sequence() > after_seq {
            truncated = true;
            events = log
                .replay_all()
                .unwrap_or_default()
                .into_iter()
                .map(|event| match event {
                    CoreEvent::Output { bytes } => PtyEvent::Output { bytes },
                    CoreEvent::Resize { cols, rows } => PtyEvent::Resize { cols, rows },
                })
                .collect();
        }
        let (cols, rows) = self.info.lock().unwrap().cols_rows();
        PtySnapshot {
            id: self.id,
            sequence: log.sequence(),
            cols,
            rows,
            truncated,
            events,
            facts: self.facts(),
            exit: self.info.lock().unwrap().exit.clone(),
        }
    }
}

impl PtyState {
    fn cols_rows(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }
}

/// The process's terminals by id: in host mode the set outlives every
/// connection, in stdio mode it belongs to the one session.
#[derive(Clone)]
pub struct Ptys {
    inner: Arc<Mutex<BTreeMap<PtyId, Arc<Pty>>>>,
    keep_exited: bool,
    next_id: Arc<AtomicU64>,
    instance_id: Arc<String>,
}

impl Default for Ptys {
    fn default() -> Self {
        Self::connection_scoped()
    }
}

impl Ptys {
    /// A set that forgets a terminal when it ends (the one stdio session).
    pub fn connection_scoped() -> Self {
        Self {
            inner: Arc::default(),
            keep_exited: false,
            next_id: Arc::new(AtomicU64::new(1)),
            instance_id: Arc::new(mint_instance_id()),
        }
    }

    /// The process-wide set: terminals outlive connections, ended ones stay
    /// listable, and the host mints ids (`open_minted`).
    pub fn host() -> Self {
        Self {
            keep_exited: true,
            ..Self::connection_scoped()
        }
    }

    /// Whether this set keeps ended terminals (`host.mode`).
    pub fn keeps_exited(&self) -> bool {
        self.keep_exited
    }

    /// The run id that lives as long as the set (Task 3.4).
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// The next host-minted id (host mode only).
    pub fn mint(&self) -> PtyId {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Starts a terminal in `cwd` (already checked against the roots);
    /// returns the program it runs. `client` is attached to it from the
    /// first byte.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &self,
        id: PtyId,
        spec: &PtySpec,
        cwd: &str,
        home: Option<&str>,
        client: ClientId,
        emit: Emit,
    ) -> io::Result<String> {
        if self.inner.lock().unwrap().contains_key(&id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("terminal {id} is already open"),
            ));
        }
        let size = PtySize {
            rows: spec.rows.max(1),
            cols: spec.cols.max(1),
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(size).map_err(other)?;
        let (cmd, program) = command(spec, cwd, home)?;
        let mut child = pair.slave.spawn_command(cmd).map_err(other)?;
        drop(pair.slave);
        let mut killer = child.clone_killer();
        let pipes = pair
            .master
            .try_clone_reader()
            .and_then(|reader| Ok((reader, pair.master.take_writer()?)));
        let (reader, mut writer) = match pipes {
            Ok(pipes) => pipes,
            Err(error) => {
                let _ = killer.kill();
                return Err(other(error));
            }
        };

        let (input, keys) = mpsc::channel::<Vec<u8>>();
        let pty = Arc::new(Pty {
            id,
            input,
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(killer),
            window: Window::default(),
            ended: Mutex::new(false),
            reason: Mutex::new(None),
            replay: Mutex::new(ReplayLog::new(size.cols, size.rows)),
            info: Mutex::new(PtyState {
                cols: size.cols,
                rows: size.rows,
                cwd: Some(cwd.to_string()),
                title: None,
                agent: None,
                exit: None,
                controller: Some(client),
                started_ms: now_ms(),
            }),
            clients: Mutex::new(BTreeMap::from([(client, emit)])),
        });
        self.inner.lock().unwrap().insert(id, pty.clone());

        thread::spawn(move || {
            for bytes in keys {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    return;
                }
            }
        });

        let (drained, reader_done) = mpsc::channel::<()>();
        {
            let pty = pty.clone();
            thread::spawn(move || {
                pump(reader, &pty);
                let _ = drained.send(());
            });
        }

        let ptys = self.clone();
        thread::spawn(move || {
            let code = child.wait().ok().map(|status| status.exit_code());
            // Closing the terminal ends the reader on Windows; on Unix the
            // reader holds its own descriptor and reads what is left.
            pty.master.lock().unwrap().take();
            wait_for_the_last_output(&reader_done, &pty.window);
            {
                let mut info = pty.info.lock().unwrap();
                info.exit = Some(PtyExitInfo {
                    code: code.map(|code| code as i32),
                    at_ms: now_ms(),
                    reason: pty.reason.lock().unwrap().clone(),
                });
            }
            let mut ended = pty.ended.lock().unwrap();
            *ended = true;
            pty.window.end();
            pty.send(&Envelope::PtyExit {
                id,
                code,
                reason: pty.reason.lock().unwrap().clone(),
            });
            drop(ended);
            // In host mode the terminal stays listable with its exit; a
            // connection-scoped set forgets it, as it always did.
            if ptys.keep_exited {
                return;
            }
            ptys.inner.lock().unwrap().remove(&id);
        });
        Ok(program)
    }

    /// Starts a terminal without attaching a client (only the tests and a
    /// future `PtyAttach`-first client need it).
    #[cfg(test)]
    pub fn open_for_test(
        &self,
        id: PtyId,
        spec: &PtySpec,
        cwd: &str,
        home: Option<&str>,
        client: ClientId,
        emit: Emit,
    ) -> io::Result<String> {
        self.open(id, spec, cwd, home, client, emit)
    }

    /// Keystrokes for a terminal; typing makes this client the size
    /// controller. An unknown id has just ended.
    pub fn write(&self, id: PtyId, client: ClientId, bytes: Vec<u8>) {
        if let Some(pty) = self.get(id) {
            pty.info.lock().unwrap().controller = Some(client);
            let _ = pty.input.send(bytes);
        }
    }

    /// A resize from the controller (or from anyone while nobody controls
    /// it); another client's is refused with the size in effect.
    pub fn resize(&self, id: PtyId, client: ClientId, cols: u16, rows: u16) -> Option<PtySizeReply> {
        let pty = self.get(id)?;
        let mut info = pty.info.lock().unwrap();
        let allowed = info.controller.is_none() || info.controller == Some(client);
        if allowed {
            info.controller = Some(client);
            info.cols = cols.max(1);
            info.rows = rows.max(1);
        }
        let reply = PtySizeReply {
            cols: info.cols,
            rows: info.rows,
            applied: allowed,
        };
        drop(info);
        if allowed {
            apply_size(&pty, reply.cols, reply.rows);
        }
        Some(reply)
    }

    /// Takes the size explicitly: the client showing this terminal claims it.
    pub fn claim_size(
        &self,
        id: PtyId,
        client: ClientId,
        cols: u16,
        rows: u16,
    ) -> Option<PtySizeReply> {
        let pty = self.get(id)?;
        {
            let mut info = pty.info.lock().unwrap();
            info.controller = Some(client);
            info.cols = cols.max(1);
            info.rows = rows.max(1);
        }
        apply_size(&pty, cols.max(1), rows.max(1));
        Some(PtySizeReply {
            cols: cols.max(1),
            rows: rows.max(1),
            applied: true,
        })
    }

    /// Starts streaming a terminal to `client`: the snapshot first, then the
    /// live stream. The client is registered under the replay lock, so the
    /// boundary has no gap and no repeat.
    pub fn attach(&self, id: PtyId, client: ClientId, emit: Emit) -> Option<PtySnapshot> {
        self.attach_at(id, client, emit, 0)
    }

    /// `attach` from `after_seq` (0: everything still retained).
    pub fn attach_at(
        &self,
        id: PtyId,
        client: ClientId,
        emit: Emit,
        after_seq: u64,
    ) -> Option<PtySnapshot> {
        // Serialize client registration against close/remove. Holding the
        // inventory lock prevents an attach racing after conditional close.
        let inventory = self.inner.lock().unwrap();
        let pty = inventory.get(&id)?.clone();
        let log = pty.replay.lock().unwrap();
        let snapshot = pty.snapshot_locked(&log, after_seq);
        pty.clients.lock().unwrap().insert(client, emit);
        drop(inventory);
        Some(snapshot)
    }

    /// Exclusive attach of the exact detached session. It shares the
    /// inventory lock with conditional close and every other attach.
    pub fn attach_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: &str,
        client: ClientId,
        emit: Emit,
        after_seq: u64,
    ) -> io::Result<PtySnapshot> {
        if instance != self.instance_id() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal host identity changed"));
        }
        let inventory = self.inner.lock().unwrap();
        let pty = inventory.get(&id).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "terminal no longer exists"))?;
        let matches_live_session = {
            let info = pty.info.lock().unwrap();
            info.started_ms == started_ms && info.exit.is_none()
        };
        if !matches_live_session || !pty.clients.lock().unwrap().is_empty() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal identity changed or terminal is already in use"));
        }
        let log = pty.replay.lock().unwrap();
        let snapshot = pty.snapshot_locked(&log, after_seq);
        pty.clients.lock().unwrap().insert(client, emit);
        drop(inventory);
        Ok(snapshot)
    }

    /// Stops sending a terminal to `client`. The shell keeps running.
    pub fn detach(&self, id: PtyId, client: ClientId) {
        let Some(pty) = self.get(id) else { return };
        pty.clients.lock().unwrap().remove(&client);
        let mut info = pty.info.lock().unwrap();
        if info.controller == Some(client) {
            info.controller = None;
        }
    }

    /// Every terminal, running and exited, as `HostList` shows them.
    pub fn list(&self) -> Vec<PtyInfo> {
        self.inner
            .lock()
            .unwrap()
            .values()
            .map(|pty| pty.listable())
            .collect()
    }

    pub fn snapshot(&self, id: PtyId, after_seq: u64) -> Option<PtySnapshot> {
        let pty = self.get(id)?;
        let log = pty.replay.lock().unwrap();
        Some(pty.snapshot_locked(&log, after_seq))
    }

    pub fn facts(&self, id: PtyId) -> Option<PtyFacts> {
        self.get(id).map(|pty| pty.facts())
    }

    pub fn credit(&self, id: PtyId, bytes: u64) {
        if let Some(pty) = self.get(id) {
            pty.window.credit(bytes);
        }
    }

    /// Kills the terminal's process; its `PtyExit` follows. In host mode
    /// the kept record is forgotten (PtyClose means "gone", not "exited").
    pub fn close(&self, id: PtyId) {
        if let Some(pty) = self.get(id) {
            // Output not yet read is dropped with the terminal.
            pty.window.end();
            if self.keep_exited {
                self.inner.lock().unwrap().remove(&id);
            }
            pty.kill("the terminal was closed");
        }
    }

    /// Conditional detached close. The inventory lock serializes with
    /// `attach_at`; the host instance and started timestamp make stale IDs
    /// and host restarts fail closed.
    pub fn close_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: &str,
        expected_instance: &str,
    ) -> io::Result<()> {
        if instance != expected_instance {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal host identity changed"));
        }
        let mut inventory = self.inner.lock().unwrap();
        let pty = inventory.get(&id).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "terminal no longer exists"))?;
        let matches_live_session = {
            let info = pty.info.lock().unwrap();
            info.started_ms == started_ms && info.exit.is_none()
        };
        if !matches_live_session || !pty.clients.lock().unwrap().is_empty() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal identity changed or terminal is in use"));
        }
        inventory.remove(&id);
        drop(inventory);
        pty.window.end();
        pty.kill("the detached terminal was closed");
        Ok(())
    }

    /// Kills every terminal (a session that owns its terminals is over).
    pub fn close_all(&self, reason: &str) {
        let open: Vec<Arc<Pty>> = self.inner.lock().unwrap().values().cloned().collect();
        for pty in open {
            pty.window.end();
            pty.kill(reason);
        }
    }

    /// Detaches `client` from every terminal it is attached to (a
    /// connection ended in host mode); the shells keep running.
    pub fn detach_all(&self, client: ClientId) {
        for pty in self.inner.lock().unwrap().values().cloned().collect::<Vec<_>>() {
            pty.clients.lock().unwrap().remove(&client);
            let mut info = pty.info.lock().unwrap();
            if info.controller == Some(client) {
                info.controller = None;
            }
        }
    }

    fn get(&self, id: PtyId) -> Option<Arc<Pty>> {
        self.inner.lock().unwrap().get(&id).cloned()
    }
}

fn mint_instance_id() -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::process::id().hash(&mut hasher);
    now_ms().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn apply_size(pty: &Pty, cols: u16, rows: u16) {
    let master = pty.master.lock().unwrap();
    // Record the resize so a replay starts at the right size.
    let is_live = {
        let info = pty.info.lock().unwrap();
        info.exit.is_none()
    };
    if is_live {
        let _ = pty.replay.lock().unwrap().push_resize(cols, rows);
    }
    if let Some(master) = master.as_ref() {
        let _ = master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Waits for the reader to finish after the process ended: as long as output
/// still comes, or waits only for the client's credit (a slow client must not
/// lose the end of a long output); `DRAIN` of quiet gives up on it (a
/// background process holding the terminal). Ending the window (a close, or
/// the session ending) ends the reader, so this ends too.
fn wait_for_the_last_output(reader_done: &mpsc::Receiver<()>, window: &Window) {
    let mut seen = window.sent();
    while let Err(RecvTimeoutError::Timeout) = reader_done.recv_timeout(DRAIN) {
        let now = window.sent();
        if now == seen && !window.is_full() {
            return;
        }
        seen = now;
    }
}

/// Reads output in chunks while the window has room, until the terminal
/// ends or the reader does. Each chunk is recorded in the replay log and
/// streamed to whoever is attached (nobody watches; it is still recorded).
fn pump(mut reader: impl Read, pty: &Pty) {
    let mut buffer = vec![0u8; PTY_CHUNK];
    while let Some(room) = pty.window.wait_for_room() {
        let room = (room as usize).min(PTY_CHUNK);
        let read = match reader.read(&mut buffer[..room]) {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        let ended = pty.ended.lock().unwrap();
        if *ended {
            return;
        }
        pty.window.state.lock().unwrap().0 += read as u64;
        pty.window.sent.fetch_add(read as u64, Ordering::SeqCst);
        let chunk = buffer[..read].to_vec();
        drop(ended);
        pty.push_output(&chunk);
    }
}

/// A bare program name found on `PATH`. ConPTY's `CreateProcessW` does not
/// search it (the agent runs on Windows only in tests); on Unix the command
/// builder does.
#[cfg(windows)]
fn on_path(program: &str) -> std::ffi::OsString {
    if program.contains(['/', '\\']) {
        return program.into();
    }
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(format!("{program}.exe")))
                .find(|candidate| candidate.is_file())
        })
        .map_or_else(|| program.into(), Into::into)
}

#[cfg(not(windows))]
fn on_path(program: &str) -> std::ffi::OsString {
    program.into()
}

/// The command a terminal runs, with the environment the app gives its own
/// terminals (no control endpoint: the app is not on this machine).
fn command(spec: &PtySpec, cwd: &str, home: Option<&str>) -> io::Result<(CommandBuilder, String)> {
    let (mut cmd, program) = match &spec.command {
        // A single program is the Terminal submenu's chosen shell: run it
        // with Tyller's integration (OSC prompt marks, cwd) instead of as a
        // bare command, matching the default login shell.
        Some(argv) if argv.len() == 1 => {
            let program = argv[0].clone();
            shell_with_integration(&program, home)
        }
        Some(argv) => {
            let program = argv.first().cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "an empty terminal command")
            })?;
            let mut cmd = CommandBuilder::new(on_path(&program));
            cmd.args(&argv[1..]);
            (cmd, program)
        }
        None => login_shell(home),
    };
    cmd.cwd(cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TYLLER_TERMINAL", "1");
    if spec.blocks {
        cmd.env("TYLLER_BLOCKS", "1");
    }
    let is_utf8 = |value: &str| {
        let value = value.to_ascii_uppercase();
        value.contains("UTF-8") || value.contains("UTF8")
    };
    let utf8 = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|key| std::env::var(key).is_ok_and(|v| is_utf8(&v)));
    if !utf8 {
        cmd.env("LANG", "C.UTF-8");
    }
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    Ok((cmd, program))
}

#[cfg(unix)]
fn login_shell(home: Option<&str>) -> (CommandBuilder, String) {
    let path = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = CommandBuilder::new(&path);
    match home {
        Some(home) => {
            let zdotdir = std::env::var("ZDOTDIR").ok();
            let setup = integration::setup(&path, home, zdotdir.as_deref());
            match integration::write(&setup) {
                Ok(()) => setup.apply(&mut cmd),
                Err(error) => log::warn!("shell integration for {path} disabled: {error}"),
            }
        }
        None => log::warn!("shell integration for {path} disabled: no home directory"),
    }
    (cmd, path)
}

#[cfg(unix)]
fn shell_with_integration(shell_path: &str, home: Option<&str>) -> (CommandBuilder, String) {
    let path = shell_path.to_string();
    let mut cmd = CommandBuilder::new(on_path(&path));
    match home {
        Some(home) => {
            let zdotdir = std::env::var("ZDOTDIR").ok();
            let setup = integration::setup(&path, home, zdotdir.as_deref());
            match integration::write(&setup) {
                Ok(()) => setup.apply(&mut cmd),
                Err(error) => log::warn!("shell integration for {path} disabled: {error}"),
            }
        }
        None => log::warn!("shell integration for {path} disabled: no home directory"),
    }
    (cmd, path)
}

/// The agent runs on Windows only in tests; its shell has no integration.
#[cfg(windows)]
fn shell_with_integration(shell_path: &str, _home: Option<&str>) -> (CommandBuilder, String) {
    (
        CommandBuilder::new(on_path(shell_path)),
        shell_path.to_string(),
    )
}

#[cfg(windows)]
fn login_shell(_home: Option<&str>) -> (CommandBuilder, String) {
    let path = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
    (CommandBuilder::new(&path), path)
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    /// Output without end, as fast as it is read.
    struct Flood;

    impl Read for Flood {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            buffer.fill(b'x');
            Ok(buffer.len())
        }
    }

    fn settle(sent: &AtomicU64) -> u64 {
        let mut last = u64::MAX;
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            thread::sleep(Duration::from_millis(50));
            let now = sent.load(Ordering::SeqCst);
            if now == last {
                return now;
            }
            last = now;
        }
        panic!("the reader never stopped");
    }

    #[test]
    fn an_ended_terminal_waits_for_a_slow_client_but_not_for_a_quiet_one() {
        let (_done, reader_done) = mpsc::channel::<()>();
        // Quiet, with room: given up on after DRAIN.
        let started = Instant::now();
        wait_for_the_last_output(&reader_done, &Window::default());
        assert!(started.elapsed() < DRAIN * 2);

        // Waiting only for credit: still waited on, until the window ends.
        let window = Arc::new(Window::default());
        window.state.lock().unwrap().0 = PTY_WINDOW;
        let waiting = {
            let window = window.clone();
            thread::spawn(move || wait_for_the_last_output(&reader_done, &window))
        };
        thread::sleep(DRAIN + Duration::from_millis(700));
        assert!(
            !waiting.is_finished(),
            "gave up on output the client will read"
        );
        window.end();
        waiting.join().unwrap();
    }

    /// Output in reads of an odd size, as a Unix terminal gives it (never a
    /// multiple of the chunk).
    struct OddFlood;

    impl Read for OddFlood {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let n = buffer.len().min(4095);
            buffer[..n].fill(b'y');
            Ok(n)
        }
    }

    /// A bare `Pty` for pumping, with one client recording what it gets.
    fn fake_pty(id: PtyId, emit: Emit) -> Arc<Pty> {
        Arc::new(Pty {
            id,
            input: mpsc::channel().0,
            master: Mutex::new(None),
            killer: Mutex::new(Box::new(NoKill)),
            window: Window::default(),
            ended: Mutex::new(false),
            reason: Mutex::new(None),
            replay: Mutex::new(ReplayLog::new(80, 24)),
            info: Mutex::new(PtyState {
                cols: 80,
                rows: 24,
                cwd: None,
                title: None,
                agent: None,
                exit: None,
                controller: None,
                started_ms: 0,
            }),
            clients: Mutex::new(BTreeMap::from([(1, emit)])),
        })
    }

    #[derive(Debug)]
    struct NoKill;

    impl ChildKiller for NoKill {
        fn kill(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(NoKill)
        }
    }

    #[test]
    fn reads_of_any_size_never_go_past_the_window() {
        let sent = Arc::new(AtomicU64::new(0));
        let emit: Emit = {
            let sent = sent.clone();
            Arc::new(move |envelope| {
                let Envelope::PtyData { bytes, .. } = envelope else {
                    panic!("only data");
                };
                sent.fetch_add(bytes.len() as u64, Ordering::SeqCst);
            })
        };
        let pty = fake_pty(7, emit);
        let pumping = {
            let pty = pty.clone();
            thread::spawn(move || pump(OddFlood, &pty))
        };
        assert_eq!(settle(&sent), PTY_WINDOW, "exactly the window, never past it");
        pty.window.credit(10_000);
        assert_eq!(settle(&sent), PTY_WINDOW + 10_000);
        pty.window.end();
        pumping.join().unwrap();
    }

    #[test]
    fn a_flood_stops_at_the_window_and_moves_on_with_credit() {
        let sent = Arc::new(AtomicU64::new(0));
        let frames = Arc::new(AtomicU64::new(0));
        let emit: Emit = {
            let (sent, frames) = (sent.clone(), frames.clone());
            Arc::new(move |envelope| {
                let Envelope::PtyData { id: 7, bytes, .. } = envelope else {
                    panic!("only data, for its own id");
                };
                assert!(bytes.len() <= PTY_CHUNK);
                sent.fetch_add(bytes.len() as u64, Ordering::SeqCst);
                frames.fetch_add(1, Ordering::SeqCst);
            })
        };
        let pty = fake_pty(7, emit);
        let pumping = {
            let pty = pty.clone();
            thread::spawn(move || pump(Flood, &pty))
        };
        assert_eq!(settle(&sent), PTY_WINDOW, "stops with a full window");
        assert_eq!(frames.load(Ordering::SeqCst), PTY_WINDOW / PTY_CHUNK as u64);
        pty.window.credit(3 * PTY_CHUNK as u64);
        assert_eq!(settle(&sent), PTY_WINDOW + 3 * PTY_CHUNK as u64);
        pty.window.end();
        pumping.join().unwrap();
        assert_eq!(sent.load(Ordering::SeqCst), PTY_WINDOW + 3 * PTY_CHUNK as u64);
    }

    #[test]
    fn nothing_is_sent_after_the_exit() {
        let emit: Emit = Arc::new(|envelope| panic!("sent {envelope:?} after the exit"));
        let pty = fake_pty(1, emit);
        *pty.ended.lock().unwrap() = true;
        pump(Flood, &pty);
    }
}

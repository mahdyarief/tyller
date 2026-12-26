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

mod attach;
mod shell;
mod terminal;

use std::collections::BTreeMap;
#[cfg(test)]
use std::io::Read;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{native_pty_system, ChildKiller, MasterPty, PtySize};
use tyller_pty_core::replay::ReplayLog;
use tyller_remote_protocol::message::{
    Envelope, PtyExitInfo, PtyFacts, PtyId, PtyInfo, PtySnapshot, PtySpec,
};
#[cfg(test)]
use tyller_remote_protocol::message::{PTY_CHUNK, PTY_WINDOW};

use shell::command;
use terminal::{pump, wait_for_the_last_output};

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
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "terminal host identity changed",
            ));
        }
        let mut inventory = self.inner.lock().unwrap();
        let pty = inventory
            .get(&id)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "terminal no longer exists"))?;
        let matches_live_session = {
            let info = pty.info.lock().unwrap();
            info.started_ms == started_ms && info.exit.is_none()
        };
        if !matches_live_session || !pty.clients.lock().unwrap().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "terminal identity changed or terminal is in use",
            ));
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

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests;

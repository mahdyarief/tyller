use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::{mpsc, oneshot, watch};

use crate::agent_detect::{AgentLink, AgentSignal, TerminalNotificationEvent};
use tyller_workspace_core::env::WorkspaceEnv;

use crate::attachment::{AttachToken, Attachment, LeaseEpoch};
use crate::presentation::PresentationClass;
use crate::queue::{OutputQueue, QueueDiagnostics};
use crate::replay::ReplayLog;
use crate::shell_init::{self, ShellControlEnv};
use crate::sink::PtySink;
use crate::terminal_colors::{ColorState, TerminalColors};

pub const AGENT_EVENT: &str = "tyller:agent-signal";
pub const NOTIFICATION_EVENT: &str = "tyller:terminal-notification";

mod pipeline;
pub use pipeline::{run, spawn_with, spawn_with_resume, Native, Parts};

/// What the running app hears from a terminal. The engine reports through
/// this and never touches Tauri, so it can move to a crate of its own.
pub trait PtyEvents: Send + Sync {
    /// An agent detector transition, in the legacy signal form.
    fn signal(&self, signal: AgentSignal);
    /// A bell or OSC notification from a program that is not a known agent.
    fn notify(&self, event: TerminalNotificationEvent);
    /// The terminal's title, cwd or agent changed.
    fn facts_changed(&self);
    /// The session ended and its frame was delivered.
    fn reaped(&self, id: u32);
    /// The agent that armed this shell ran to its end in live output (the
    /// shell's own `133;D`), so its conversation is over. Never called when
    /// the shell itself ends: an app quit looks exactly like that.
    fn agent_exited(&self, _id: u32) {}
}

struct InputMessage {
    bytes: Vec<u8>,
    /// Receives the write result; absent for fire-and-forget terminal replies.
    done: Option<oneshot::Sender<Result<(), String>>>,
}

/// What a remote viewer applies to a fresh model on (re)connect.
pub struct ReplaySnapshot {
    pub events: Vec<crate::replay::ReplayEvent>,
    /// Sequence after the last retained event; the stream resumes there.
    pub sequence: u64,
    pub cols: u16,
    pub rows: u16,
    /// Older output was evicted; the snapshot is the newest window only.
    pub truncated: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDiagnostics {
    shell_pid: u32,
    #[serde(flatten)]
    queue: QueueDiagnostics,
}

pub struct Session {
    /// This machine's PTY reader; a server's terminal has none.
    #[cfg(unix)]
    reader_control: Option<Arc<crate::unix_reader::ReaderControl>>,
    // Drop the Windows job before pipe handles. The waiter retains the master
    // and closes ConPTY while the reader drains the final output through EOF.
    #[cfg(windows)]
    _job: Option<crate::job::ProcessJob>,
    /// PID of the shell process. 0 means unknown; callers must skip checks when 0.
    pub shell_pid: u32,
    pub shell_program: String,
    /// Frontend pane (leaf) this terminal belongs to, when it reported one.
    pub pane_id: Option<u32>,
    /// Agent state shared with the control server's structured hooks.
    pub link: Arc<AgentLink>,
    /// The terminal's title, cwd and agent, for the monitor's tab list.
    pub facts: Arc<crate::facts::TerminalFacts>,
    /// One active window attachment and its writer lease.
    pub attachment: RwLock<Attachment>,
    /// Ordered record of everything the terminal emitted, so a new window can
    /// rebuild its view without the process restarting.
    pub replay: Arc<Mutex<ReplayLog>>,
    /// Bumped after every replay change and once more at exit, so a remote
    /// viewer waits on a notification instead of polling the log.
    pub replay_watch: watch::Sender<u64>,
    /// Set by the waiter thread once the child exited; `None` while it runs.
    pub exit_code: Arc<Mutex<Option<i32>>>,
    pub killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// The shell belongs to the terminal host: letting go of this view (the
    /// app quitting) detaches instead of ending it. Closing its tab still
    /// ends it, through `end`.
    hosted: bool,
    /// Set once the app lets go of a hosted shell on purpose.
    detached: AtomicBool,
    /// Feeds the per-session writer thread, which keeps input ordered and off
    /// every async worker.
    input: mpsc::Sender<InputMessage>,
    pub master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    pub output: Arc<OutputQueue>,
    /// What the reader answers colour queries from.
    colors: Arc<ColorState>,
    // Set only after output drains, so registration cannot reap a live queue.
    pub finished: Arc<AtomicBool>,
}

#[allow(dead_code)]
impl Session {
    pub fn host(&self) -> Arc<str> {
        self.attachment.read().unwrap().host()
    }

    pub fn authorizes(&self, host: &str, token: AttachToken, epoch: LeaseEpoch) -> bool {
        self.attachment
            .read()
            .unwrap()
            .authorizes(host, token, epoch)
    }

    pub fn replace_attachment(&self, attachment: Attachment) {
        *self.attachment.write().unwrap() = attachment;
    }

    pub fn attachment_token(&self) -> AttachToken {
        self.attachment.read().unwrap().token()
    }

    pub fn attachment_token_for_test(&self) -> AttachToken {
        self.attachment_token()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.output.close();
        #[cfg(unix)]
        if let Some(control) = &self.reader_control {
            control.cancel();
        }
        // If the session Arc is dropped without an explicit pty_close (e.g.
        // frontend disconnected, window crashed, dev HMR), the reader/waiter
        // threads would otherwise stay alive forever holding the child. Kill
        // the child here so the reader hits EOF and the threads unwind --
        // unless this view was detached, where the shell is not ours to end.
        let _ = self.end();
    }
}

impl Session {
    pub fn diagnostics(&self) -> OutputDiagnostics {
        OutputDiagnostics {
            shell_pid: self.shell_pid,
            queue: self.output.diagnostics(),
        }
    }

    /// Lets go of the shell without ending it (the app is quitting, and the
    /// shell belongs to the terminal host). Closing the tab ends it as before.
    pub fn detach(&self) {
        self.detached.store(true, Ordering::SeqCst);
    }

    pub fn is_detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    /// Whether this shell outlives the app (one the host owns).
    pub fn is_hosted(&self) -> bool {
        self.hosted
    }

    /// Ends the terminal's process, or does nothing for a session that was
    /// detached (the shell outlives this view).
    pub fn end(&self) -> Result<(), String> {
        if self.is_detached() {
            return Ok(());
        }
        self.killer
            .lock()
            .unwrap()
            .kill()
            .map_err(|e| e.to_string())
    }

    pub fn queue_closed(&self) -> bool {
        self.output.is_closed()
    }

    pub fn close_output(&self) {
        self.output.close();
        #[cfg(unix)]
        if let Some(control) = &self.reader_control {
            control.cancel();
        }
    }

    /// Installs the theme colour queries are answered from. A program that
    /// asked for scheme change reports (`CSI ? 2031 h`) hears about a flip at
    /// once, in order with every other terminal reply.
    pub fn set_colors(&self, colors: TerminalColors) {
        if let Some(scheme) = self.colors.update(colors) {
            let queued = self.input.try_send(InputMessage {
                bytes: scheme.report().to_vec(),
                done: None,
            });
            if queued.is_err() {
                log::debug!("pty colour scheme report dropped: input queue is full");
            }
        }
    }

    pub fn resize(&self, size: PtySize) -> Result<(), String> {
        let master = self.master.lock().unwrap();
        // A view re-asserting the size the shell already has (a focused
        // desktop pane) changes nothing, so it adds nothing to the replay.
        if master.is_some() && self.replay.lock().unwrap().size() == (size.cols, size.rows) {
            return Ok(());
        }
        let result = master
            .as_ref()
            .ok_or("PTY has exited")?
            .resize(size)
            .map_err(|e| e.to_string());
        if result.is_ok() {
            let seq = self
                .replay
                .lock()
                .unwrap()
                .push_resize(size.cols, size.rows);
            if let Ok(seq) = seq {
                let _ = self.replay_watch.send(seq);
            }
        }
        result
    }

    /// Playhead for a viewer that wakes on [`Self::subscribe_replay`].
    pub fn subscribe_replay(&self) -> watch::Receiver<u64> {
        self.replay_watch.subscribe()
    }

    /// Everything retained plus where live output resumes, for a remote
    /// viewer's first frame. `truncated` says older output was evicted.
    pub fn replay_snapshot(&self) -> ReplaySnapshot {
        let replay = self.replay.lock().unwrap();
        let (cols, rows) = replay.size();
        ReplaySnapshot {
            events: replay.replay_all().unwrap_or_default(),
            sequence: replay.sequence(),
            cols,
            rows,
            truncated: !replay.is_complete(),
        }
    }

    /// Events after `checkpoint`, for a viewer resuming a dropped stream.
    pub fn replay_after(
        &self,
        checkpoint: u64,
    ) -> Result<Vec<crate::replay::ReplayEvent>, crate::replay::ReplayError> {
        self.replay.lock().unwrap().replay_after(checkpoint)
    }

    pub fn replay_sequence(&self) -> u64 {
        self.replay.lock().unwrap().sequence()
    }

    /// The child's exit code, once the waiter has set it.
    pub fn exit_status(&self) -> Option<i32> {
        *self.exit_code.lock().unwrap()
    }

    /// The theme the desktop last pushed, so a remote model can draw the way
    /// this terminal does.
    pub fn theme(&self) -> Option<crate::terminal_colors::TerminalColors> {
        self.colors.snapshot()
    }

    /// A browser device with the input grant fits this shell to its screen.
    /// Like typing it takes no lease: one shell has one size and the last
    /// resizer (desktop view or browser) wins.
    pub fn resize_remote(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    /// Remote input shares the ordered writer queue with the desktop's own
    /// keystrokes but never needs the attachment lease: it takes no lease.
    pub async fn write_remote(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.write(bytes).await
    }

    /// The retained history plus the stream offset live output resumes at, for
    /// a window that rebuilds this terminal from scratch. The output queue is
    /// rebased to that offset under the replay lock, so nothing the snapshot
    /// holds is delivered again and nothing after it is lost.
    pub fn snapshot_history(
        &self,
    ) -> Result<(Vec<crate::replay::ReplayEvent>, u64), crate::replay::ReplayError> {
        let replay = self.replay.lock().unwrap();
        let events = replay.replay_all()?;
        let offset = replay.output_bytes();
        self.output.rebase(offset);
        Ok((events, offset))
    }

    pub fn size(&self) -> (u16, u16) {
        self.replay.lock().unwrap().size()
    }

    /// Queues `bytes` for the writer thread and resolves with the result of
    /// the actual pipe write, so callers still see real I/O errors in order.
    pub async fn write(&self, bytes: Vec<u8>) -> Result<(), String> {
        let (done, result) = oneshot::channel();
        self.input
            .send(InputMessage {
                bytes,
                done: Some(done),
            })
            .await
            .map_err(|_| "PTY input is closed".to_string())?;
        result
            .await
            .map_err(|_| "PTY input is closed".to_string())?
    }
}

// Serializes ConPTY create and close: overlapping pseudoconsole lifecycle
// calls corrupt the new console so its shell never pumps output (issue #356).
// Holders must not wait on anything that depends on the frontend: every
// terminal opened or closed meanwhile waits behind them.
#[cfg(windows)]
static CONPTY_LIFECYCLE_LOCK: Mutex<()> = Mutex::new(());

/// A panic inside a lifecycle call must not make every later terminal panic.
pub fn lock_lifecycle(lock: &Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn drop_session(session: Arc<Session>) {
    #[cfg(windows)]
    let _guard = lock_lifecycle(&CONPTY_LIFECYCLE_LOCK);
    drop(session);
}

/// What conhost can still hold when its console is closed is a final frame or
/// two; a megabyte of headroom is far more than that.
const CLOSE_OVERDRAFT: usize = 1024 * 1024;

/// Runs `close`, the drop of the ConPTY handle, under the lifecycle lock.
///
/// Closing a pseudoconsole blocks until conhost has written everything it
/// holds into the output pipe and the reader has taken it. A reader that is
/// waiting for credit (the frontend has not caught up on a backlog) would keep
/// `close`, and with it the lock that every `pty_open` needs, waiting for the
/// frontend for as long as the 30 second drain deadline. So the reader is made
/// unable to block on credit first, outside the lock; the lock then covers
/// only the close, which was its purpose.
pub fn close_pseudoconsole(output: &OutputQueue, lifecycle: &Mutex<()>, close: impl FnOnce()) {
    output.allow_overdraft(CLOSE_OVERDRAFT);
    let _guard = lock_lifecycle(lifecycle);
    close();
}

/// Everything a PTY needs from the host that is not the shell itself.
pub struct Host {
    pub id: u32,
    pub token: AttachToken,
    pub owner: Arc<str>,
    pub sink: Arc<dyn PtySink>,
    pub class: PresentationClass,
    /// Everything the app hears from this terminal (an app event in
    /// production, a recorder in tests).
    pub events: Arc<dyn PtyEvents>,
    pub pane_id: Option<u32>,
    pub link: Arc<AgentLink>,
    /// The terminal's title, cwd and agent, for the monitor's tab list.
    pub facts: Arc<crate::facts::TerminalFacts>,
    /// The theme colour queries are answered from; unknown until pushed.
    pub colors: Option<TerminalColors>,
}

impl Host {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: u32,
        token: AttachToken,
        events: Arc<dyn PtyEvents>,
        owner: Arc<str>,
        sink: Arc<dyn PtySink>,
        class: PresentationClass,
        pane_id: Option<u32>,
        colors: Option<TerminalColors>,
    ) -> Self {
        Self {
            id,
            token,
            owner,
            sink,
            class,
            events,
            pane_id,
            link: AgentLink::new(),
            facts: Arc::new(crate::facts::TerminalFacts::default()),
            colors,
        }
    }
}

/// Forgets the stored session only when the resume line reached the shell. A
/// line dropped by a full input queue leaves the session stored, so the next
/// start tries again instead of opening a plain shell for a live conversation.
pub fn forget_after_send(sent: bool, forget: &(dyn Fn() + Send + Sync)) {
    if sent {
        forget();
    }
}

/// A command typed into a fresh shell once it draws its first prompt (a
/// restored pane's agent resume), and what to do once it was typed.
pub struct ResumeLine {
    pub line: String,
    /// Runs after the line is written: the store forgets the session, so a
    /// crash loop cannot type it twice.
    pub written: Arc<dyn Fn() + Send + Sync>,
}

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    id: u32,
    token: AttachToken,
    events: Arc<dyn PtyEvents>,
    owner: Arc<str>,
    sink: Arc<dyn PtySink>,
    class: PresentationClass,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    workspace: WorkspaceEnv,
    blocks: bool,
    shell: Option<String>,
    control: Option<ShellControlEnv>,
    colors: Option<TerminalColors>,
    pane_id: Option<u32>,
    resume: Option<ResumeLine>,
) -> Result<Arc<Session>, String> {
    let host = Host::new(id, token, events, owner, sink, class, pane_id, colors);
    let size = PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    };
    // A server's terminal is its agent's; the app dispatches it to
    // `remote.rs` before asking for a local shell.
    if let WorkspaceEnv::Ssh { .. } = &workspace {
        return Err("a server's terminal is spawned by the app's remote module".to_string());
    }
    spawn_with_resume(
        host,
        size,
        move || shell_init::build_command(cwd, workspace, blocks, shell, control),
        resume,
    )
}

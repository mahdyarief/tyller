use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::{mpsc, oneshot, watch};

use crate::agent_detect::{
    AgentDetector, AgentLink, AgentSignal, Signal, TerminalNotificationEvent, Transition,
};
use tyller_workspace_core::env::WorkspaceEnv;

use crate::attachment::{AttachToken, Attachment, LeaseEpoch};
use crate::da_filter::DaFilter;
use crate::presentation::PresentationClass;
use crate::queue::{OutputQueue, QueueDiagnostics};
use crate::replay::ReplayLog;
use crate::shell_init::{self, ShellControlEnv};
use crate::sink::PtySink;
use crate::terminal_colors::{ColorState, TerminalColors};

pub const AGENT_EVENT: &str = "tyller:agent-signal";
pub const NOTIFICATION_EVENT: &str = "tyller:terminal-notification";

const READ_BUF: usize = 16 * 1024;
const EXIT_ACK_TIMEOUT: Duration = Duration::from_secs(30);
/// Writes queued ahead of the writer thread; a full queue applies async
/// backpressure to `pty_write` instead of growing without bound.
const INPUT_QUEUE: usize = 64;
// Three small threads per PTY: keep their stacks small. The reader calls
// Tauri's event emit, so it keeps a little more than the others.
const READER_STACK: usize = 256 * 1024;
const WRITER_STACK: usize = 128 * 1024;
const WAITER_STACK: usize = 256 * 1024;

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
        self.killer.lock().unwrap().kill().map_err(|e| e.to_string())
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

struct ChildKillGuard {
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
}

impl ChildKillGuard {
    fn new(killer: Box<dyn ChildKiller + Send + Sync>) -> Self {
        Self {
            killer: Some(killer),
        }
    }

    fn disarm(&mut self) {
        self.killer = None;
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        if let Some(mut k) = self.killer.take() {
            let _ = k.kill();
        }
    }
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
    spawn_with_resume(host, size, move || {
        shell_init::build_command(cwd, workspace, blocks, shell, control)
    }, resume)
}

/// A terminal's pieces, from this machine's PTY or a server's
/// (`remote.rs`), run by the same pipeline.
pub struct Parts {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn Child + Send + Sync>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub shell_program: String,
    /// What only this machine's PTY has; `None` for a server's.
    pub native: Option<Native>,
    /// The shell outlives this view: it belongs to the terminal host, so
    /// letting go detaches instead of ending it. A server's terminal and a
    /// local one are ours to end.
    pub hosted: bool,
}

pub struct Native {
    #[cfg(unix)]
    reader_control: Arc<crate::unix_reader::ReaderControl>,
}

/// A terminal with no resume line: what the tests and every pane that starts
/// a fresh shell use.
pub fn spawn_with(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
) -> Result<Arc<Session>, String> {
    spawn_with_resume(host, size, build_command, None)
}

pub fn spawn_with_resume(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    resume: Option<ResumeLine>,
) -> Result<Arc<Session>, String> {
    #[cfg(windows)]
    let _spawn_guard = lock_lifecycle(&CONPTY_LIFECYCLE_LOCK);

    let pty_system = native_pty_system();
    let pair = pty_system.openpty(size).map_err(|e| e.to_string())?;

    let mut cmd = build_command()?;
    let shell_program = crate::shell_init::launched_shell(&mut cmd);
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);

    // Kill the child if any of the pipe setup below fails so the spawned shell
    // can't outlive an aborted pty_open.
    let mut guard = ChildKillGuard::new(child.clone_killer());
    #[cfg(windows)]
    let reader: Box<dyn Read + Send> = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let (reader, reader_control) =
        crate::unix_reader::UnixPtyReader::new(pair.master.as_ref()).map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    guard.disarm();

    run(
        host,
        size,
        resume,
        Parts {
            master: pair.master,
            child,
            #[cfg(windows)]
            reader,
            #[cfg(unix)]
            reader: Box::new(reader),
            writer,
            shell_program,
            native: Some(Native {
                #[cfg(unix)]
                reader_control,
            }),
            hosted: false,
        },
    )
}

/// Runs a terminal's pieces: the output queue and replay, and the writer,
/// reader and waiter threads.
pub fn run(
    host: Host,
    size: PtySize,
    resume: Option<ResumeLine>,
    parts: Parts,
) -> Result<Arc<Session>, String> {
    let Host {
        id,
        token,
        owner,
        sink,
        class,
        events,
        pane_id,
        link,
        facts,
        colors,
    } = host;
    let Parts {
        master,
        mut child,
        mut reader,
        mut writer,
        shell_program,
        native,
        hosted,
    } = parts;
    let killer = child.clone_killer();
    #[cfg(unix)]
    let reader_control = native.as_ref().map(|n| n.reader_control.clone());
    let shell_pid = child.process_id().unwrap_or(0);

    #[cfg(windows)]
    let job = match child.process_id().filter(|_| native.is_some()) {
        Some(pid) => match crate::job::ProcessJob::create_for(pid) {
            Ok(j) => Some(j),
            Err(e) => {
                log::warn!("pty job-object setup failed for pid={pid}: {e}");
                None
            }
        },
        None => None,
    };

    let finished = Arc::new(AtomicBool::new(false));
    let output = Arc::new(OutputQueue::new(Some(sink.wake())));
    let (input, mut input_rx) = mpsc::channel::<InputMessage>(INPUT_QUEUE);
    let mut resume = resume;
    let color_state = Arc::new(ColorState::new(colors));

    sink.register(id, owner.clone(), output.clone(), class);
    // Until the threads below exist, a failure must not leave the hub holding
    // a queue nobody will ever drain.
    let registration = Registration {
        sink: sink.clone(),
        id,
        armed: true,
    };

    let (replay_watch, _replay_watch_rx) = watch::channel(0u64);
    let exit_code = Arc::new(Mutex::new(None));
    let session = Arc::new(Session {
        #[cfg(unix)]
        reader_control: reader_control.clone(),
        #[cfg(windows)]
        _job: job,
        shell_pid,
        shell_program,
        pane_id,
        link: link.clone(),
        facts: facts.clone(),
        attachment: RwLock::new(Attachment::new(owner.clone(), token)),
        replay: Arc::new(Mutex::new(ReplayLog::new(size.cols, size.rows))),
        replay_watch: replay_watch.clone(),
        exit_code: exit_code.clone(),
        killer: Mutex::new(killer),
        hosted,
        detached: AtomicBool::new(false),
        input: input.clone(),
        master: Arc::new(Mutex::new(Some(master))),
        output: output.clone(),
        colors: color_state.clone(),
        finished: finished.clone(),
    });

    // The writer thread owns the PTY input: one ordered queue for keystrokes,
    // pastes and terminal replies, with no per-write task or lock.
    let spawn_error =
        |what: &str, e: std::io::Error| format!("could not start PTY {what} thread: {e}");
    thread::Builder::new()
        .name("tyller-pty-writer".into())
        .stack_size(WRITER_STACK)
        .spawn(move || {
            while let Some(message) = input_rx.blocking_recv() {
                let result = writer.write_all(&message.bytes).map_err(|e| {
                    log::debug!("pty write failed: {e}");
                    e.to_string()
                });
                if let Some(done) = message.done {
                    let _ = done.send(result);
                }
            }
        })
        .map_err(|e| spawn_error("writer", e))?;

    let spawn_at = Instant::now();
    let output_r = output.clone();
    let replay_r = session.replay.clone();
    let replay_watch_r = replay_watch.clone();
    let facts_r = facts.clone();
    let events_r = events.clone();
    let reader_thread = thread::Builder::new()
        .name("tyller-pty-reader".into())
        .stack_size(READER_STACK)
        .spawn(move || {
            let mut buf = [0u8; READ_BUF];
            // Reused for every filtered read: no per-chunk allocation.
            let mut filtered: Vec<u8> = Vec::with_capacity(READ_BUF);
            let mut da_filter = DaFilter::with_colors(color_state);
            let mut agent_detect = AgentDetector::with_link(link).with_facts(
                facts_r.clone(),
                {
                    let events = events_r.clone();
                    Arc::new(move || events.facts_changed())
                },
            );
            let mut first_byte = false;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if output_r.is_closed() {
                            #[cfg(windows)]
                            continue;
                            #[cfg(not(windows))]
                            break;
                        }
                        if !first_byte {
                            first_byte = true;
                            log::debug!(
                                "pty first byte after {}ms",
                                spawn_at.elapsed().as_millis()
                            );
                        }
                        let read = &buf[..n];
                        agent_detect.process(read, |event| match event {
                            Signal::Transition(t) => {
                                if matches!(t, Transition::Exited) {
                                    events_r.agent_exited(id);
                                }
                                if facts_r.apply_transition(&t) {
                                    events_r.facts_changed();
                                }
                                events_r.signal(t.into_signal(id));
                            }
                            Signal::Notification(n) => events_r.notify(n.into_event(id)),
                            Signal::Prompt => {
                                // The shell can take input now, so a restored
                                // pane's resume command goes in exactly once.
                                if let Some(resume) = resume.take() {
                                    let mut bytes = resume.line.into_bytes();
                                    bytes.push(b'\n');
                                    let sent = input
                                        .try_send(InputMessage {
                                            bytes,
                                            done: None,
                                        })
                                        .is_ok();
                                    if !sent {
                                        log::debug!("resume line dropped: input queue is full");
                                    }
                                    forget_after_send(sent, &*resume.written);
                                }
                            }
                        });
                        let chunk: &[u8] = if da_filter.passes_through(read) {
                            read
                        } else {
                            filtered.clear();
                            da_filter.process(read, &mut filtered, |reply| {
                                // Replies share the ordered input queue; a full
                                // queue drops one rather than stalling output.
                                if input
                                    .try_send(InputMessage {
                                        bytes: reply.to_vec(),
                                        done: None,
                                    })
                                    .is_err()
                                {
                                    log::debug!("pty terminal reply dropped: input queue is full");
                                }
                            });
                            &filtered
                        };
                        if chunk.is_empty() {
                            continue;
                        }
                        let seq = replay_r.lock().unwrap().push_output(chunk);
                        if let Ok(seq) = seq {
                            let _ = replay_watch_r.send(seq);
                        }
                        if !output_r.push(chunk) {
                            #[cfg(windows)]
                            continue;
                            #[cfg(not(windows))]
                            break;
                        }
                    }
                    Err(e) => {
                        #[cfg(unix)]
                        {
                            output_r.fail_reading();
                            log::error!("pty reader failed: {e}");
                        }
                        #[cfg(windows)]
                        log::debug!("pty reader ended: {e}");
                        break;
                    }
                }
            }
            agent_detect.finish(|event| {
                if let Signal::Transition(t) = event {
                    if facts_r.apply_transition(&t) {
                        events_r.facts_changed();
                    }
                    events_r.signal(t.into_signal(id));
                }
            });
            output_r.finish_reading();
        })
        .map_err(|e| spawn_error("reader", e))?;

    let output_e = output;
    let finished_w = finished;
    let events_w = events.clone();
    let replay_e = session.replay.clone();
    let replay_watch_e = replay_watch.clone();
    let exit_code_e = exit_code.clone();
    #[cfg(windows)]
    let master_e = session.master.clone();
    thread::Builder::new()
        .name("tyller-pty-waiter".into())
        .stack_size(WAITER_STACK)
        .spawn(move || {
            let code = match child.wait() {
                Ok(status) => status.exit_code() as i32,
                Err(e) => {
                    log::warn!("pty child wait failed: {e}");
                    -1
                }
            };
            // Arm before ConPTY close and the join: both can depend on credit.
            output_e.begin_exit(EXIT_ACK_TIMEOUT);
            #[cfg(unix)]
            if let Some(control) = &reader_control {
                control.finish();
            }
            #[cfg(windows)]
            {
                // Closing ConPTY can emit a final frame. Keep the reader alive until EOF.
                let master = master_e.lock().unwrap().take();
                if native.is_some() {
                    close_pseudoconsole(&output_e, &CONPTY_LIFECYCLE_LOCK, move || drop(master));
                } else {
                    drop(master);
                }
            }
            if let Err(e) = reader_thread.join() {
                log::error!("pty reader thread panicked: {e:?}");
                output_e.fail_reading();
                output_e.finish_reading();
            }
            // The hub sends the exit frame once the reader drained and every
            // data frame was acknowledged (or the drain deadline passed).
            output_e.set_exit_code(code);
            output_e.wait_finished();
            *exit_code_e.lock().unwrap() = Some(code);
            finished_w.store(true, Ordering::Release);
            // The final value is a wake-up even when the sequence is unchanged.
            let seq = replay_e.lock().unwrap().sequence();
            let _ = replay_watch_e.send(seq);
            events_w.reaped(id);
        })
        .map_err(|e| spawn_error("waiter", e))?;

    registration.disarm();
    Ok(session)
}

/// Unregisters a PTY from the hub unless the spawn completed.
struct Registration {
    sink: Arc<dyn PtySink>,
    id: u32,
    armed: bool,
}

impl Registration {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if self.armed {
            self.sink.unregister(self.id);
        }
    }
}

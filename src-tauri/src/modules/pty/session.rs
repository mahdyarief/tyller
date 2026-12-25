use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tauri::{AppHandle, Emitter, Manager};
use tyller_state::agents::reducer::SignalKind;
use tokio::sync::{mpsc, oneshot, watch};

use super::agent_detect::{
    local_host_name, AgentDetector, AgentLink, Signal, TerminalNotificationEvent, Silence, Transition,
};
use super::da_filter::DaFilter;
use super::hub::{Command, Hub};
#[cfg(feature = "native-vt")]
use super::native::{NativeFailure, NativeModel};
use super::presentation::PresentationClass;
use super::queue::{OutputQueue, QueueDiagnostics};
use super::shell_init;
use super::terminal_colors::{ColorState, TerminalColors};
use crate::modules::agent_state;
use crate::modules::workspace::WorkspaceEnv;

pub(super) const NATIVE_INIT_FAILURE: &str = "native terminal initialization failed:";

const AGENT_EVENT: &str = "tyller:agent-signal";
const NOTIFICATION_EVENT: &str = "tyller:terminal-notification";

const READ_BUF: usize = 16 * 1024;
const EXIT_ACK_TIMEOUT: Duration = Duration::from_secs(30);
/// Writes queued ahead of the writer thread; a full queue applies async
/// backpressure to `pty_write` instead of growing without bound.
const INPUT_QUEUE: usize = 64;
const MAX_WRITE_BYTES: usize = 64 * 1024;
// Three small threads per PTY: keep their stacks small. The reader calls
// Tauri's event emit, so it keeps a little more than the others.
const READER_STACK: usize = 256 * 1024;
const WRITER_STACK: usize = 128 * 1024;
const WAITER_STACK: usize = 256 * 1024;

#[cfg(all(test, unix))]
#[path = "tests/agent_inputs.rs"]
mod agent_inputs_tests;

struct InputMessage {
    payload: InputPayload,
    cancel: Option<watch::Receiver<bool>>,
    /// Receives the write result; absent for fire-and-forget terminal replies.
    done: Option<oneshot::Sender<Result<(), String>>>,
}

#[cfg(feature = "native-vt")]
pub(super) enum NativeWait {
    Written,
    Failed,
    Typed,
    Stopped,
    TimedOut,
}

enum InputPayload {
    Bytes(Vec<u8>),
    #[cfg(feature = "native-vt")]
    Native(super::native_input::NativeInput),
    /// Tyller's own paste: the writer refuses it while mode 2004 is off.
    #[cfg(feature = "native-vt")]
    OwnPaste(String),
}

impl InputMessage {
    fn deliver(
        self,
        writer: &mut impl Write,
        #[cfg(feature = "native-vt")] native: Option<&NativePane>,
    ) {
        let abandoned = self.done.as_ref().is_some_and(|done| done.is_closed());
        let cancelled = self.cancel.as_ref().is_some_and(|cancel| *cancel.borrow());
        let result = if abandoned {
            Err("abandoned".into())
        } else if cancelled {
            Err("turn cancelled".into())
        } else {
            let bytes = match self.payload {
                InputPayload::Bytes(bytes) => Ok(bytes),
                #[cfg(feature = "native-vt")]
                InputPayload::Native(input) => native
                    .ok_or_else(|| "PTY uses the webview terminal".to_string())
                    .and_then(|native| {
                        native.run("encode input", |model| {
                            super::native_input::encode(input, &mut model.terminal)
                        })
                    }),
                #[cfg(feature = "native-vt")]
                InputPayload::OwnPaste(text) => native
                    .ok_or_else(|| "PTY uses the webview terminal".to_string())
                    .and_then(|native| {
                        native.run("encode input", |model| {
                            super::native_input::encode_own(
                                super::native_input::NativeInput::Paste { text },
                                &mut model.terminal,
                            )
                        })
                    }),
            };
            bytes.and_then(|bytes| {
                for chunk in bytes.chunks(MAX_WRITE_BYTES) {
                    writer.write_all(chunk).map_err(|e| {
                        log::debug!("pty write failed: {e}");
                        e.to_string()
                    })?;
                }
                Ok(())
            })
        };
        if let Some(done) = self.done {
            let _ = done.send(result);
        }
    }
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(super) struct OutputDiagnostics {
    shell_pid: u32,
    #[serde(flatten)]
    queue: QueueDiagnostics,
}

pub struct Session {
    /// Monotonic spawn generation: distinguishes a recycled numeric PTY id
    /// from the original session that used it (remote stream/write pinning).
    pub generation: u64,
    /// `None` for a hosted shell: its reader is a channel, not a PTY fd.
    #[cfg(unix)]
    reader_control: Option<Arc<super::unix_reader::ReaderControl>>,
    // Drop the Windows job before pipe handles. The waiter retains the master
    // and closes ConPTY while the reader drains the final output through EOF.
    #[cfg(windows)]
    _job: Option<crate::modules::proc::job::ProcessJob>,
    /// PID of the shell process. 0 means unknown; callers must skip checks when 0.
    pub shell_pid: u32,
    pub shell_program: String,
    /// The shell belongs to the terminal host (`tyller-agent host`): it
    /// outlives this process, and only an explicit stop ends it.
    pub hosted: bool,
    /// Frontend pane (leaf) this terminal belongs to, when it reported one.
    pub pane_id: Option<u32>,
    /// Agent state shared with the control server's structured hooks.
    pub link: Arc<AgentLink>,
    close_agent: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Label of the webview that opened this PTY and receives its output.
    pub owner: Arc<str>,
    pub killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    /// Feeds the per-session writer thread, which keeps input ordered and off
    /// every async worker.
    input: mpsc::Sender<InputMessage>,
    /// Set once a person types in this terminal; Tyller's own queued paste and
    /// Enter are cancelled by it before they are written.
    touched: watch::Sender<bool>,
    /// When a person last typed here, in Unix milliseconds; 0 for never.
    typed_at: std::sync::atomic::AtomicU64,
    /// How much a person has entered since their last Enter, in bytes.
    line: std::sync::atomic::AtomicUsize,
    /// When a person last pressed Enter, and how much text went with it.
    submitted: watch::Sender<(u64, usize)>,
    pub master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    output: Arc<OutputQueue>,
    /// What the reader answers colour queries from.
    colors: Arc<ColorState>,
    #[cfg(feature = "native-vt")]
    native: Option<Arc<NativePane>>,
    // Set only after output drains, so registration cannot reap a live queue.
    pub(super) finished: Arc<AtomicBool>,
    /// The process was reaped. `finished` can stay unset long after that: it
    /// also waits for a desktop view to take the last output.
    pub(super) exited: Arc<AtomicBool>,
    /// The process is the agent of a worker or coordinator, not a shell.
    is_agent: AtomicBool,
    /// The folder the reader last recorded for this pane.
    pub(super) cwd: Arc<Mutex<Option<String>>>,
    /// One-time agent resume: typed after the shell's first prompt.
    resume: Arc<Mutex<ResumeSlot>>,
}

#[cfg(feature = "native-vt")]
struct NativePane {
    id: u32,
    model: Mutex<Option<NativeModel>>,
    output: Arc<OutputQueue>,
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    #[cfg(unix)]
    reader_control: Option<Arc<super::unix_reader::ReaderControl>>,
}

#[cfg(feature = "native-vt")]
impl NativePane {
    fn run<T>(
        &self,
        operation: &'static str,
        run: impl FnOnce(&mut NativeModel) -> Result<T, NativeFailure>,
    ) -> Result<T, String> {
        // Catch while holding the guard so an unwind cannot poison it. Removing
        // the model under that same guard prevents any subsequent Ghostty call.
        let mut slot = self.model.lock().unwrap();
        let model = slot.as_mut().ok_or("Native terminal failed")?;
        let result = catch_native(|| run(model));
        let error = if model.terminal.callback_panicked() {
            "terminal callback panicked".into()
        } else {
            match result {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(NativeFailure::Request(error))) => return Err(error),
                Ok(Err(NativeFailure::Fault(error))) => error,
                Err(error) => error.into(),
            }
        };
        let failed = slot.take();
        self.output.fail_native();
        drop(slot);
        #[cfg(unix)]
        if let Some(control) = &self.reader_control {
            control.cancel();
        }
        log::warn!(
            "native terminal {operation} failed for PTY id={}: {error}",
            self.id
        );
        if let Err(error) = self.killer.lock().unwrap().kill() {
            log::debug!(
                "native terminal failure: kill id={} returned {error}",
                self.id
            );
        }
        // Destruction belongs to this pane too, including during recovery.
        let _ = catch_native(|| drop(failed));
        Err("Native terminal failed".into())
    }
}

#[cfg(feature = "native-vt")]
fn catch_native<T>(run: impl FnOnce() -> T) -> Result<T, &'static str> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).map_err(|_| "terminal panicked")
}

impl Drop for Session {
    fn drop(&mut self) {
        // Wave 1: owners stay alive independently of view maps. Dropping
        // a view/registration must not kill the child; only an explicit
        // validated stop (see `pty_stop`/`reap`) kills. Output closes so
        // reader/waiter threads unwind without stranding the process.
        self.output.close();
        self.close_agent();
        #[cfg(unix)]
        if let Some(control) = &self.reader_control {
            control.cancel();
        }
    }
}

impl Session {
    pub(crate) fn typed_at(&self) -> u64 {
        self.typed_at.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub(crate) fn submitted(&self) -> watch::Receiver<(u64, usize)> {
        self.submitted.subscribe()
    }
    #[cfg(all(test, unix))]
    pub(crate) fn replay_snapshot(&self) -> (u64, u64, Vec<u8>) { self.output.replay_snapshot() }
    pub(crate) fn replay_since(&self, seq: u64) -> super::queue::ReplaySince { self.output.replay_since(seq) }
    /// Output that rebuilds this terminal for a viewer that starts empty. A
    /// log that lost its front cannot do that, so the host's own model writes
    /// the terminal down; only an idle shell keeps the log, with its marks.
    pub(crate) fn replay_view(&self) -> super::queue::ReplayLog {
        let log = self.output.replay_log();
        #[cfg(feature = "native-vt")]
        if log.cut && !super::queue::idle_shell(&log.bytes) {
            if let Some(view) = self.model_view() {
                return view;
            }
        }
        log
    }
    #[cfg(feature = "native-vt")]
    fn model_view(&self) -> Option<super::queue::ReplayLog> {
        // Only the copy is taken under the lock the reader needs. A failure
        // here must not end the terminal, as a failed `run` does.
        let frozen = self.native.as_ref()?.run("freeze", |model| {
            Ok((model.terminal.freeze(), self.output.replay_seq(), model.grid()))
        });
        let (frozen, seq, (cols, rows)) = frozen.ok()?;
        match frozen.and_then(|frozen| frozen.replay()) {
            Ok(bytes) => Some(super::queue::ReplayLog {
                seq,
                bytes,
                sizes: vec![(0, cols, rows)],
                cut: false,
            }),
            Err(error) => {
                log::warn!("terminal snapshot from the model failed: {error}");
                None
            }
        }
    }
    /// A shell at its prompt that no window holds and no browser streams.
    pub(crate) fn unused(&self) -> bool {
        let held = self.output.attached() && !crate::modules::web_remote::is_headless();
        !held && self.output.unwatched() && !self.has_foreground_job()
    }
    /// Freebuff runs in this terminal, so Tyller writes nothing into it.
    pub(super) fn runs_freebuff(&self) -> bool {
        self.link.is_freebuff()
            || self.shell_pid != 0 && super::foreground::runs_freebuff(self.shell_pid)
    }
    /// Something runs that a close would end: a child of the shell, or the agent itself.
    pub(super) fn has_process(&self) -> bool {
        self.is_agent.load(Ordering::Acquire) && !self.exited.load(Ordering::Acquire)
            || self.shell_pid != 0 && super::foreground::shell_has_children(self.shell_pid)
    }
    /// A job owns the terminal (its foreground group is not the shell's).
    pub(crate) fn has_foreground_job(&self) -> bool {
        if self.shell_pid == 0 {
            return false;
        }
        #[cfg(unix)]
        {
            let leader = self
                .master
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|master| master.process_group_leader());
            matches!(leader, Some(pid) if pid > 0 && pid as u32 != self.shell_pid)
        }
        #[cfg(windows)]
        {
            super::foreground::shell_has_children(self.shell_pid)
        }
    }
    pub(crate) fn replay_subscribe(&self) -> watch::Receiver<u64> { self.output.replay_subscribe() }
    pub(crate) fn colors_now(&self) -> Option<TerminalColors> { self.colors.snapshot() }
    /// The shell's grid as the kernel has it, whoever resized it last.
    pub(crate) fn size_now(&self) -> Option<(u16, u16)> {
        let master = self.master.lock().unwrap();
        let size = master.as_ref()?.get_size().ok()?;
        Some((size.cols, size.rows))
    }
    pub(crate) fn is_finished(&self) -> bool { self.finished.load(std::sync::atomic::Ordering::Acquire) }
    pub(crate) fn exit_code_now(&self) -> Option<i32> { self.output.summary().exit_code }
    pub(super) fn diagnostics(&self) -> OutputDiagnostics {
        OutputDiagnostics {
            shell_pid: self.shell_pid,
            queue: self.output.diagnostics(),
        }
    }

    #[cfg(all(test, unix))]
    pub(super) fn queue_closed(&self) -> bool {
        self.output.is_closed()
    }

    pub(super) fn close_output(&self) {
        self.output.close();
        #[cfg(unix)]
        if let Some(control) = &self.reader_control {
            control.cancel();
        }
    }

    pub(super) fn close_agent(&self) {
        if let Some(close) = &self.close_agent {
            close();
        }
    }

    /// Installs the theme colour queries are answered from. A program that
    /// asked for scheme change reports (`CSI ? 2031 h`) hears about a flip at
    /// once, in order with every other terminal reply.
    pub(super) fn set_colors(&self, colors: TerminalColors) -> Result<(), String> {
        #[cfg(feature = "native-vt")]
        if let Some(native) = &self.native {
            return native.run("set colors", |model| {
                model.set_colors(colors).map_err(NativeFailure::Fault)?;
                self.colors.set_scheme_reports(
                    model
                        .terminal
                        .mode(2031, false)
                        .map_err(NativeFailure::fault)?,
                );
                if let Some(scheme) = self.colors.update(colors) {
                    queue_reply(&self.input, scheme.report().to_vec());
                }
                queue_reply(&self.input, model.collect_effects(&self.output));
                Ok(())
            });
        }
        if let Some(scheme) = self.colors.update(colors) {
            let queued = self.input.try_send(InputMessage {
                payload: InputPayload::Bytes(scheme.report().to_vec()),
                cancel: None,
                done: None,
            });
            if queued.is_err() {
                log::debug!("pty colour scheme report dropped: input queue is full");
            }
        }
        Ok(())
    }

    pub(crate) fn resize(&self, size: PtySize) -> Result<(), String> {
        let master = self.master.lock().unwrap();
        let master = master.as_ref().ok_or("PTY has exited")?;
        if let Some(old) = master.get_size().ok().filter(|old| (old.cols, old.rows) != (size.cols, size.rows)) {
            self.output.record_size((old.cols, old.rows), (size.cols, size.rows));
        }
        #[cfg(feature = "native-vt")]
        if let Some(native) = &self.native {
            native.run("resize", |model| {
                model.resize(size.cols, size.rows, size.pixel_width, size.pixel_height)?;
                model.dirty(&self.output, Instant::now());
                Ok(())
            })?;
        }
        master.resize(size).map_err(|e| e.to_string())
    }

    /// Queues `bytes` for the writer thread and resolves with the result of
    /// the actual pipe write, so callers still see real I/O errors in order.
    pub(crate) async fn write(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.queue_write(bytes, None).await
    }

    /// Arms a one-time resume line, typed on the first prompt the shell draws,
    /// or now if a fast shell already drew it.
    pub fn arm_resume(&self, resume: ResumeLine) {
        {
            let mut slot = self.resume.lock().unwrap();
            if !slot.prompted {
                slot.line = Some(resume);
                return;
            }
        }
        type_resume(&self.input, resume);
    }

    #[cfg(feature = "native-vt")]
    pub(super) async fn write_native(
        &self,
        input: super::native_input::NativeInput,
    ) -> Result<(), String> {
        if self.native.is_none() {
            return Err("PTY uses the webview terminal".into());
        }
        self.enqueue(InputPayload::Native(input), None).await
    }

    #[cfg(feature = "native-vt")]
    pub(super) fn native_tick(&self, refresh: bool) {
        if let Some(native) = &self.native {
            let _ = native.run("capture", |model| {
                model
                    .capture(&self.output, refresh)
                    .map_err(NativeFailure::Fault)
            });
        }
    }

    #[cfg(feature = "native-vt")]
    pub(super) fn native_intent(
        &self,
        intent: super::native::NativeIntent,
    ) -> Result<Option<String>, String> {
        self.native
            .as_ref()
            .ok_or("PTY uses the webview terminal")?
            .run("intent", |model| {
                let result = model.intent(intent)?;
                if result.is_none() {
                    queue_reply(&self.input, model.collect_effects(&self.output));
                }
                Ok(result)
            })
    }

    #[cfg(feature = "native-vt")]
    pub(super) fn native_mode(&self, mode: u16) -> Result<bool, String> {
        let native = self
            .native
            .as_ref()
            .ok_or("PTY uses the webview terminal")?;
        native.run("mode", |model| {
            model
                .terminal
                .mode(mode, false)
                .map_err(NativeFailure::fault)
        })
    }

    #[cfg(feature = "native-vt")]
    pub(super) fn typed(&self) -> bool {
        *self.touched.borrow()
    }

    #[cfg(feature = "native-vt")]
    pub(super) fn queue_native_blocking(
        &self,
        input: super::native_input::NativeInput,
        still: impl Fn() -> bool,
        limit: Duration,
    ) -> NativeWait {
        self.queue_native_waiting(InputPayload::Native(input), still, limit)
    }

    /// Queues Tyller's own paste and waits for the write result. The writer
    /// refuses it when mode 2004 is off at that moment.
    #[cfg(feature = "native-vt")]
    pub(super) fn queue_own_paste_blocking(
        &self,
        text: String,
        still: impl Fn() -> bool,
        limit: Duration,
    ) -> NativeWait {
        self.queue_native_waiting(InputPayload::OwnPaste(text), still, limit)
    }

    /// Waits for the actual write result, so a dropped Enter is not "sent".
    /// Gives up after `limit`, still asking `still`, and drops the receiver so
    /// the writer skips the input if nobody waits for it any more.
    #[cfg(feature = "native-vt")]
    fn queue_native_waiting(
        &self,
        payload: InputPayload,
        still: impl Fn() -> bool,
        limit: Duration,
    ) -> NativeWait {
        const STEP: Duration = Duration::from_millis(10);
        if self.typed() {
            return NativeWait::Typed;
        }
        let started = Instant::now();
        let (done, result) = oneshot::channel();
        let mut message = InputMessage {
            payload,
            cancel: Some(self.touched.subscribe()),
            done: Some(done),
        };
        loop {
            if !still() {
                return NativeWait::Stopped;
            }
            if self.typed() {
                return NativeWait::Typed;
            }
            if started.elapsed() >= limit {
                return NativeWait::TimedOut;
            }
            match self.input.try_send(message) {
                Ok(()) => break,
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    return NativeWait::Failed
                }
                Err(mpsc::error::TrySendError::Full(back)) => {
                    message = back;
                    thread::sleep(STEP);
                }
            }
        }
        let mut result = result;
        loop {
            match result.try_recv() {
                Ok(Ok(())) => return NativeWait::Written,
                Ok(Err(_)) => return NativeWait::Failed,
                Err(oneshot::error::TryRecvError::Closed) => {
                    return NativeWait::Failed
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
            if !still() {
                return NativeWait::Stopped;
            }
            if self.typed() {
                return NativeWait::Typed;
            }
            if started.elapsed() >= limit {
                return NativeWait::TimedOut;
            }
            thread::sleep(STEP);
        }
    }

    pub(super) async fn queue_write(
        &self,
        bytes: Vec<u8>,
        cancel: Option<watch::Receiver<bool>>,
    ) -> Result<(), String> {
        self.enqueue(InputPayload::Bytes(bytes), cancel).await
    }

    async fn enqueue(
        &self,
        payload: InputPayload,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> Result<(), String> {
        if cancel.is_none() && !is_focus_report(&payload) && !is_wheel_report(&payload) {
            self.touched.send_replace(true);
        }
        if cancel.is_none() && person_typed(&payload) {
            use std::sync::atomic::Ordering::Relaxed;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            self.typed_at.store(now, Relaxed);
            let (text, enter) = entered(&payload);
            let line = self.line.fetch_add(text, Relaxed) + text;
            if enter {
                self.line.store(0, Relaxed);
                self.submitted.send_replace((now, line));
            }
        }
        let reserve = self.input.reserve();
        let permit = if let Some(token) = &mut cancel {
            tokio::select! {
                biased;
                Ok(_) = token.wait_for(|value| *value) => return Err("turn cancelled".into()),
                permit = reserve => permit,
            }
        } else {
            reserve.await
        }
        .map_err(|_| "PTY input is closed".to_string())?;
        let (done, result) = oneshot::channel();
        permit.send(InputMessage {
            payload,
            cancel,
            done: Some(done),
        });
        result
            .await
            .map_err(|_| "PTY input is closed".to_string())?
    }
}

fn is_focus_report(payload: &InputPayload) -> bool {
    match payload {
        InputPayload::Bytes(bytes) => {
            bytes.as_slice() == b"\x1b[I" || bytes.as_slice() == b"\x1b[O"
        }
        #[cfg(feature = "native-vt")]
        InputPayload::Native(super::native_input::NativeInput::Focus { .. }) => true,
        #[cfg(feature = "native-vt")]
        InputPayload::Native(_) | InputPayload::OwnPaste(_) => false,
    }
}

/// Input that can leave text in the terminal. Clicks, scrolling, focus and what
/// the terminal answers by itself cannot.
fn person_typed(payload: &InputPayload) -> bool {
    match payload {
        InputPayload::Bytes(bytes) => !only_reports(bytes),
        #[cfg(feature = "native-vt")]
        InputPayload::Native(input) => {
            use super::native_input::NativeInput as Input;
            !matches!(input, Input::Focus { .. } | Input::Mouse { .. } | Input::Arrows { .. })
        }
        // Tyller's own paste.
        #[cfg(feature = "native-vt")]
        InputPayload::OwnPaste(_) => false,
    }
}

/// How much text the input holds, and whether it ends with Enter.
fn entered(payload: &InputPayload) -> (usize, bool) {
    match payload {
        InputPayload::Bytes(bytes) => {
            let enter = bytes.ends_with(b"\r") && !bytes.ends_with(b"\x1b\r")
                || matches!(bytes.as_slice(), b"\x1b[13u" | b"\x1b[13;1u" | b"\x1b[13;1:1u");
            let keys = bytes.starts_with(b"\x1b") && !bytes.starts_with(b"\x1b[200~");
            (if keys { 0 } else { bytes.len() }, enter)
        }
        #[cfg(feature = "native-vt")]
        InputPayload::Native(input) => {
            use super::native_input::NativeInput as Input;
            match input {
                Input::Paste { text } => (text.len(), false),
                Input::Submit { text } => (text.len(), true),
                // Enter and keypad Enter, pressed without Shift, Ctrl, Alt or Super.
                Input::Key { key: 58 | 97, action: 1, mods, .. } => (0, mods & 15 == 0),
                Input::Key { action: 1 | 2, utf8, .. } => (utf8.as_ref().map_or(0, String::len), false),
                _ => (0, false),
            }
        }
        #[cfg(feature = "native-vt")]
        InputPayload::OwnPaste(_) => (0, false),
    }
}

/// Only mouse and focus reports, answers to queries, and the plain up and down
/// arrows that a scroll turns into in a full-screen program.
fn only_reports(mut rest: &[u8]) -> bool {
    while !rest.is_empty() {
        // An old mouse report has three bytes after its head.
        if rest.starts_with(b"\x1b[M") && rest.len() >= 6 {
            rest = &rest[6..];
            continue;
        }
        let len = if let Some(body) = rest.strip_prefix(b"\x1b[") {
            let Some(end) = body.iter().position(|b| (0x40..=0x7e).contains(b)) else {
                return false;
            };
            // No key sends a private mark.
            let private = matches!(body.first(), Some(b'?' | b'<' | b'>' | b'='));
            let answer = matches!(body[end], b'R' | b'c' | b'n' | b't' | b'M')
                && body.first().is_some_and(u8::is_ascii_digit);
            let bare = end == 0 && matches!(body[0], b'I' | b'O' | b'A' | b'B');
            if !(private || answer || bare) {
                return false;
            }
            2 + end + 1
        } else if rest.starts_with(b"\x1bOA") || rest.starts_with(b"\x1bOB") {
            3
        } else if rest.starts_with(b"\x1b]") || rest.starts_with(b"\x1bP") {
            let bell = rest.iter().position(|b| *b == 7).map(|at| at + 1);
            let end = rest[2..].windows(2).position(|w| w == b"\x1b\\").map(|at| at + 4);
            match [bell, end].into_iter().flatten().min() {
                Some(len) => len,
                None => return false,
            }
        } else {
            return false;
        };
        rest = &rest[len..];
    }
    true
}

/// Only complete wheel reports: a person who scrolls has typed nothing.
fn is_wheel_report(payload: &InputPayload) -> bool {
    matches!(payload, InputPayload::Bytes(bytes) if only_wheel_reports(bytes))
}

fn only_wheel_reports(mut rest: &[u8]) -> bool {
    // 64 is up and 65 is down; 4, 8 and 16 are Shift, Alt and Ctrl.
    let wheel = |button: u32| matches!(button & !28, 64 | 65);
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        if let Some(sgr) = rest.strip_prefix(b"\x1b[<") {
            let Some(end) = sgr.iter().position(|b| !b.is_ascii_digit() && *b != b';') else {
                return false;
            };
            let numbers: Option<Vec<u32>> = std::str::from_utf8(&sgr[..end])
                .ok()
                .and_then(|text| text.split(';').map(|n| n.parse().ok()).collect());
            if sgr[end] != b'M' || !matches!(numbers.as_deref(), Some([b, _, _]) if wheel(*b)) {
                return false;
            }
            rest = &sgr[end + 1..];
        } else if let Some([button, col, row, tail @ ..]) = rest.strip_prefix(b"\x1b[M") {
            if *button < 32 || !wheel(u32::from(*button) - 32) || *col < 33 || *row < 33 {
                return false;
            }
            rest = tail;
        } else {
            return false;
        }
    }
    true
}

fn queue_reply(input: &mpsc::Sender<InputMessage>, bytes: Vec<u8>) {
    if !bytes.is_empty()
        && input
            .try_send(InputMessage {
                payload: InputPayload::Bytes(bytes),
                cancel: None,
                done: None,
            })
            .is_err()
    {
        log::debug!("pty terminal reply dropped: input queue is full");
    }
}

// Serializes ConPTY create and close: overlapping pseudoconsole lifecycle
// calls corrupt the new console so its shell never pumps output (issue #356).
// Holders must not wait on anything that depends on the frontend: every
// terminal opened or closed meanwhile waits behind them.
#[cfg(windows)]
static CONPTY_LIFECYCLE_LOCK: Mutex<()> = Mutex::new(());

/// A panic inside a lifecycle call must not make every later terminal panic.
#[cfg(any(windows, test))]
fn lock_lifecycle(lock: &Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn drop_session(session: Arc<Session>) {
    #[cfg(windows)]
    let _guard = lock_lifecycle(&CONPTY_LIFECYCLE_LOCK);
    drop(session);
}

/// What conhost can still hold when its console is closed is a final frame or
/// two; a megabyte of headroom is far more than that.
#[cfg(any(windows, test))]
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
#[cfg(any(windows, test))]
fn close_pseudoconsole(output: &OutputQueue, lifecycle: &Mutex<()>, close: impl FnOnce()) {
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

    fn kill(&mut self) {
        if let Some(mut k) = self.killer.take() {
            let _ = k.kill();
        }
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

type CommitOpen = Box<dyn FnOnce(&Arc<Session>) -> Result<(), String> + Send>;

/// A command typed into a fresh shell once it draws its first prompt (a
/// restored pane's agent resume), and what to do once it was typed.
pub struct ResumeLine {
    pub line: String,
    /// Runs after the line is written: the store forgets the session, so a
    /// crash loop cannot type it twice.
    pub written: Arc<dyn Fn() + Send + Sync>,
}

struct ResumeSlot {
    line: Option<ResumeLine>,
    prompted: bool,
}

fn type_resume(input: &mpsc::Sender<InputMessage>, resume: ResumeLine) {
    let mut bytes = resume.line.into_bytes();
    bytes.push(b'\n');
    let sent = input
        .try_send(InputMessage {
            payload: InputPayload::Bytes(bytes),
            cancel: None,
            done: None,
        })
        .is_ok();
    if !sent {
        log::debug!("resume line dropped: input queue is full");
    }
    forget_after_send(sent, &*resume.written);
}

/// Forgets the stored session only when the resume line reached the shell. A
/// dropped write (full queue, finished session) leaves it stored so the next
/// start tries again instead of opening a plain shell for a live conversation.
pub fn forget_after_send(sent: bool, forget: &(dyn Fn() + Send + Sync)) {
    if sent {
        forget();
    }
}

/// Everything a PTY needs from the host that is not the shell itself.
pub(super) struct Host {
    pub id: u32,
    pub owner: Arc<str>,
    pub hub: Hub,
    pub class: PresentationClass,
    /// Agent detector transitions.
    pub signal: Arc<dyn Fn(Transition) + Send + Sync>,
    /// Called when an agent is seen to exit (OSC 133;D while armed), so its
    /// resumable session can be forgotten.
    pub agent_exited: Arc<dyn Fn(u32) + Send + Sync>,
    /// Bell and OSC notifications from programs that are not known agents.
    pub notify: Arc<dyn Fn(TerminalNotificationEvent) + Send + Sync>,
    /// The shell moved to another folder; true when the pane has it now.
    pub cwd: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// This machine's name for a shell on it; `None` for SSH and WSL.
    pub local_host: Option<String>,
    pub pane_id: Option<u32>,
    pub link: Arc<AgentLink>,
    pub close_agent: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Install the live session and agent projection before reading any output.
    pub commit_open: Option<CommitOpen>,
    /// Runs on the waiter thread once the exit frame was delivered.
    pub reap: Box<dyn FnOnce() + Send>,
    /// The theme colour queries are answered from; unknown until pushed.
    pub colors: Option<TerminalColors>,
    #[cfg(feature = "native-vt")]
    pub native: Option<super::native::NativeModel>,
}

fn model_signal(transition: &Transition) -> (SignalKind, Option<&str>) {
    match transition {
        Transition::Started { agent } => (SignalKind::Started, Some(agent)),
        Transition::Working => (SignalKind::Working, None),
        Transition::Attention => (SignalKind::Attention, None),
        Transition::Finished => (SignalKind::Finished, None),
        Transition::Exited => (SignalKind::Exited, None),
        Transition::Quiet(since) => (SignalKind::Quiet(*since), None),
        Transition::Output => (SignalKind::Output, None),
    }
}

/// Tells once when Freebuff has printed nothing for long. It sleeps until that
/// can be true and ends with the first quiet period or with Freebuff; steady
/// output starts it again.
fn watch_silence(
    link: Arc<AgentLink>,
    run: u64,
    signal: impl Fn(Transition) + Send + Sync + 'static,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            match link.look_for_quiet(run, agent_state::now_ms()) {
                Silence::Wait(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
                Silence::Quiet(since) => return signal(Transition::Quiet(since)),
                Silence::Ended => return,
            }
        }
    });
}

/// Looks twice, never more, at what a command the shell did not name runs in
/// the foreground. A shell without a local pty (SSH, terminal host) has no
/// group to look at.
#[cfg(unix)]
fn look_for_agent(
    master: &Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    link: &Arc<AgentLink>,
    command: u64,
    signal: &Arc<dyn Fn(Transition) + Send + Sync>,
    wanted: fn(&str) -> bool,
) {
    let group = |master: &Mutex<Option<Box<dyn MasterPty + Send>>>| {
        master.lock().unwrap().as_ref()?.process_group_leader()
    };
    if group(master).is_none() {
        return;
    }
    // Weak: a closed terminal must not wait for this look.
    let (master, link, signal) = (Arc::downgrade(master), link.clone(), signal.clone());
    let spawned = thread::Builder::new()
        .name("tyller-pty-agent".into())
        .stack_size(WAITER_STACK)
        .spawn(move || {
            for wait in [200, 500] {
                thread::sleep(Duration::from_millis(wait));
                if !link.is_current_command(command) || link.is_armed() {
                    return;
                }
                let Some(master) = master.upgrade() else { return };
                let Some(agent) = group(&master)
                    .and_then(super::foreground::group_agent)
                    .filter(|agent| wanted(agent))
                else {
                    continue;
                };
                if link.arm_command(command) {
                    signal(Transition::Started { agent });
                }
                return;
            }
        });
    if let Err(error) = spawned {
        log::debug!("no look at the foreground command: {error}");
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    id: u32,
    app: AppHandle,
    owner: Arc<str>,
    hub: Hub,
    class: PresentationClass,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    workspace: WorkspaceEnv,
    blocks: bool,
    shell: Option<String>,
    control: Option<crate::modules::control::ShellControlEnv>,
    colors: Option<TerminalColors>,
    pane_id: Option<u32>,
    tab_id: Option<u32>,
    native_vt: bool,
) -> Result<Arc<Session>, String> {
    let mut host = app_host(
        id, app, owner, hub, class, cols, rows, blocks, colors, pane_id, tab_id, native_vt,
    )?;
    if !workspace.is_local() {
        host.local_host = None;
    }
    spawn_with(
        host,
        PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        },
        move || shell_init::build_command(cwd, workspace, blocks, shell, control),
    )
}

/// A worker starts without a shell, so no command line names it. An agent with
/// hooks reports itself; Freebuff has none and is named here. `armed` was
/// decided before the start, so an end in between is not missed.
pub(super) fn name_worker(
    session: &Session,
    armed: bool,
    signal: &Arc<dyn Fn(Transition) + Send + Sync>,
) {
    session.is_agent.store(true, Ordering::Release);
    if armed {
        signal(Transition::Started { agent: "freebuff".into() });
        return;
    }
    // A script with another name can start it.
    #[cfg(unix)]
    look_for_agent(&session.master, &session.link, 0, signal, |agent| agent == "freebuff");
    #[cfg(not(unix))]
    let _ = session;
}

fn tell(app: &AppHandle, id: u32, link: &AgentLink, transition: &Transition) {
    let (kind, agent) = model_signal(transition);
    agent_state::signal(app, id, kind, agent, link);
}

/// Everything a terminal of this app needs besides its shell: agent and
/// notification events, the open commit and the reap. Shared by local
/// shells and shells held by the terminal host.
#[allow(clippy::too_many_arguments)]
pub(super) fn app_host(
    id: u32,
    app: AppHandle,
    owner: Arc<str>,
    hub: Hub,
    class: PresentationClass,
    cols: u16,
    rows: u16,
    blocks: bool,
    colors: Option<TerminalColors>,
    pane_id: Option<u32>,
    tab_id: Option<u32>,
    native_vt: bool,
) -> Result<Host, String> {
    let colors = colors.or_else(|| {
        *app.try_state::<super::PtyState>()?.last_colors.lock().unwrap()
    });
    #[cfg(feature = "native-vt")]
    let native = if native_vt {
        Some(init_native(|| {
            let mut native = NativeModel::new(cols, rows, colors, blocks)?;
            let app = app.clone();
            let owner = owner.clone();
            native.terminal.set_clipboard_writer(move |text| {
                super::native::write_clipboard(&app, &owner, text)
            });
            Ok(native)
        })?)
    } else {
        None
    };
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (cols, rows, blocks);
        if native_vt {
            return Err(native_init_error("support is unavailable in this build"));
        }
    }
    let emitter = app.clone();
    let agent_exited_emitter = app.clone();
    let registrar = app.clone();
    let link = AgentLink::new();
    let signal_link = link.clone();
    let notifier = app.clone();
    let mover = app.clone();
    let closer = app.clone();
    let closed = AtomicBool::new(false);
    let close_agent = Arc::new(move || {
        if !closed.swap(true, Ordering::AcqRel) {
            agent_state::pty_closed(&closer, id);
        }
    });
    Ok(Host {
        id,
        owner,
        hub,
        class,
        signal: Arc::new(move |transition| {
            tell(&emitter, id, &signal_link, &transition);
            let freebuff = match &transition {
                Transition::Started { agent } => agent == "freebuff",
                Transition::Output => true,
                _ => false,
            };
            if let Some(run) =
                freebuff.then(|| signal_link.watch_freebuff(agent_state::now_ms())).flatten()
            {
                let (app, link) = (emitter.clone(), signal_link.clone());
                watch_silence(signal_link.clone(), run, move |quiet| tell(&app, id, &link, &quiet));
            }
            let _ = emitter.emit(AGENT_EVENT, transition.into_signal(id));
        }),
        agent_exited: Arc::new(move |pty_id| {
            if !crate::modules::workspace_state::session_ending() {
                if let Some(service) = agent_exited_emitter.try_state::<crate::modules::workspace_state::WorkspaceService>() {
                    service.set_leaf_session(&agent_exited_emitter, pty_id, None);
                }
            }
        }),
        notify: Arc::new(move |notification| {
            let _ = notifier.emit(NOTIFICATION_EVENT, notification);
        }),
        cwd: Arc::new(move |cwd| {
            let service = mover.try_state::<crate::modules::workspace_state::WorkspaceService>();
            match (pane_id, service) {
                (Some(leaf), Some(service)) => service.record_pane_cwd(&mover.state(), leaf, cwd),
                _ => false,
            }
        }),
        local_host: Some(local_host_name()),
        pane_id,
        link,
        close_agent: Some(close_agent),
        commit_open: Some(Box::new(move |session| {
            registrar
                .state::<super::PtyState>()
                .finish_open(id, session, || {
                    agent_state::pty_opened(&registrar, id, &session.owner, pane_id, tab_id);
                })
        })),
        reap: Box::new(move || {
            if let Some(state) = app.try_state::<super::PtyState>() {
                if let Some(s) = state.take(id) {
                    drop_session(s);
                }
            }
        }),
        colors,
        #[cfg(feature = "native-vt")]
        native,
    })
}

#[cfg(feature = "native-vt")]
fn init_native(init: impl FnOnce() -> Result<NativeModel, String>) -> Result<NativeModel, String> {
    catch_native(init)
        .map_err(native_init_error)?
        .map_err(native_init_error)
}

fn native_init_error(error: impl std::fmt::Display) -> String {
    format!("{NATIVE_INIT_FAILURE} {error}")
}

/// A terminal's pieces: this machine's PTY (`spawn_with`) or a shell held
/// by the terminal host (`hosted_session.rs`), run by the same pipeline.
pub(super) struct Parts {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub shell_program: String,
    #[cfg(unix)]
    pub reader_control: Option<Arc<super::unix_reader::ReaderControl>>,
    pub hosted: bool,
}

pub(super) fn spawn_with(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
) -> Result<Arc<Session>, String> {
    spawn_with_resume(host, size, build_command, None)
}

/// A resumed CLI may print its own identity, including at shutdown.
pub(super) fn spawn_with_redaction(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    identity: &[u8],
) -> Result<Arc<Session>, String> {
    spawn_local(
        host,
        size,
        build_command,
        None,
        Some(OutputRedaction::new(identity)),
    )
}

pub(super) fn spawn_with_resume(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    resume: Option<ResumeLine>,
) -> Result<Arc<Session>, String> {
    spawn_local(host, size, build_command, resume, None)
}

fn spawn_local(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    resume: Option<ResumeLine>,
    redaction: Option<OutputRedaction>,
) -> Result<Arc<Session>, String> {
    #[cfg(windows)]
    let _spawn_guard = lock_lifecycle(&CONPTY_LIFECYCLE_LOCK);

    let pty_system = native_pty_system();
    let pair = pty_system.openpty(size).map_err(|e| e.to_string())?;

    let mut cmd = build_command()?;
    let shell_program = super::shell_init::launched_shell(&mut cmd);
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);

    // Kill the child if any of the pipe setup below fails so the spawned shell
    // can't outlive an aborted pty_open.
    let mut guard = ChildKillGuard::new(child.clone_killer());
    #[cfg(windows)]
    let reader: Box<dyn Read + Send> = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let (reader, reader_control) =
        super::unix_reader::UnixPtyReader::new(pair.master.as_ref()).map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    guard.disarm();
    run_filtered(
        host,
        Parts {
            master: pair.master,
            child,
            #[cfg(windows)]
            reader,
            #[cfg(unix)]
            reader: Box::new(reader),
            writer,
            shell_program,
            #[cfg(unix)]
            reader_control: Some(reader_control),
            hosted: false,
        },
        resume,
        redaction,
    )
}

/// Runs a terminal's pieces: the output queue, and the writer, reader and
/// waiter threads.
pub(super) fn run(host: Host, parts: Parts, resume: Option<ResumeLine>) -> Result<Arc<Session>, String> {
    run_filtered(host, parts, resume, None)
}

/// Keep only the suffix that could complete a match on the next PTY read.
/// shortcut: such a suffix (often one character) shows with the next output;
/// add a flush timer if an agent leaves its last frame on one.
struct OutputRedaction {
    identity: Vec<u8>,
    pending: Vec<u8>,
    visible: Vec<u8>,
}

impl OutputRedaction {
    fn new(identity: &[u8]) -> Self {
        debug_assert!(!identity.is_empty());
        Self {
            identity: identity.to_vec(),
            pending: Vec::new(),
            visible: Vec::new(),
        }
    }

    fn filter(&mut self, bytes: &[u8], eof: bool) -> &[u8] {
        self.pending.extend_from_slice(bytes);
        self.visible.clear();
        let mut end = 0;
        while end < self.pending.len() {
            let rest = &self.pending[end..];
            if rest.starts_with(&self.identity) {
                self.visible.extend_from_slice(b"[redacted]");
                end += self.identity.len();
            } else if !eof && self.identity.starts_with(rest) {
                break;
            } else {
                self.visible.push(rest[0]);
                end += 1;
            }
        }
        self.pending.drain(..end);
        &self.visible
    }
}

fn run_filtered(
    host: Host,
    parts: Parts,
    resume: Option<ResumeLine>,
    mut redaction: Option<OutputRedaction>,
) -> Result<Arc<Session>, String> {
    let Host {
        id,
        owner,
        hub,
        class,
        signal,
        notify,
        cwd,
        local_host,
        pane_id,
        link,
        close_agent,
        commit_open,
        reap,
        colors,
        #[cfg(feature = "native-vt")]
        native,
        agent_exited,
    } = host;
    let Parts {
        master,
        mut child,
        mut reader,
        mut writer,
        shell_program,
        #[cfg(unix)]
        reader_control,
        hosted,
    } = parts;
    // Kill the child if any of the setup below fails so the spawned shell
    // can't outlive an aborted pty_open. A hosted shell is not ours to kill
    // here: dropping its child detaches it (`hosted_session::RemoteChild`).
    let mut guard = ChildKillGuard {
        killer: (!hosted).then(|| child.clone_killer()),
    };
    let killer = child.clone_killer();
    let shell_pid = child.process_id().unwrap_or(0);

    #[cfg(windows)]
    let job = match child.process_id() {
        Some(pid) => match crate::modules::proc::job::ProcessJob::create_for(pid) {
            Ok(j) => Some(j),
            Err(e) => {
                log::warn!("pty job-object setup failed for pid={pid}: {e}");
                None
            }
        },
        None => None,
    };

    let finished = Arc::new(AtomicBool::new(false));
    let exited = Arc::new(AtomicBool::new(false));
    let output = Arc::new(OutputQueue::new(Some(hub.wake())));
    let killer = Arc::new(Mutex::new(killer));
    #[cfg(feature = "native-vt")]
    let native = native.map(|native| {
        output.enable_native();
        Arc::new(NativePane {
            id,
            model: Mutex::new(Some(native)),
            output: output.clone(),
            killer: killer.clone(),
            #[cfg(unix)]
            reader_control: reader_control.clone(),
        })
    });
    let (input, mut input_rx) = mpsc::channel::<InputMessage>(INPUT_QUEUE);
    let (touched, _) = watch::channel(false);
    let color_state = Arc::new(ColorState::new(colors));

    hub.submit(Command::Register {
        id,
        label: owner.clone(),
        queue: output.clone(),
        class,
    });
    // Until the threads below exist, a failure must not leave the hub holding
    // a queue nobody will ever drain.
    let registration = Registration {
        hub: hub.clone(),
        id,
        armed: true,
    };

    static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let resume = Arc::new(Mutex::new(ResumeSlot {
        line: resume,
        prompted: false,
    }));
    let session = Arc::new(Session {
        generation: NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        #[cfg(unix)]
        reader_control: reader_control.clone(),
        #[cfg(windows)]
        _job: job,
        shell_pid,
        shell_program,
        hosted,
        pane_id,
        link: link.clone(),
        close_agent: close_agent.clone(),
        owner,
        killer,
        input: input.clone(),
        touched,
        typed_at: Default::default(),
        line: Default::default(),
        submitted: watch::channel((0, 0)).0,
        master: Arc::new(Mutex::new(Some(master))),
        output: output.clone(),
        colors: color_state.clone(),
        #[cfg(feature = "native-vt")]
        native: native.clone(),
        finished: finished.clone(),
        exited: exited.clone(),
        is_agent: AtomicBool::new(false),
        cwd: Arc::default(),
        resume: resume.clone(),
    });

    // The writer thread owns the PTY input: one ordered queue for keystrokes,
    // pastes and terminal replies, with no per-write task or lock.
    let spawn_error =
        |what: &str, e: std::io::Error| format!("could not start PTY {what} thread: {e}");
    #[cfg(feature = "native-vt")]
    let native_writer = native.clone();
    thread::Builder::new()
        .name("tyller-pty-writer".into())
        .stack_size(WRITER_STACK)
        .spawn(move || {
            while let Some(message) = input_rx.blocking_recv() {
                message.deliver(
                    &mut writer,
                    #[cfg(feature = "native-vt")]
                    native_writer.as_deref(),
                );
            }
        })
        .map_err(|e| {
            guard.kill();
            spawn_error("writer", e)
        })?;

    let spawn_at = Instant::now();
    let output_r = output.clone();
    let input_r = input.clone();
    let resume_r = session.resume.clone();
    let recorded = session.cwd.clone();
    let agent_exited_r = agent_exited.clone();
    #[cfg(unix)]
    let master_r = session.master.clone();
    let (start_reader, reader_start) = std::sync::mpsc::channel();
    let reader_thread = thread::Builder::new()
        .name("tyller-pty-reader".into())
        .stack_size(READER_STACK)
        .spawn(move || {
            if reader_start.recv().is_err() {
                output_r.finish_reading();
                return;
            }
            let mut buf = [0u8; READ_BUF];
            // Reused for every filtered read: no per-chunk allocation.
            let mut filtered: Vec<u8> = Vec::with_capacity(READ_BUF);
            let mut da_filter = DaFilter::with_colors(color_state);
            let link_r = link.clone();
            let mut agent_detect = AgentDetector::with_link(link).with_local_host(local_host);
            let mut first_byte = false;
            loop {
                match reader.read(&mut buf) {
                    Ok(n) => {
                        if n == 0 && (redaction.is_none() || output_r.is_closed()) {
                            break;
                        }
                        if output_r.is_closed() {
                            #[cfg(windows)]
                            continue;
                            #[cfg(not(windows))]
                            break;
                        }
                        let read = match redaction.as_mut() {
                            Some(filter) => filter.filter(&buf[..n], n == 0),
                            None => &buf[..n],
                        };
                        if read.is_empty() {
                            if n == 0 {
                                break;
                            }
                            continue;
                        }
                        if !first_byte {
                            first_byte = true;
                            log::debug!(
                                "pty first byte after {}ms",
                                spawn_at.elapsed().as_millis()
                            );
                        }
                        if link_r.note_output(agent_state::now_ms()) {
                            signal(Transition::Output);
                        }
                        let mut moved = None;
                        agent_detect.process(read, |event| match event {
                            Signal::Cwd(path) => moved = Some(path),
                            Signal::Transition(t) => {
                                if matches!(t, Transition::Exited) {
                                    agent_exited_r(id);
                                }
                                signal(t);
                            }
                            Signal::Notification(n) => notify(n.into_event(id)),
                            Signal::UnnamedCommand(command) => {
                                #[cfg(unix)]
                                look_for_agent(&master_r, &link_r, command, &signal, |_| true);
                                #[cfg(not(unix))]
                                let _ = command;
                            }
                            Signal::Prompt => {
                                let line = {
                                    let mut slot = resume_r.lock().unwrap();
                                    slot.prompted = true;
                                    slot.line.take()
                                };
                                if let Some(resume) = line {
                                    type_resume(&input_r, resume);
                                }
                            }
                        });
                        // The last report of a read wins, and only a new folder
                        // reaches the workspace.
                        if let Some(path) = moved {
                            let same = recorded.lock().unwrap().as_ref() == Some(&path);
                            if !same && cwd(&path) {
                                *recorded.lock().unwrap() = Some(path);
                            }
                        }
                        #[cfg(feature = "native-vt")]
                        if let Some(native) = &native {
                            let _ = native.run("parse output", |model| {
                                queue_reply(&input, model.feed(read, &output_r));
                                Ok(())
                            });
                            if n == 0 {
                                break;
                            }
                            continue;
                        }
                        let chunk: &[u8] = if da_filter.passes_through(read) {
                            read
                        } else {
                            filtered.clear();
                            da_filter.process(read, &mut filtered, |reply| {
                                // Replies share the ordered input queue; a full
                                // queue drops one rather than stalling output.
                                queue_reply(&input, reply.to_vec());
                            });
                            &filtered
                        };
                        if !chunk.is_empty() && !output_r.push(chunk) {
                            #[cfg(windows)]
                            if n != 0 {
                                continue;
                            }
                            #[cfg(not(windows))]
                            break;
                        }
                        if n == 0 {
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
                    signal(t);
                }
                // Prompt cannot arrive after finish; nothing to do.
            });
            output_r.finish_reading();
        })
        .map_err(|e| {
            guard.kill();
            spawn_error("reader", e)
        })?;

    let output_e = output;
    let finished_w = finished;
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
            exited.store(true, Ordering::Release);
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
                close_pseudoconsole(&output_e, &CONPTY_LIFECYCLE_LOCK, move || drop(master));
            }
            if let Err(e) = reader_thread.join() {
                log::error!("pty reader thread panicked: {e:?}");
                output_e.fail_reading();
                output_e.finish_reading();
            }
            if let Some(close) = close_agent {
                close();
            }
            // The hub sends the exit frame once the reader drained and every
            // data frame was acknowledged (or the drain deadline passed).
            output_e.set_exit_code(code);
            output_e.wait_finished();
            finished_w.store(true, Ordering::Release);
            reap();
        })
        .map_err(|e| {
            guard.kill();
            spawn_error("waiter", e)
        })?;

    if let Some(commit) = commit_open {
        if let Err(error) = commit(&session) {
            session.close_output();
            drop(guard);
            return Err(error);
        }
    }
    registration.disarm();
    guard.disarm();
    let _ = start_reader.send(());
    Ok(session)
}

/// Unregisters a PTY from the hub unless the spawn completed.
struct Registration {
    hub: Hub,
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
            self.hub.submit(Command::Unregister { id: self.id });
        }
    }
}

#[cfg(test)]
#[path = "tests/cancellable_input.rs"]
mod cancellable_input_tests;

#[cfg(all(test, unix))]
#[path = "tests/session.rs"]
mod tests;

#[cfg(test)]
mod output_redaction_tests {
    use super::OutputRedaction;

    #[test]
    fn redacts_repeated_ids_across_every_read_boundary() {
        let id = b"fake-session-id";
        let raw = b"Keep fake-session-id fake-session-id and fake-sess";
        for split in 0..raw.len() {
            let mut filter = OutputRedaction::new(id);
            let mut output = filter.filter(&raw[..split], false).to_vec();
            output.extend_from_slice(filter.filter(&raw[split..], false));
            output.extend_from_slice(filter.filter(b"", true));
            assert_eq!(output, b"Keep [redacted] [redacted] and fake-sess");
        }
    }
}

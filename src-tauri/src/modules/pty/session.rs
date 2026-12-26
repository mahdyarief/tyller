use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(feature = "native-vt")]
use std::time::Instant;

use portable_pty::{ChildKiller, MasterPty, PtySize};
use tokio::sync::{mpsc, watch};
use tyller_pty_core::terminal_colors::{self, ColorState};

use super::agent_detect::{AgentLink, TerminalNotificationEvent, Transition};
use super::hub::Hub;
#[cfg(feature = "native-vt")]
use super::native::{NativeFailure, NativeModel};
use super::presentation::PresentationClass;
use super::queue::{OutputQueue, QueueDiagnostics};
use super::terminal_colors::TerminalColors;

mod app_host;
mod input;
mod lifecycle;
mod pipeline;
mod spawn;

pub use app_host::spawn;
pub(super) use app_host::{app_host, name_worker};
use input::{queue_reply, type_resume, InputMessage, InputPayload};
pub(super) use lifecycle::drop_session;
#[cfg(windows)]
use lifecycle::CONPTY_LIFECYCLE_LOCK;
#[cfg(any(windows, all(test, unix)))]
use lifecycle::{close_pseudoconsole, lock_lifecycle};
pub(super) use pipeline::run;
pub(super) use spawn::{spawn_with, spawn_with_redaction, spawn_with_resume, Parts};

#[cfg(all(test, unix, feature = "native-vt"))]
use app_host::init_native;
#[cfg(all(test, unix))]
use app_host::model_signal;
#[cfg(all(test, unix))]
use input::{entered, only_reports, only_wheel_reports};

pub(super) const NATIVE_INIT_FAILURE: &str = "native terminal initialization failed:";

#[cfg(all(test, unix))]
#[path = "tests/agent_inputs.rs"]
mod agent_inputs_tests;

#[cfg(feature = "native-vt")]
pub(super) enum NativeWait {
    Written,
    Failed,
    Typed,
    Stopped,
    TimedOut,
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
    reader_control: Option<Arc<tyller_pty_core::unix_reader::ReaderControl>>,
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
    reader_control: Option<Arc<tyller_pty_core::unix_reader::ReaderControl>>,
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
    pub(crate) fn replay_snapshot(&self) -> (u64, u64, Vec<u8>) {
        self.output.replay_snapshot()
    }
    pub(crate) fn replay_since(&self, seq: u64) -> super::queue::ReplaySince {
        self.output.replay_since(seq)
    }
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
            Ok((
                model.terminal.freeze(),
                self.output.replay_seq(),
                model.grid(),
            ))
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
    pub(crate) fn replay_subscribe(&self) -> watch::Receiver<u64> {
        self.output.replay_subscribe()
    }
    pub(crate) fn colors_now(&self) -> Option<terminal_colors::TerminalColors> {
        self.colors.snapshot()
    }
    /// The shell's grid as the kernel has it, whoever resized it last.
    pub(crate) fn size_now(&self) -> Option<(u16, u16)> {
        let master = self.master.lock().unwrap();
        let size = master.as_ref()?.get_size().ok()?;
        Some((size.cols, size.rows))
    }
    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(crate) fn exit_code_now(&self) -> Option<i32> {
        self.output.summary().exit_code
    }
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
                if let Some(scheme) = self.colors.update(colors.into()) {
                    queue_reply(&self.input, scheme.report().to_vec());
                }
                queue_reply(&self.input, model.collect_effects(&self.output));
                Ok(())
            });
        }
        if let Some(scheme) = self.colors.update(colors.into()) {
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
        if let Some(old) = master
            .get_size()
            .ok()
            .filter(|old| (old.cols, old.rows) != (size.cols, size.rows))
        {
            self.output
                .record_size((old.cols, old.rows), (size.cols, size.rows));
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

#[cfg(test)]
#[path = "tests/cancellable_input.rs"]
mod cancellable_input_tests;

#[cfg(all(test, unix))]
#[path = "tests/session.rs"]
mod tests;

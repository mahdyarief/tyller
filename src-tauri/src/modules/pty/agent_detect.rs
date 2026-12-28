use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use memchr::memchr2;
use tyller_pty_core::agent_detect::{
    command_agent, is_conemu_command, notification, registered_agents, KittyPending,
    NotificationKind, NotificationLimiter,
};
pub use tyller_pty_core::agent_detect::{
    AgentSignal, HookIntent, TerminalNotification, TerminalNotificationEvent,
};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OSC_INTRO: u8 = b']';
const ST_FINAL: u8 = b'\\';

const OSC_MAX: usize = 2048;

/// Generic attention (OSC 9, or an OSC 777 that is not ours) repeats while an
/// agent waits: once the status is already `Waiting`, further requests inside
/// this window are the same moment of attention and are not re-emitted.
const ATTENTION_REPEAT: Duration = Duration::from_secs(3);

/// An agent without hooks says nothing about its work, so all that is known is
/// whether it prints. This long without output it is called quiet.
pub(super) const QUIET_AFTER_MS: u64 = 60_000;
/// Out of quiet only after output that keeps coming this long, with no gap
/// above `OUTPUT_GAP_MS`: a single redraw does not flip the state back.
const OUTPUT_STEADY_MS: u64 = 3_000;
const OUTPUT_GAP_MS: u64 = 2_000;

// OSC 777 marker older agent hooks emit. Legacy 3-field `notify;Terax;<event>`
// (Claude) or 4-field `notify;Terax;<agent>;<event>` (Codex/Gemini/Pi).
const TYLLER_MARKER: &[u8] = b"notify;Terax;";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Working,
    Waiting,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Transition {
    Started {
        agent: String,
    },
    Working,
    Attention,
    Finished,
    Exited,
    /// Freebuff printed nothing since this time.
    Quiet(u64),
    /// Freebuff prints steadily again.
    Output,
}

impl Transition {
    pub fn into_signal(self, id: u32) -> AgentSignal {
        match self {
            Transition::Started { agent } => AgentSignal {
                id,
                kind: "started",
                agent: Some(agent),
            },
            Transition::Working => AgentSignal {
                id,
                kind: "working",
                agent: None,
            },
            Transition::Attention => AgentSignal {
                id,
                kind: "attention",
                agent: None,
            },
            Transition::Finished => AgentSignal {
                id,
                kind: "finished",
                agent: None,
            },
            Transition::Exited => AgentSignal {
                id,
                kind: "exited",
                agent: None,
            },
            Transition::Quiet(_) => AgentSignal {
                id,
                kind: "quiet",
                agent: None,
            },
            Transition::Output => AgentSignal {
                id,
                kind: "output",
                agent: None,
            },
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Signal {
    Transition(Transition),
    Notification(TerminalNotification),
    Prompt,
    /// The shell reported its folder (OSC 7) between commands.
    Cwd(String),
    /// A command started and its line names no agent; the number is what
    /// [`AgentLink::arm_command`] takes.
    UnnamedCommand(u64),
}

/// State shared between a PTY's reader thread (OSC detection) and the control
/// server (structured hooks), so the two sources agree on one agent per PTY.
#[derive(Default)]
pub struct AgentLink {
    run: Mutex<u64>,
    /// Counts prompt marks, so a late look at a command knows it still runs.
    command: AtomicU64,
    armed: AtomicBool,
    hooked: AtomicBool,
    waiting: AtomicBool,
    output: OutputTimes,
}

/// Unix milliseconds, 0 when it did not happen.
#[derive(Default)]
struct OutputTimes {
    last: AtomicU64,
    wake_once: AtomicBool,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Start of the output that has had no long gap since.
    steady_from: AtomicU64,
    /// Freebuff runs since then. Only then is silence looked at.
    freebuff_from: AtomicU64,
    quiet_since: AtomicU64,
}

/// What [`AgentLink::look_for_quiet`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Silence {
    /// Look again after this many milliseconds.
    Wait(u64),
    Quiet(u64),
    Ended,
}

impl AgentLink {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_armed(&self) -> bool {
        self.armed.load(Ordering::Acquire)
    }

    /// True once a structured hook has reported for the running agent; OSC
    /// state hints are redundant from then on.
    pub fn is_hooked(&self) -> bool {
        self.hooked.load(Ordering::Acquire)
    }

    /// Arms for an agent Tyller itself started without a shell.
    pub(super) fn arm(&self) -> bool {
        self.arm_run(&mut self.run.lock().unwrap())
    }

    fn arm_run(&self, run: &mut u64) -> bool {
        if self.is_armed() {
            return false;
        }
        *run += 1;
        self.hooked.store(false, Ordering::Release);
        self.waiting.store(false, Ordering::Release);
        self.armed.store(true, Ordering::Release);
        true
    }

    /// Freebuff started in this terminal; the run is what its silence is
    /// looked at for.
    pub(super) fn watch_freebuff(&self, now: u64) -> Option<u64> {
        let run = self.run.lock().unwrap();
        self.is_armed().then(|| {
            self.output.freebuff_from.store(now, Ordering::Release);
            *run
        })
    }

    /// Freebuff was recognised here and still runs.
    pub(crate) fn is_freebuff(&self) -> bool {
        self.output.freebuff_from.load(Ordering::Acquire) != 0
    }

    /// When the terminal last printed anything.
    pub(crate) fn last_output(&self) -> Option<u64> {
        Some(self.output.last.load(Ordering::Acquire)).filter(|at| *at != 0)
    }

    /// Since when Freebuff prints nothing, once that is long.
    pub(crate) fn quiet_since(&self) -> Option<u64> {
        Some(self.output.quiet_since.load(Ordering::Acquire)).filter(|at| *at != 0)
    }

    /// Wake the PTY watcher on the first byte or after a long silence.
    /// Pair the recheck with note_output so a racing write cannot be lost.
    pub(crate) fn wake_on_output(&self, state: &super::PtyState, observed: Option<u64>) {
        self.output
            .wake
            .get_or_init(|| Box::new(state.wake_handle()));
        self.output.wake_once.store(true, Ordering::SeqCst);
        if self.output.last.load(Ordering::SeqCst) != observed.unwrap_or_default() {
            self.wake_output_watcher();
        }
    }

    fn wake_output_watcher(&self) {
        if self.output.wake_once.load(Ordering::SeqCst)
            && self.output.wake_once.swap(false, Ordering::SeqCst)
        {
            if let Some(wake) = self.output.wake.get() {
                wake();
            }
        }
    }

    /// Records output; true when it ends a quiet period.
    pub(super) fn note_output(&self, now: u64) -> bool {
        let previous = self.output.last.swap(now, Ordering::SeqCst);
        self.wake_output_watcher();
        if now.saturating_sub(previous) > OUTPUT_GAP_MS {
            self.output.steady_from.store(now, Ordering::Release);
        }
        self.quiet_since().is_some()
            && now.saturating_sub(self.output.steady_from.load(Ordering::Acquire))
                >= OUTPUT_STEADY_MS
            && self.output.quiet_since.swap(0, Ordering::AcqRel) != 0
    }

    pub(super) fn look_for_quiet(&self, run: u64, now: u64) -> Silence {
        let current = self.run.lock().unwrap();
        if *current != run || !self.is_armed() {
            return Silence::Ended;
        }
        let last = self.output.last.load(Ordering::Acquire);
        let since = last.max(self.output.freebuff_from.load(Ordering::Acquire));
        let silent = now.saturating_sub(since);
        if silent < QUIET_AFTER_MS {
            return Silence::Wait(QUIET_AFTER_MS - silent);
        }
        self.output.quiet_since.store(since, Ordering::Release);
        Silence::Quiet(since)
    }

    fn disarm(&self) -> bool {
        let _run = self.run.lock().unwrap();
        self.output.freebuff_from.store(0, Ordering::Release);
        self.output.quiet_since.store(0, Ordering::Release);
        let was_armed = self.armed.swap(false, Ordering::AcqRel);
        self.hooked.store(false, Ordering::Release);
        self.waiting.store(false, Ordering::Release);
        was_armed
    }

    fn next_command(&self) -> u64 {
        let _run = self.run.lock().unwrap();
        self.command.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn is_current_command(&self, command: u64) -> bool {
        self.command.load(Ordering::Acquire) == command
    }

    /// Arms for an agent found in the terminal's foreground, unless `command`
    /// ended meanwhile or a hook was faster.
    pub fn arm_command(&self, command: u64) -> bool {
        let mut run = self.run.lock().unwrap();
        self.is_current_command(command) && self.arm_run(&mut run)
    }

    pub fn is_current_run(&self, run: u64) -> bool {
        let current = self.run.lock().unwrap();
        *current == run && self.is_armed()
    }

    /// Records a structured hook and returns the legacy transitions it implies.
    pub fn apply_hook(&self, agent: &str, intent: HookIntent) -> (Vec<Transition>, Option<u64>) {
        let mut run = self.run.lock().unwrap();
        let mut out = Vec::new();
        // Tool and notification hooks can trail the process exit; only hooks
        // that mark real agent state may start an agent.
        let starts = matches!(
            intent,
            HookIntent::Start | HookIntent::Working | HookIntent::Attention | HookIntent::Finished
        );
        if !starts && !self.is_armed() {
            return (out, None);
        }
        if self.arm_run(&mut run) {
            out.push(Transition::Started {
                agent: agent.to_string(),
            });
        }
        self.hooked.store(true, Ordering::Release);
        match intent {
            HookIntent::Quiet | HookIntent::Start | HookIntent::Activity => {}
            HookIntent::Working => {
                if self.waiting.swap(false, Ordering::AcqRel) {
                    out.push(Transition::Working);
                }
            }
            HookIntent::Attention => {
                if !self.waiting.swap(true, Ordering::AcqRel) {
                    out.push(Transition::Attention);
                }
            }
            HookIntent::Finished => {
                self.waiting.store(true, Ordering::Release);
                out.push(Transition::Finished);
            }
        }
        (out, Some(*run))
    }
}

mod detector;
#[cfg(test)]
use detector::osc7_cwd;
pub use detector::{local_host_name, AgentDetector};

#[cfg(test)]
#[path = "tests/agent_detect.rs"]
mod tests;

#[cfg(test)]
#[test]
fn delayed_hook_is_invalidated_by_exit_and_stays_invalid_after_restart() {
    let link = AgentLink::new();
    let (_, old) = link.apply_hook("claude", HookIntent::Finished);
    let old = old.unwrap();
    assert!(link.is_current_run(old));
    assert!(link.disarm());
    assert!(!link.is_current_run(old));
    let (_, new) = link.apply_hook("claude", HookIntent::Finished);
    assert!(link.is_current_run(new.unwrap()));
    assert!(!link.is_current_run(old));
}

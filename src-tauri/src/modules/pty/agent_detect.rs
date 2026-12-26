use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use memchr::memchr2;
use tyller_control_protocol::hook::clean_text;
use tyller_pty_core::agent_detect::{command_agent, registered_agents};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OSC_INTRO: u8 = b']';
const ST_FINAL: u8 = b'\\';

const OSC_MAX: usize = 2048;

/// Generic attention (OSC 9, or an OSC 777 that is not ours) repeats while an
/// agent waits: once the status is already `Waiting`, further requests inside
/// this window are the same moment of attention and are not re-emitted.
const ATTENTION_REPEAT: Duration = Duration::from_secs(3);

/// Terminal notifications from any program are limited to a burst per window,
/// and an identical one right after another is the same notification.
const NOTIFY_WINDOW: Duration = Duration::from_secs(10);
const NOTIFY_BURST: u8 = 5;
const NOTIFY_DUPLICATE: Duration = Duration::from_secs(1);
const MAX_NOTIFY_TITLE: usize = 256;
const MAX_NOTIFY_BODY: usize = 1024;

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

#[derive(Clone, serde::Serialize)]
pub struct AgentSignal {
    pub id: u32,
    pub kind: &'static str,
    pub agent: Option<String>,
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    Bell,
    Osc9,
    Osc99,
    Osc777,
}

/// A notification a program asked the terminal to show (bell, OSC 9, OSC 99 or
/// OSC 777), from any program rather than a known agent.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TerminalNotification {
    pub kind: NotificationKind,
    pub title: Option<String>,
    pub body: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalNotificationEvent {
    pub pty_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub body: String,
    pub kind: NotificationKind,
}

impl TerminalNotification {
    pub fn into_event(self, pty_id: u32) -> TerminalNotificationEvent {
        TerminalNotificationEvent {
            pty_id,
            title: self.title,
            body: self.body,
            kind: self.kind,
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

/// What a structured agent hook means for the legacy state machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HookIntent {
    Start,
    Working,
    /// Tool and subagent traffic. Background hooks race the synchronous ones, so
    /// it can trail the request it belongs to and never changes the status.
    Activity,
    Attention,
    Finished,
    Quiet,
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

    /// Records output; true when it ends a quiet period.
    pub(super) fn note_output(&self, now: u64) -> bool {
        let previous = self.output.last.swap(now, Ordering::AcqRel);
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

fn is_conemu_command(pt: &[u8]) -> bool {
    let digits = pt.iter().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && (digits == pt.len() || pt[digits] == b';')
}

fn notification(
    kind: NotificationKind,
    title: Option<&[u8]>,
    body: &[u8],
) -> Option<TerminalNotification> {
    let text = |bytes: &[u8], max: usize| clean_text(&String::from_utf8_lossy(bytes), max);
    let title = title.and_then(|title| text(title, MAX_NOTIFY_TITLE));
    let body = text(body, MAX_NOTIFY_BODY);
    match (title, body) {
        (None, None) => None,
        (Some(only), None) => Some(TerminalNotification {
            kind,
            title: None,
            body: only,
        }),
        (title, Some(body)) => Some(TerminalNotification { kind, title, body }),
    }
}

fn kitty_field<'a>(meta: &'a str, key: &str) -> Option<&'a str> {
    meta.split(':')
        .filter_map(|field| field.split_once('='))
        .find_map(|(name, value)| (name == key).then_some(value))
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut bits = 0u32;
    let mut count = 0u8;
    for &byte in input {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 1;
        if count == 4 {
            out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
            bits = 0;
            count = 0;
        }
    }
    match count {
        0 => {}
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => return None,
    }
    Some(out)
}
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

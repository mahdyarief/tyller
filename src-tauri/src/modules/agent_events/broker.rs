use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tyller_control_protocol::hook::HookDecision;

use super::{
    BUCKET_CAPACITY, BUCKET_IDLE, BUCKET_REFILL_PER_SEC, MAX_PENDING_DECISIONS,
    MAX_PENDING_PER_PANE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancel {
    UiGone,
    PaneClosed,
    AgentGone,
    Timeout,
}

impl Cancel {
    pub(super) fn outcome(self) -> &'static str {
        match self {
            Cancel::UiGone => "ui-gone",
            Cancel::PaneClosed => "pane-closed",
            Cancel::AgentGone => "agent-gone",
            Cancel::Timeout => "timeout",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Decided(HookDecision),
    Cancelled(Cancel),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Busy {
    UiUnavailable,
    Global,
    Pane,
}

struct Pending {
    pty_id: u32,
    window: String,
    sender: SyncSender<HookDecision>,
}

/// Pending permission requests awaiting an answer from the Tyller UI.
#[derive(Default)]
pub struct DecisionBroker {
    ready_windows: Mutex<HashSet<String>>,
    pending: Mutex<HashMap<String, Pending>>,
}

impl DecisionBroker {
    #[cfg(test)]
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    /// Whether `window` shows decisions; only that window receives the events.
    pub fn ui_ready(&self, window: &str) -> bool {
        self.ready_windows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .contains(window)
    }

    /// A window announces (or withdraws) that it shows decisions. Withdrawing,
    /// or the window's page reloading, releases the agents waiting on it to
    /// their own prompt.
    pub fn set_window_ready(&self, window: &str, ready: bool) {
        let mut windows = self
            .ready_windows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if ready {
            windows.insert(window.to_string());
            return;
        }
        windows.remove(window);
        self.pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .retain(|_, entry| entry.window != window);
    }

    pub fn reset_all(&self) {
        let mut windows = self
            .ready_windows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        windows.clear();
        self.pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
    }

    pub fn register(
        &self,
        pty_id: u32,
        window: &str,
    ) -> Result<(String, Receiver<HookDecision>), Busy> {
        let windows = self
            .ready_windows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !windows.contains(window) {
            return Err(Busy::UiUnavailable);
        }
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if pending.len() >= MAX_PENDING_DECISIONS {
            return Err(Busy::Global);
        }
        if pending
            .values()
            .filter(|entry| entry.pty_id == pty_id)
            .count()
            >= MAX_PENDING_PER_PANE
        {
            return Err(Busy::Pane);
        }
        let id = random_id();
        let (sender, receiver) = mpsc::sync_channel(1);
        pending.insert(
            id.clone(),
            Pending {
                pty_id,
                window: window.to_string(),
                sender,
            },
        );
        Ok((id, receiver))
    }

    /// Delivers the owning window's answer while the request is pending.
    pub fn resolve(&self, window: &str, id: &str, decision: HookDecision) -> bool {
        self.resolve_if(id, decision, |entry| entry.window == window)
    }

    /// Pane of a pending decision owned by the main window.
    pub(crate) fn pending_pty(&self, id: &str) -> Option<u32> {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        pending
            .get(id)
            .filter(|entry| entry.window == "main")
            .map(|entry| entry.pty_id)
    }

    /// Delivers the main window's answer only for the exact pending pane.
    pub(crate) fn respond_for_pty(&self, id: &str, pty_id: u32, decision: HookDecision) -> bool {
        self.resolve_if(id, decision, |entry| {
            entry.window == "main" && entry.pty_id == pty_id
        })
    }

    fn resolve_if(
        &self,
        id: &str,
        decision: HookDecision,
        owns: impl Fn(&Pending) -> bool,
    ) -> bool {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if pending.get(id).is_none_or(|entry| !owns(entry)) {
            return false;
        }
        let entry = pending.remove(id);
        drop(pending);
        entry.is_some_and(|entry| entry.sender.send(decision).is_ok())
    }

    pub fn discard(&self, id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(id);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.pending.lock().unwrap().len()
    }
}

fn random_id() -> String {
    let mut bytes = [0_u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        bytes = nanos.to_le_bytes();
    }
    let mut id = String::with_capacity(34);
    id.push_str("d-");
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Waits for the UI's answer, checking for cancellation every `tick`.
pub fn await_decision(
    receiver: &Receiver<HookDecision>,
    timeout: Duration,
    tick: Duration,
    mut check: impl FnMut() -> Option<Cancel>,
) -> Verdict {
    let deadline = Instant::now() + timeout;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Verdict::Cancelled(Cancel::Timeout);
        }
        match receiver.recv_timeout(tick.min(deadline - now)) {
            Ok(decision) => return Verdict::Decided(decision),
            Err(RecvTimeoutError::Disconnected) => return Verdict::Cancelled(Cancel::UiGone),
            Err(RecvTimeoutError::Timeout) => {
                if let Some(cancel) = check() {
                    return Verdict::Cancelled(cancel);
                }
            }
        }
    }
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Per-pane token bucket for high-frequency hook kinds.
#[derive(Default)]
pub struct HookLimiter {
    buckets: HashMap<u32, Bucket>,
}

impl HookLimiter {
    pub fn allow(&mut self, pane_id: u32, now: Instant) -> bool {
        if self.buckets.len() > 64 {
            self.buckets
                .retain(|_, bucket| now.saturating_duration_since(bucket.at) < BUCKET_IDLE);
        }
        let bucket = self.buckets.entry(pane_id).or_insert(Bucket {
            tokens: BUCKET_CAPACITY,
            at: now,
        });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * BUCKET_REFILL_PER_SEC).min(BUCKET_CAPACITY);
        bucket.at = now;
        if bucket.tokens < 1.0 {
            return false;
        }
        bucket.tokens -= 1.0;
        true
    }
}

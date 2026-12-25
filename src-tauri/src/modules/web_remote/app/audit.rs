//! Per-device invoke rate limiting and `Control` command audit log.
//!
//! The audit log records command name, class, device, and timestamp, never
//! command arguments.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::policy::CommandClass;

pub const RATE_WINDOW: Duration = Duration::from_secs(10);
/// A runaway-loop guard, not an access control: the device already holds the
/// app grant. It must sit well above normal use, because a refused call is
/// retried for about 11 s while a handoff's ack is awaited for only 10 s. A
/// booting page sends about 110 invokes, several spaces can move at once, and
/// every keystroke is one invoke (a held key repeats about 30 times a second).
pub const RATE_MAX_CALLS: usize = 600;

/// Viewing a terminal never waits behind the per-device budget. A booting
/// `/app` sends about 110 invokes and then one `pty_view` per pane, so the
/// views would otherwise draw 429s and sit through seconds of backoff. A view
/// is authorized per label and spawns nothing.
pub fn handoff_exempt(cmd: &str) -> bool {
    cmd == "pty_view"
}

/// Typing and resizing a terminal draw on their own budget, so a burst of
/// other commands (a boot, a runaway loop) can never starve the keyboard. Still
/// a runaway guard: a held key sends about 300 writes per window.
pub const TERMINAL_RATE_MAX_CALLS: usize = 2400;

fn terminal_input(cmd: &str) -> bool {
    matches!(cmd, "pty_write" | "pty_resize")
}

/// Whether a command may run now. Views never touch the budget, so a reloaded
/// page's terminals cannot be starved by the boot's own invokes. The first
/// refusal in a window logs which commands filled the budget.
pub fn admits(limiter: Option<&RateLimiter>, device_id: &str, cmd: &str) -> bool {
    if handoff_exempt(cmd) {
        return true;
    }
    let Some(limiter) = limiter else {
        return true;
    };
    let verdict = if terminal_input(cmd) {
        let key = format!("{device_id}#terminal");
        limiter.check_cmd_at(&key, cmd, TERMINAL_RATE_MAX_CALLS, Instant::now())
    } else {
        limiter.check_cmd_at(device_id, cmd, limiter.max, Instant::now())
    };
    match verdict {
        Ok(()) => true,
        Err(report) => {
            if let Some(report) = report {
                log::warn!("{report}");
            }
            false
        }
    }
}
pub const MAX_AUDIT_ENTRIES: usize = 500;

pub struct RateLimiter {
    max: usize,
    buckets: Mutex<HashMap<String, Bucket>>,
}

#[derive(Default)]
struct Bucket {
    calls: VecDeque<(Instant, Box<str>)>,
    /// When a refusal was last logged, so a window logs it once.
    reported: Option<Instant>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::with_limit(RATE_MAX_CALLS)
    }
}

impl RateLimiter {
    /// A limiter with its own budget, for requests that must not count
    /// against the command limit (upload chunks, downloads).
    pub fn with_limit(max: usize) -> Self {
        Self {
            max,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn check(&self, device_id: &str) -> bool {
        self.check_at(device_id, Instant::now())
    }

    pub fn check_at(&self, device_id: &str, now: Instant) -> bool {
        self.check_cmd_at(device_id, "", self.max, now).is_ok()
    }

    /// Like `check`, but a refusal says how long until the window has room.
    pub fn admit_at(&self, key: &str, now: Instant) -> Result<(), Duration> {
        if self.check_at(key, now) {
            return Ok(());
        }
        let guard = self.buckets.lock().unwrap();
        let oldest = guard
            .get(key)
            .and_then(|bucket| bucket.calls.front())
            .map(|(at, _)| *at);
        Err(oldest.map_or(Duration::ZERO, |at| {
            RATE_WINDOW.saturating_sub(now.saturating_duration_since(at))
        }))
    }

    /// Records `cmd` against `key` if fewer than `max` calls fall in the last
    /// window. A refusal carries a report of what filled the window, the first
    /// time in that window only.
    pub fn check_cmd_at(
        &self,
        key: &str,
        cmd: &str,
        max: usize,
        now: Instant,
    ) -> Result<(), Option<String>> {
        let mut guard = self.buckets.lock().unwrap();
        let bucket = guard.entry(key.to_string()).or_default();
        while let Some((front, _)) = bucket.calls.front() {
            if now.saturating_duration_since(*front) >= RATE_WINDOW {
                bucket.calls.pop_front();
            } else {
                break;
            }
        }
        if bucket.calls.len() < max {
            bucket.calls.push_back((now, cmd.into()));
            return Ok(());
        }
        if bucket
            .reported
            .is_some_and(|at| now.saturating_duration_since(at) < RATE_WINDOW)
        {
            return Err(None);
        }
        bucket.reported = Some(now);
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for (_, called) in &bucket.calls {
            *counts.entry(called).or_default() += 1;
        }
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let filled: Vec<String> = counts.iter().map(|(c, n)| format!("{c}={n}")).collect();
        Err(Some(format!(
            "rate limit: refused {cmd} for {key}; the last {}s held {}",
            RATE_WINDOW.as_secs(),
            filled.join(", ")
        )))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub timestamp_ms: u64,
    pub device_id: String,
    pub device_name: String,
    pub cmd: String,
    pub class: String,
}

#[derive(Default)]
pub struct AuditLog {
    entries: Mutex<VecDeque<AuditEntry>>,
}

impl AuditLog {
    pub fn record(&self, device_id: &str, device_name: &str, cmd: &str, class: CommandClass) {
        let class_name = match class {
            CommandClass::Control => "control",
            _ => return,
        };
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let entry = AuditEntry {
            timestamp_ms,
            device_id: device_id.to_string(),
            device_name: device_name.to_string(),
            cmd: cmd.to_string(),
            class: class_name.to_string(),
        };
        let mut guard = self.entries.lock().unwrap();
        guard.push_front(entry);
        while guard.len() > MAX_AUDIT_ENTRIES {
            guard.pop_back();
        }
    }

    pub fn list(&self) -> Vec<AuditEntry> {
        self.entries.lock().unwrap().iter().cloned().collect()
    }
}

#[tauri::command]
pub fn remote_audit_log(state: tauri::State<'_, super::super::WebRemoteState>) -> Vec<AuditEntry> {
    state.audit.list()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_budget_never_refuses_a_view() {
        let limiter = RateLimiter::default();
        for _ in 0..RATE_MAX_CALLS {
            assert!(limiter.check("dev-1"));
        }
        assert!(!admits(Some(&limiter), "dev-1", "pty_open"));
        assert!(admits(Some(&limiter), "dev-1", "pty_view"));
        // No limiter configured: everything is admitted.
        assert!(admits(None, "dev-1", "pty_open"));
    }

    #[test]
    fn typing_is_never_starved_by_other_commands() {
        let limiter = RateLimiter::default();
        for _ in 0..RATE_MAX_CALLS {
            assert!(admits(Some(&limiter), "dev-1", "spaces_apply"));
        }
        assert!(!admits(Some(&limiter), "dev-1", "spaces_apply"));
        assert!(admits(Some(&limiter), "dev-1", "pty_write"));
        assert!(admits(Some(&limiter), "dev-1", "pty_resize"));
        // Its own budget is still a runaway guard.
        for _ in 2..TERMINAL_RATE_MAX_CALLS {
            assert!(admits(Some(&limiter), "dev-1", "pty_resize"));
        }
        assert!(!admits(Some(&limiter), "dev-1", "pty_write"));
    }

    #[test]
    fn a_refusal_names_what_filled_the_budget_once_per_window() {
        let limiter = RateLimiter::with_limit(3);
        let t0 = Instant::now();
        for cmd in ["pty_resize", "spaces_apply", "pty_resize"] {
            assert_eq!(limiter.check_cmd_at("dev-1", cmd, 3, t0), Ok(()));
        }
        let later = t0 + Duration::from_secs(1);
        assert_eq!(
            limiter.check_cmd_at("dev-1", "pty_open", 3, later),
            Err(Some(
                "rate limit: refused pty_open for dev-1; the last 10s held pty_resize=2, spaces_apply=1"
                    .to_string()
            ))
        );
        assert_eq!(
            limiter.check_cmd_at("dev-1", "pty_open", 3, later),
            Err(None)
        );
    }

    #[test]
    fn rate_limiter_caps_within_window_and_recovers_after_window() {
        let limiter = RateLimiter::default();
        let t0 = Instant::now();
        for _ in 0..RATE_MAX_CALLS {
            assert!(limiter.check_at("dev-1", t0));
        }
        assert!(!limiter.check_at("dev-1", t0 + Duration::from_secs(1)));
        // Different device has its own bucket.
        assert!(limiter.check_at("dev-2", t0 + Duration::from_secs(1)));
        // After RATE_WINDOW elapses, dev-1 can invoke again.
        assert!(limiter.check_at("dev-1", t0 + RATE_WINDOW));
    }

    #[test]
    fn a_refusal_says_when_the_oldest_call_leaves_the_window() {
        let limiter = RateLimiter::with_limit(2);
        let t0 = Instant::now();
        assert_eq!(limiter.admit_at("d", t0), Ok(()));
        assert_eq!(limiter.admit_at("d", t0 + Duration::from_secs(3)), Ok(()));
        assert_eq!(
            limiter.admit_at("d", t0 + Duration::from_secs(4)),
            Err(RATE_WINDOW - Duration::from_secs(4))
        );
        assert_eq!(limiter.admit_at("d", t0 + RATE_WINDOW), Ok(()));
    }

    #[test]
    fn audit_log_records_only_control_and_caps_size() {
        let log = AuditLog::default();
        log.record("d1", "phone", "pty_list_shells", CommandClass::Read);
        log.record("d1", "phone", "plugin:store|set", CommandClass::Write);
        assert!(log.list().is_empty());

        log.record("d1", "phone", "git_commit", CommandClass::Control);
        log.record("d1", "phone", "git_push", CommandClass::Control);
        let items = log.list();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].cmd, "git_push");
        assert_eq!(items[0].class, "control");
        assert_eq!(items[1].cmd, "git_commit");
        assert_eq!(items[1].class, "control");
    }
}

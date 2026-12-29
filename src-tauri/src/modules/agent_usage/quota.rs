//! Live account quota readings for Claude, Codex, agy and CommandCode.
//!
//! Every provider is read on its own thread so a slow one never holds up
//! another, and no lock of a workspace or usage ledger is held while waiting.
//! Only the numbers are cached; a token stays in memory for its own requests
//! and is never logged, stored or returned.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde_json::Value;

use super::inventory;

mod agy;
mod claude;
mod codex;
mod commandcode;

use agy::*;
use claude::*;
use codex::*;
use commandcode::fetch_commandcode;

const CLAUDE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";
const COMMANDCODE_ENDPOINT: &str = "https://api.commandcode.ai";
const CLAUDE_TIMEOUT: Duration = Duration::from_secs(10);
const CODEX_TIMEOUT: Duration = Duration::from_secs(10);
const AGY_VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const AGY_USAGE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HTTP_BYTES: usize = 512 * 1024;
const MAX_AGY_OUTPUT: usize = 512 * 1024;
const MAX_CODEX_BYTES: usize = 1024 * 1024;
const MAX_WINDOWS: usize = 8;
const REUSE_MS: u64 = 5 * 60 * 1000;
const REFRESH_GAP_MS: u64 = 60 * 1000;
const RATE_HOLD_MS: u64 = 15 * 60 * 1000;
const MIN_RETRY_HOLD_MS: u64 = 5 * 60 * 1000;
const MAX_RETRY_HOLD_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_RESET_MS: f64 = 8_640_000_000_000_000.0;
const MAX_LABEL_CHARS: usize = 40;

pub(super) const CLAUDE_EXPIRED: &str = "Claude's login has expired. Open Claude once to renew it.";
pub(super) const CLAUDE_FORBIDDEN: &str = "Claude's login is not allowed to read its quota.";
pub(super) const CLAUDE_SIGNED_OUT: &str =
    "Claude is not signed in with a Claude account, so there is no quota to show.";
pub(super) const CLAUDE_RATE_LIMITED: &str =
    "Claude's quota is rate limited right now. Try again later.";
pub(super) const CLAUDE_TIMEOUT_NOTE: &str = "Claude did not answer in time.";
pub(super) const CLAUDE_GARBAGE: &str = "Claude's quota reply could not be read.";
pub(super) const CLAUDE_NETWORK: &str = "Claude's quota could not be reached.";
pub(super) const CODEX_SIGNED_OUT: &str = "Codex is not signed in. Run codex login once.";
pub(super) const CODEX_TIMEOUT_NOTE: &str = "Codex did not answer in time.";
pub(super) const CODEX_FAILED: &str = "Codex did not report its quota.";
pub(super) const AGY_UPDATE: &str = "Update agy to see its quota.";
pub(super) const AGY_CANNOT_START: &str = "agy could not start.";
pub(super) const AGY_TIMEOUT_NOTE: &str = "agy did not answer in time.";
pub(super) const AGY_FAILED: &str = "agy did not report its quota.";
pub(super) const COMMANDCODE_SIGNED_OUT: &str =
    "CommandCode is not signed in. Run commandcode login once.";
pub(super) const COMMANDCODE_REFUSED: &str =
    "CommandCode's login was refused. Run commandcode login once.";
pub(super) const COMMANDCODE_RATE_LIMITED: &str =
    "CommandCode's usage is rate limited right now. Try again later.";
pub(super) const COMMANDCODE_TIMEOUT_NOTE: &str = "CommandCode did not answer in time.";
pub(super) const COMMANDCODE_NETWORK: &str = "CommandCode's usage could not be reached.";
pub(super) const COMMANDCODE_UNAVAILABLE: &str = "CommandCode's usage is unavailable.";

const AGY_MIN_SUBCOMMAND_VERSION: &str = "1.5.22";
const KEYCHAIN_TIMEOUT: Duration = Duration::from_secs(5);
const PROXY_ENV_KEYS: [&str; 8] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
    "no_proxy",
];

#[derive(Clone)]
pub(super) struct Deps {
    pub home: Option<PathBuf>,
    pub path_env: Option<OsString>,
    pub config_dir: Option<PathBuf>,
    pub claude_endpoint: String,
    pub commandcode_endpoint: String,
    pub commandcode_key: Option<String>,
    pub claude_timeout: Duration,
    pub codex_timeout: Duration,
    pub agy_version_timeout: Duration,
    pub agy_timeout: Duration,
    pub keychain_program: Option<PathBuf>,
    pub keychain_timeout: Duration,
    pub proxy_env: Vec<(String, String)>,
}

impl Deps {
    pub(super) fn for_home(home: Option<&Path>) -> Self {
        let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let proxy_env = PROXY_ENV_KEYS
            .iter()
            .filter_map(|key| {
                let value = std::env::var_os(key)?;
                if value.is_empty() {
                    return None;
                }
                Some((key.to_string(), value.to_string_lossy().into_owned()))
            })
            .collect();
        Self {
            home: home.map(Path::to_path_buf),
            path_env: std::env::var_os("PATH"),
            config_dir,
            claude_endpoint: CLAUDE_ENDPOINT.to_string(),
            commandcode_endpoint: COMMANDCODE_ENDPOINT.to_string(),
            commandcode_key: std::env::var("COMMAND_CODE_API_KEY").ok(),
            claude_timeout: CLAUDE_TIMEOUT,
            codex_timeout: CODEX_TIMEOUT,
            agy_version_timeout: AGY_VERSION_TIMEOUT,
            agy_timeout: AGY_USAGE_TIMEOUT,
            keychain_program: if cfg!(target_os = "macos") {
                Some(PathBuf::from("/usr/bin/security"))
            } else {
                None
            },
            keychain_timeout: KEYCHAIN_TIMEOUT,
            proxy_env,
        }
    }

    fn dirs(&self) -> Vec<PathBuf> {
        inventory::trusted_paths(self.path_env.clone(), self.home.as_deref())
    }

    fn key(&self, provider: &str) -> String {
        format!(
            "{provider}\0{}\0{}\0{}",
            self.home
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            self.config_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            self.claude_endpoint
        )
    }
}

#[derive(Clone, Debug)]
pub(super) struct Reading {
    pub quotas: Vec<Value>,
    pub note: Option<String>,
    pub pending: bool,
}

#[derive(Clone)]
struct Stored {
    quotas: Vec<Value>,
    note: Option<String>,
    at: u64,
}

#[derive(Clone)]
enum Hold {
    Until(u64),
    Cred(String),
}

#[derive(Default)]
struct Slot {
    reading: Option<Stored>,
    last_attempt: Option<u64>,
    hold: Option<Hold>,
    in_flight: bool,
}

static STATE: OnceLock<Mutex<HashMap<String, Slot>>> = OnceLock::new();

fn state() -> &'static Mutex<HashMap<String, Slot>> {
    STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
static TEST_DEPS: Mutex<Option<Deps>> = Mutex::new(None);

#[cfg(test)]
pub(super) fn set_test_deps(deps: Deps) {
    *TEST_DEPS.lock().unwrap() = Some(deps);
}

#[cfg(test)]
pub(super) fn clear_test_deps() {
    *TEST_DEPS.lock().unwrap() = None;
}

#[cfg(test)]
static PANIC_FETCH: Mutex<Option<String>> = Mutex::new(None);
#[cfg(test)]
static PANIC_CODEX: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static FAIL_SPAWN: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(super) fn panic_fetch_once(provider: &str) {
    *PANIC_FETCH.lock().unwrap() = Some(provider.to_string());
}

#[cfg(all(test, unix))]
pub(super) fn panic_codex_once() {
    PANIC_CODEX.store(true, Ordering::SeqCst);
}

#[cfg(test)]
pub(super) fn fail_spawn_once() {
    FAIL_SPAWN.store(true, Ordering::SeqCst);
}

fn age_ms(now: u64, at: u64) -> Option<u64> {
    if now >= at {
        Some(now - at)
    } else {
        None
    }
}

struct Flight {
    key: String,
    previous: Option<Stored>,
    done: bool,
}

impl Flight {
    fn new(key: String, previous: Option<Stored>) -> Self {
        Self {
            key,
            previous,
            done: false,
        }
    }

    fn finish(mut self, mut reading: Stored, hold: Option<Hold>) {
        if reading.note.is_some() && reading.quotas.is_empty() {
            if let Some(previous) = self.previous.as_ref().filter(|p| !p.quotas.is_empty()) {
                reading.quotas = previous.quotas.clone();
            }
        }
        let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = guard.get_mut(&self.key) {
            slot.reading = Some(reading);
            slot.hold = hold;
            slot.in_flight = false;
        }
        self.done = true;
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = guard.get_mut(&self.key) {
            slot.in_flight = false;
        }
    }
}

/// Production entry point called from the usage snapshot path.
pub(super) fn reading(provider: &str, force: bool, home: Option<&Path>, now: u64) -> Reading {
    #[cfg(test)]
    if let Some(deps) = TEST_DEPS.lock().ok().and_then(|guard| guard.clone()) {
        return reading_with(&deps, provider, force, now);
    }
    let deps = Deps::for_home(home);
    reading_with(&deps, provider, force, now)
}

pub(super) fn reading_with(deps: &Deps, provider: &str, force: bool, now: u64) -> Reading {
    let provider = provider.trim().to_ascii_lowercase();
    let key = deps.key(&provider);
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());

    // A credential-scoped hold lifts only once the credentials change.
    let credential_hold = matches!(
        guard.get(&key).and_then(|s| s.hold.as_ref()),
        Some(Hold::Cred(_))
    );
    if credential_hold {
        let denied = match guard.get(&key).and_then(|s| s.hold.as_ref()) {
            Some(Hold::Cred(stamp)) => stamp.clone(),
            _ => String::new(),
        };
        drop(guard);
        let current = match provider.as_str() {
            "commandcode" => commandcode::cred_stamp(deps),
            _ => claude_cred_stamp(deps),
        };
        guard = state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = guard.get_mut(&key) {
            if current.as_deref() != Some(denied.as_str()) {
                slot.hold = None;
            }
        }
    }

    let slot = guard.entry(key.clone()).or_default();
    if slot.in_flight {
        return view(slot, true);
    }
    let held = match &slot.hold {
        Some(Hold::Until(until)) if now < *until => true,
        Some(Hold::Cred(_)) => true,
        _ => false,
    };
    if held {
        return view(slot, false);
    }
    if let Some(reading) = &slot.reading {
        let fresh = age_ms(now, reading.at).is_some_and(|age| age < REUSE_MS);
        if !force && fresh {
            return view(slot, false);
        }
    }
    if force
        && slot
            .last_attempt
            .is_some_and(|attempted| age_ms(now, attempted).is_some_and(|age| age < REFRESH_GAP_MS))
    {
        return view(slot, false);
    }

    slot.in_flight = true;
    let previous_attempt = slot.last_attempt;
    slot.last_attempt = Some(now);
    let previous = slot.reading.clone();
    let key_for_thread = key.clone();
    let previous_for_thread = previous.clone();
    drop(guard);

    let deps_cloned = deps.clone();
    let provider_cloned = provider;
    #[cfg(test)]
    let fail_spawn = FAIL_SPAWN.swap(false, Ordering::SeqCst);
    #[cfg(not(test))]
    let fail_spawn = false;
    let spawned = if fail_spawn {
        Err(std::io::Error::other("injected spawn failure"))
    } else {
        std::thread::Builder::new().spawn(move || {
            let flight = Flight::new(key_for_thread, previous_for_thread);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fetch(&provider_cloned, &deps_cloned, now)
            }));
            if let Ok((reading, hold)) = outcome {
                flight.finish(reading, hold);
            }
        })
    };
    if spawned.is_err() {
        let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = guard.get_mut(&key) {
            slot.in_flight = false;
            slot.last_attempt = previous_attempt;
        }
        return Reading {
            quotas: previous
                .as_ref()
                .map(|r| r.quotas.clone())
                .unwrap_or_default(),
            note: previous.and_then(|r| r.note),
            pending: false,
        };
    }

    Reading {
        quotas: previous
            .as_ref()
            .map(|r| r.quotas.clone())
            .unwrap_or_default(),
        note: previous.and_then(|r| r.note),
        pending: true,
    }
}

fn view(slot: &Slot, pending: bool) -> Reading {
    Reading {
        quotas: slot
            .reading
            .as_ref()
            .map(|r| r.quotas.clone())
            .unwrap_or_default(),
        note: slot.reading.as_ref().and_then(|r| r.note.clone()),
        pending,
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    window_minutes: u64,
    used_percent: f64,
    resets_at: Option<u64>,
    at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

fn stored_windows(windows: Vec<Window>, at: u64) -> Stored {
    let limits = windows.into_iter().take(MAX_WINDOWS);
    let quotas: Vec<Value> = limits
        .into_iter()
        .filter_map(|window| serde_json::to_value(window).ok())
        .collect();
    Stored {
        note: if quotas.is_empty() {
            Some("No quota was reported.".to_string())
        } else {
            None
        },
        quotas,
        at,
    }
}

fn failure(note: &str, at: u64) -> Stored {
    Stored {
        quotas: Vec::new(),
        note: Some(note.to_string()),
        at,
    }
}

fn fetch(provider: &str, deps: &Deps, now: u64) -> (Stored, Option<Hold>) {
    #[cfg(test)]
    {
        let injected = PANIC_FETCH
            .lock()
            .ok()
            .and_then(|mut guard| match guard.as_deref() {
                Some(name) if name == provider => {
                    *guard = None;
                    Some(())
                }
                _ => None,
            });
        if injected.is_some() {
            panic!("injected quota fetch panic");
        }
    }
    match provider {
        "claude" => fetch_claude(deps, now),
        "codex" => (fetch_codex(deps, now), None),
        "agy" => (fetch_agy(deps, now), None),
        "commandcode" => fetch_commandcode(deps, now),
        _ => (
            failure("No quota is available for this provider.", now),
            None,
        ),
    }
}

#[cfg(test)]
mod tests;

//! Live account quota readings of the agents in `agents`.
//!
//! Every provider is read on its own thread so a slow one never holds up
//! another, and no lock of a workspace or usage ledger is held while waiting.
//! Only the numbers are cached; a token stays in memory for its own requests
//! and is never logged, stored or returned.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde_json::Value;

use super::agents::{self, Agent, CLAUDE_FOLDER};
use super::inventory;
use super::profiles::Profile;

mod agy;
mod claude;
mod codex;
mod commandcode;
mod notes;
mod slots;
mod status;

pub(super) use agy::{fetch_agy, is_direction_char};
use claude::*;
pub(super) use claude::{claude_cred_stamp, fetch_claude};
pub(super) use codex::fetch_codex;
pub(super) use commandcode::{cred_stamp as commandcode_cred_stamp, fetch_commandcode};
pub(super) use notes::*;
use slots::*;
pub(super) use slots::{forget_account, DefaultLogin, Hold, Stored};
pub(super) use status::AccountState;
use status::{plan_name, state_of};

const CLAUDE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";
const COMMANDCODE_ENDPOINT: &str = "https://api.commandcode.ai";
const CLAUDE_TIMEOUT: Duration = Duration::from_secs(10);
const CLAUDE_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const CODEX_TIMEOUT: Duration = Duration::from_secs(10);
const AGY_VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const AGY_USAGE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HTTP_BYTES: usize = 512 * 1024;
const MAX_AGY_OUTPUT: usize = 512 * 1024;
const MAX_CODEX_BYTES: usize = 1024 * 1024;
const MAX_WINDOWS: usize = 8;
const REUSE_MS: u64 = 5 * 60 * 1000;
const REFRESH_GAP_MS: u64 = 60 * 1000;
/// Someone may be signing in right now, and asking costs no request.
const SIGN_IN_GAP_MS: u64 = 5 * 1000;
const RATE_HOLD_MS: u64 = 15 * 60 * 1000;
const MIN_RETRY_HOLD_MS: u64 = 5 * 60 * 1000;
const MAX_RETRY_HOLD_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_RESET_MS: f64 = 8_640_000_000_000_000.0;
const MAX_LABEL_CHARS: usize = 40;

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
    /// The reference of an added account; none reads the CLI's own login.
    pub account: Option<String>,
    /// Where that account keeps its login.
    pub folder: Option<PathBuf>,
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
        let config_dir = std::env::var_os(CLAUDE_FOLDER)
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
            account: None,
            folder: None,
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

#[derive(Clone, Debug, Default)]
pub(super) struct Reading {
    pub quotas: Vec<Value>,
    pub note: Option<String>,
    pub pending: bool,
    pub state: AccountState,
    /// The plan as the provider names it.
    pub plan: Option<String>,
    /// When the provider was last asked, whether or not it answered.
    pub observed_at: Option<u64>,
    pub default_login: DefaultLogin,
}

impl Reading {
    fn of(agent: &Agent, slot: &Slot, now: u64) -> Self {
        let (pending, default_login) = (slot.in_flight, slot.default_login);
        let Some(stored) = &slot.reading else {
            return Self {
                pending,
                default_login,
                ..Self::default()
            };
        };
        Self {
            state: state_of(agent, stored.note.as_deref(), &stored.quotas, now),
            quotas: stored.quotas.clone(),
            note: stored.note.clone(),
            plan: stored.plan.clone(),
            observed_at: Some(stored.observed_at),
            pending,
            default_login,
        }
    }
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

fn deps_for(home: Option<&Path>) -> Deps {
    #[cfg(test)]
    if let Some(deps) = TEST_DEPS.lock().ok().and_then(|guard| guard.clone()) {
        return deps;
    }
    Deps::for_home(home)
}

/// Production entry point called from the usage snapshot path.
pub(super) fn reading(provider: &str, force: bool, home: Option<&Path>, now: u64) -> Reading {
    reading_with(&deps_for(home), provider, force, now)
}

/// A start uses the CLI's own login. What was read of another one is dropped.
pub(super) fn default_login_used(provider: &str, home: &Path) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_millis() as u64);
    default_login_used_with(&deps_for(Some(home)), provider, now);
}

fn default_login_used_with(deps: &Deps, provider: &str, now: u64) {
    let Some(login) = agents::get(provider).and_then(|agent| default_login(agent, deps)) else {
        return;
    };
    let changed = {
        let mut slots = slots();
        let key = slots.key(deps, provider);
        let slot = slots.by_key.get_mut(&key);
        slot.is_some_and(|slot| slot.changed(&login))
    };
    if changed {
        reading_with(deps, provider, false, now);
    }
}

/// The same for an added account. With `ask` off it only tells what is known,
/// so looking at the panel does not start every account's CLI.
pub(super) fn account_reading(
    account: &Profile,
    folder: PathBuf,
    (ask, force): (bool, bool),
    home: Option<&Path>,
    now: u64,
) -> Reading {
    let mut deps = deps_for(home);
    deps.account = Some(account.reference.clone());
    deps.folder = Some(folder);
    let Some(agent) = agents::get(&account.provider) else {
        return Reading::default();
    };
    if ask {
        return reading_with(&deps, &account.provider, force, now);
    }
    let slots = slots();
    let slot = slots.by_key.get(&slots.key(&deps, &account.provider));
    slot.map_or_else(Reading::default, |slot| Reading::of(agent, slot, now))
}

pub(super) fn reading_with(deps: &Deps, provider: &str, force: bool, now: u64) -> Reading {
    let provider = provider.trim().to_ascii_lowercase();
    let Some(agent) = agents::get(&provider) else {
        return Reading::default();
    };
    let login = default_login(agent, deps);
    let mut guard = slots();
    let mut key = guard.key(deps, &provider);
    if let Some(slot) = guard.by_key.get_mut(&key) {
        slot.look(login.as_deref());
    }

    // A credential-scoped hold lifts only once the credentials change.
    let credential_hold = matches!(
        guard.by_key.get(&key).and_then(|s| s.hold.as_ref()),
        Some(Hold::Cred(_))
    );
    if credential_hold {
        let denied = match guard.by_key.get(&key).and_then(|s| s.hold.as_ref()) {
            Some(Hold::Cred(stamp)) => stamp.clone(),
            _ => String::new(),
        };
        drop(guard);
        let current = (agent.login_stamp)(deps);
        guard = slots();
        key = guard.key(deps, &provider);
        if let Some(slot) = guard.by_key.get_mut(&key) {
            if current.as_deref() != Some(denied.as_str()) {
                slot.hold = None;
            }
        }
    }

    let slot = guard.by_key.entry(key.clone()).or_default();
    slot.account.clone_from(&deps.account);
    slot.look(login.as_deref());
    if slot.in_flight {
        return Reading::of(agent, slot, now);
    }
    let held = match &slot.hold {
        Some(Hold::Until(until)) if now < *until => true,
        Some(Hold::Cred(_)) => true,
        _ => false,
    };
    if held {
        return Reading::of(agent, slot, now);
    }
    if let Some(reading) = &slot.reading {
        let fresh = age_ms(now, reading.at).is_some_and(|age| age < REUSE_MS);
        if !force && fresh {
            return Reading::of(agent, slot, now);
        }
    }
    let note = slot.reading.as_ref().and_then(|r| r.note.as_deref());
    let gap = match state_of(agent, note, &[], now) {
        AccountState::SignedOut => SIGN_IN_GAP_MS,
        _ => REFRESH_GAP_MS,
    };
    if force
        && slot
            .last_attempt
            .is_some_and(|attempted| age_ms(now, attempted).is_some_and(|age| age < gap))
    {
        return Reading::of(agent, slot, now);
    }

    slot.in_flight = true;
    let previous_attempt = slot.last_attempt;
    slot.last_attempt = Some(now);
    let started = Reading::of(agent, slot, now);
    let previous = slot.reading.clone();
    let turn = (key.clone(), slot.turn);
    drop(guard);

    let deps_cloned = deps.clone();
    #[cfg(test)]
    let fail_spawn = FAIL_SPAWN.swap(false, Ordering::SeqCst);
    #[cfg(not(test))]
    let fail_spawn = false;
    let spawned = if fail_spawn {
        Err(std::io::Error::other("injected spawn failure"))
    } else {
        std::thread::Builder::new().spawn(move || {
            let flight = Flight::new(agent, turn, login, previous);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fetch(agent, &deps_cloned, now)
            }));
            if let Ok((reading, hold)) = outcome {
                flight.finish(reading, hold);
            }
        })
    };
    if spawned.is_err() {
        if let Some(slot) = slots().by_key.get_mut(&key) {
            slot.in_flight = false;
            slot.last_attempt = previous_attempt;
        }
        return Reading {
            pending: false,
            ..started
        };
    }

    started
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
        plan: None,
        at,
        observed_at: at,
    }
}

fn failure(note: &str, at: u64) -> Stored {
    Stored {
        quotas: Vec::new(),
        note: Some(note.to_string()),
        plan: None,
        at,
        observed_at: at,
    }
}

fn fetch(agent: &Agent, deps: &Deps, now: u64) -> (Stored, Option<Hold>) {
    #[cfg(test)]
    {
        let injected = PANIC_FETCH
            .lock()
            .ok()
            .and_then(|mut guard| match guard.as_deref() {
                Some(name) if name == agent.provider => {
                    *guard = None;
                    Some(())
                }
                _ => None,
            });
        if injected.is_some() {
            panic!("injected quota fetch panic");
        }
    }
    (agent.read)(deps, now)
}

#[cfg(test)]
mod tests;

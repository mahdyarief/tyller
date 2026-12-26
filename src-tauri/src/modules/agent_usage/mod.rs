//! Shared local usage model, incremental log scanning and snapshot assembly.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod adapters;
mod inventory;
mod ledger;
mod quota;
mod rate;
mod scan;
mod time;

use scan::{scan_piece, scan_targets, Target};
pub(crate) use time::opaque;
pub(crate) use time::timestamp_ms;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Sample {
    pub at: u64,
    pub key: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `cache_write` kept for an hour, when the log tells.
    pub cache_write_1h: Option<u64>,
    pub cumulative: bool,
    /// Tokens of the last request alone, when the counts are cumulative:
    /// input, output, cache read, cache write.
    pub last: Option<[u64; 4]>,
    pub cost_micros: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Quota {
    pub window_minutes: u64,
    pub used_percent: f64,
    pub resets_at: Option<u64>,
    pub at: u64,
}

/// Usage attribution evidence for one live leaf. The store itself already
/// binds the workspace id and root fingerprint (its file name), and the
/// ledger's activation, cursor and cumulative baseline bind the active time
/// range. `worker` is the orchestration run id when the leaf belongs to one.
/// There is no trustworthy host source for an account profile key, so none is
/// invented here; a profile change cannot be told apart, only session evidence
/// is attributed. Tab titles are never used.
#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub provider: String,
    pub session: String,
    pub worker: Option<String>,
    pub worker_name: Option<String>,
    pub host: Option<String>,
    pub pane: Option<String>,
    /// Also live in another space or under another worker: held, but its
    /// tokens cannot be attributed.
    pub shared: bool,
}

/// Read under one hold of the ledger lock; a longer line is skipped.
const SCAN_PIECE_BYTES: u64 = 4 * 1024 * 1024;
/// Read by one call. What is left stays marked and is read by the next call.
const SCAN_CALL_BYTES: u64 = 64 * 1024 * 1024;
/// How far back to look for the model when a scan starts inside a Codex log.
const MODEL_LOOKBACK_BYTES: u64 = 16 * 1024 * 1024;
/// An ended session's log may still get its last lines.
const SETTLE_MS: u64 = 10_000;
const MAX_BINDINGS: usize = 128;
const MAX_QUOTA_PROVIDERS: usize = 8;
const MAX_QUOTA_WINDOWS: usize = 8;
const MAX_QUOTA_WORKSPACES: usize = 16;
const CODEX_META_BYTES: u64 = 256 * 1024;

static PATH_LOCKS: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
/// Last quotas per provider, keyed by ledger path.
type QuotaCache = BTreeMap<PathBuf, BTreeMap<String, Vec<Quota>>>;
static QUOTA_CACHE: OnceLock<Mutex<QuotaCache>> = OnceLock::new();

fn path_lock(path: &Path) -> Arc<Mutex<()>> {
    let locks = PATH_LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let Ok(mut locks) = locks.lock() else {
        return Arc::new(Mutex::new(()));
    };
    if let Some(lock) = locks.get(path) {
        return Arc::clone(lock);
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(path.to_path_buf(), Arc::clone(&lock));
    lock
}

/// `at` is when the leaf changed or the bindings were collected, not when this
/// task got the ledger lock.
pub(crate) fn execute_at(
    path: &Path,
    root: &Path,
    bindings: Vec<Binding>,
    action: &str,
    show_quota: bool,
    at: u64,
) -> Result<Value, String> {
    execute_inner(
        path,
        root,
        home_dir().as_deref(),
        bindings,
        action,
        show_quota,
        at,
        &inventory::clients,
    )
}

/// Binding identity as the ledger stores it: provider and opaque session.
fn owners(bindings: &[Binding]) -> Vec<(String, String)> {
    bindings
        .iter()
        .map(|b| (b.provider.trim().to_ascii_lowercase(), b.session.trim()))
        .filter(|(provider, session)| !provider.is_empty() && !session.is_empty())
        .map(|(provider, session)| (provider, opaque(session)))
        .collect()
}

/// Open a window for each session that is live at `at` without one: it was
/// never seen, or it came back unnoticed after its window was closed.
fn open_missing(ledger: &mut ledger::Ledger, bindings: &[Binding], at: u64) -> bool {
    let mut changed = false;
    for binding in bindings.iter().filter(|b| !b.shared) {
        for (provider, session) in owners(std::slice::from_ref(binding)) {
            let key = ledger::owner_key(&provider, &session);
            if !ledger.window_known(&key) {
                ledger.open_unknown(&provider, &session, at);
            } else if ledger.closed_at(&key).is_some_and(|end| end < at) {
                ledger.open_window(&provider, &session, at);
            } else {
                continue;
            }
            ledger.expect_usage(key, owner_of(binding));
            changed = true;
        }
    }
    changed
}

fn owner_of(binding: &Binding) -> ledger::Owner {
    ledger::Owner {
        worker: binding.worker.clone(),
        worker_name: binding.worker_name.clone(),
        host: binding.host.clone(),
        pane: binding.pane.clone(),
    }
}

/// The same `execute_at` against a fixture home, for the workspace_state tests.
#[cfg(test)]
pub(crate) fn execute_in(
    home: &Path,
    path: &Path,
    root: &Path,
    bindings: Vec<Binding>,
    action: &str,
    at: u64,
) -> Value {
    execute_inner(path, root, Some(home), bindings, action, false, at, &|_| {
        Vec::new()
    })
    .unwrap()
}

/// Cheap outside-lock check before spawning a background finish scan. A
/// workspace with no saved choice records by default.
pub(crate) fn is_enabled(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    path.is_file()
        && ledger::Ledger::load(path)
            .map(|ledger| ledger.enabled_since.is_some())
            .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn execute_inner(
    path: &Path,
    root: &Path,
    home: Option<&Path>,
    bindings: Vec<Binding>,
    action: &str,
    show_quota: bool,
    now: u64,
    clients_fn: &dyn Fn(bool) -> Vec<Value>,
) -> Result<Value, String> {
    let refresh_clients = action == "refresh";
    let background = matches!(action, "bind" | "rebind" | "finish" | "drop" | "release");
    let lock = path_lock(path);
    let mut left = SCAN_CALL_BYTES;
    let mut targets: Option<Vec<Target>> = None;
    // One piece of the logs per turn, saved and with the lock given up in between.
    let (ledger, unfinished) = loop {
        let _guard = lock
            .lock()
            .map_err(|_| "Usage store is unavailable".to_string())?;
        let existed = path.exists();
        let mut ledger = ledger::Ledger::load(path)?;
        let mut save = false;
        if targets.is_none() {
            // No saved choice means recording is on by default; a saved "off"
            // (a ledger with no start time) stays off.
            if !existed && ledger.enabled_since.is_none() {
                ledger.enabled_since = Some(now);
            }
            let step = apply(&mut ledger, path, &bindings, action, now)?;
            save = step.save;
            targets = Some(match home.filter(|_| step.scan) {
                Some(home) => scan_targets(&ledger, home, root, &bindings, !background),
                None => Vec::new(),
            });
        }
        let mut unfinished = false;
        if let (Some(targets), Some(_)) = (&mut targets, ledger.enabled_since) {
            let piece = scan_piece(
                &mut ledger,
                path,
                root,
                targets,
                left.min(SCAN_PIECE_BYTES),
                now,
            );
            left = left.saturating_sub(piece.read);
            save |= piece.changed;
            unfinished = !targets.is_empty();
        }
        if save {
            ledger.save(path, now)?;
        }
        if !unfinished || left == 0 {
            break (ledger, unfinished);
        }
    };
    if background {
        // Background completion has no snapshot caller; never probe CLI versions here.
        return Ok(Value::Null);
    }

    if action == "follow" {
        return snapshot(&ledger, unfinished, Vec::new(), now);
    }

    // Outside the ledger lock: quota providers may wait on the network or a CLI.
    let mut clients = clients_fn(refresh_clients && show_quota);
    attach_quotas(&mut clients, path, show_quota, refresh_clients, home, now);
    snapshot(&ledger, unfinished, clients, now)
}

#[derive(Default)]
struct Step {
    scan: bool,
    save: bool,
}

/// What the action itself changes in the ledger, before any log is read.
fn apply(
    ledger: &mut ledger::Ledger,
    path: &Path,
    bindings: &[Binding],
    action: &str,
    now: u64,
) -> Result<Step, String> {
    let mut step = Step::default();
    match action {
        "read" | "follow" | "refresh" => {
            if ledger.enabled_since.is_some() {
                step.save = open_missing(ledger, bindings, now) || action == "refresh";
                step.scan = true;
            }
        }
        "enable" => {
            // Open the live leaves now, so tokens before the first read count.
            if ledger.enabled_since.is_none() {
                ledger.enabled_since = Some(now);
                ledger.reset_progress();
            }
            open_missing(ledger, bindings, now);
            step.save = true;
        }
        "disable" => {
            ledger.enabled_since = None;
            ledger.reset_progress();
            clear_quotas(path);
            step.save = true;
        }
        "clear" => {
            let was_enabled = ledger.enabled_since.is_some();
            *ledger = ledger::Ledger::default();
            if was_enabled {
                ledger.enabled_since = Some(now);
                open_missing(ledger, bindings, now);
            }
            clear_quotas(path);
            step.save = true;
        }
        // Leaf changes. Each carries its own time, so they may run in any order.
        // Nothing is written when usage is off for this workspace.
        "bind" | "rebind" | "finish" | "drop" | "release" => {
            if ledger.enabled_since.is_none() {
                return Ok(step);
            }
            for binding in bindings {
                for (provider, session) in owners(std::slice::from_ref(binding)) {
                    let key = ledger::owner_key(&provider, &session);
                    let open = ledger.open_at(&key, now);
                    match action {
                        // A repeated report of the same session changes nothing.
                        "rebind" if open => continue,
                        "bind" | "rebind" => {
                            ledger.open_window(&provider, &session, now);
                            ledger.expect_usage(key.clone(), owner_of(binding));
                            // Its finish ran first and left the reading to us.
                            step.scan |= ledger.closed_after(&key, now);
                        }
                        // Another space took the session over.
                        "release" if !open => continue,
                        "finish" | "release" => {
                            // Not open means its bind is still queued: do not
                            // move the cursor past samples that bind will own.
                            step.scan |= open;
                            // Close before scanning, or the last read takes the
                            // next owner's samples.
                            ledger.close_window(&provider, &session, now);
                        }
                        _ => ledger.drop_window(&provider, &session, now),
                    }
                    step.save = true;
                }
            }
        }
        _ => return Err("Unknown usage action".to_string()),
    }
    Ok(step)
}

fn attach_quotas(
    clients: &mut [Value],
    ledger_path: &Path,
    show_quota: bool,
    force: bool,
    home: Option<&Path>,
    now: u64,
) {
    for client in clients.iter_mut() {
        let Some(object) = client.as_object_mut() else {
            continue;
        };
        if !show_quota {
            object.insert("quotas".to_string(), json!([]));
            object.insert("auth".to_string(), json!("Unknown"));
            object.insert("quotaNote".to_string(), Value::Null);
            object.insert("quotaPending".to_string(), json!(false));
            continue;
        }
        let provider = object
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let installed = object
            .get("installed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let reading = if installed && matches!(provider.as_str(), "claude" | "codex" | "agy") {
            quota::reading(&provider, force, home, now)
        } else {
            quota::Reading {
                quotas: Vec::new(),
                note: None,
                pending: false,
            }
        };
        let live = !reading.quotas.is_empty();
        let quotas = if live {
            Value::Array(reading.quotas)
        } else {
            let cached = cached_quotas(ledger_path, &provider);
            if cached.is_empty() {
                json!([])
            } else {
                serde_json::to_value(cached).unwrap_or_else(|_| json!([]))
            }
        };
        object.insert("quotas".to_string(), quotas);
        object.insert(
            "quotaNote".to_string(),
            reading.note.map(Value::String).unwrap_or(Value::Null),
        );
        object.insert("quotaPending".to_string(), json!(reading.pending));
    }
}

fn quota_cache() -> &'static Mutex<QuotaCache> {
    QUOTA_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn clear_quotas(ledger_path: &Path) {
    if let Ok(mut cache) = quota_cache().lock() {
        cache.remove(ledger_path);
    }
}

fn cache_quotas(ledger_path: &Path, provider: &str, quotas: Vec<Quota>) {
    let Ok(mut cache) = quota_cache().lock() else {
        return;
    };
    if !cache.contains_key(ledger_path) {
        while cache.len() >= MAX_QUOTA_WORKSPACES {
            let Some(first) = cache.keys().next().cloned() else {
                break;
            };
            cache.remove(&first);
        }
    }
    let providers = cache.entry(ledger_path.to_path_buf()).or_default();
    if !providers.contains_key(provider) {
        while providers.len() >= MAX_QUOTA_PROVIDERS {
            let Some(first) = providers.keys().next().cloned() else {
                break;
            };
            providers.remove(&first);
        }
    }
    let entry = providers.entry(provider.to_string()).or_default();
    for quota in quotas {
        entry.retain(|existing| existing.window_minutes != quota.window_minutes);
        entry.push(quota);
    }
    if entry.len() > MAX_QUOTA_WINDOWS {
        entry.sort_by_key(|quota| quota.at);
        let excess = entry.len() - MAX_QUOTA_WINDOWS;
        entry.drain(..excess);
    }
}

fn cached_quotas(ledger_path: &Path, provider: &str) -> Vec<Quota> {
    quota_cache()
        .lock()
        .ok()
        .and_then(|cache| {
            cache
                .get(ledger_path)
                .and_then(|providers| providers.get(provider).cloned())
        })
        .unwrap_or_default()
}

fn snapshot(
    ledger: &ledger::Ledger,
    unfinished: bool,
    clients: Vec<Value>,
    now: u64,
) -> Result<Value, String> {
    let mut rows = serde_json::to_value(&ledger.rows).map_err(|_| "Invalid usage snapshot")?;
    if let Some(rows) = rows.as_array_mut() {
        // A subagent's log is read after its session's own.
        rows.sort_by_key(|row| row["at"].as_u64());
        for row in rows {
            rate::annotate(row);
        }
    }
    let mut missing: Vec<Value> = ledger.gaps.iter().map(|gap| json!(gap)).collect();
    if unfinished || ledger.rechecking() {
        missing.push(json!("reading"));
    }
    Ok(json!({
        "enabled": ledger.enabled_since.is_some(),
        "partial": !missing.is_empty(),
        "missing": missing,
        "updatedAt": now,
        "clients": clients,
        "rows": rows,
    }))
}

fn home_dir() -> Option<PathBuf> {
    for key in ["HOME", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;

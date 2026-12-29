use super::*;
use quota::AccountState;

/// Last quotas per provider, keyed by ledger path.
type QuotaCache = BTreeMap<PathBuf, BTreeMap<String, Vec<Quota>>>;
static QUOTA_CACHE: OnceLock<Mutex<QuotaCache>> = OnceLock::new();

const MAX_QUOTA_PROVIDERS: usize = 8;
const MAX_QUOTA_WINDOWS: usize = 8;
const MAX_QUOTA_WORKSPACES: usize = 16;

pub(super) fn attach_quotas(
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
            object.insert("accountState".to_string(), json!(AccountState::Unknown));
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
        let read = matches!(
            provider.as_str(),
            "claude" | "codex" | "agy" | "commandcode"
        );
        let reading = if installed && read {
            quota::reading(&provider, force, home, now)
        } else {
            quota::Reading::default()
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
        object.insert("accountState".to_string(), json!(reading.state));
        object.insert("plan".to_string(), json!(reading.plan));
        object.insert("observedAt".to_string(), json!(reading.observed_at));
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

pub(super) fn clear_quotas(ledger_path: &Path) {
    if let Ok(mut cache) = quota_cache().lock() {
        cache.remove(ledger_path);
    }
}

pub(super) fn cache_quotas(ledger_path: &Path, provider: &str, quotas: Vec<Quota>) {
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

pub(super) fn cached_quotas(ledger_path: &Path, provider: &str) -> Vec<Quota> {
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

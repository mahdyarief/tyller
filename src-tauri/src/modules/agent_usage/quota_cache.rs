use super::*;
use profiles::Profiles;
use quota::AccountState;

/// Last quotas per provider and account, keyed by ledger path.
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
    // The ledger lies in the app's data folder.
    let dir = ledger_path.parent().unwrap_or(Path::new(""));
    let profiles = match Profiles::load(dir) {
        Ok(profiles) if show_quota => profiles,
        _ => Profiles::default(),
    };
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
        let reading = if installed {
            quota::reading(&provider, force, home, now)
        } else {
            quota::Reading::default()
        };
        // Accounts share the conversations, and a log does not name its login:
        // with more than one, only the reading tells whose numbers these are.
        let one_login = profiles.of(&provider).next().is_none();
        // The logs can also be of the login that was replaced.
        let same = reading.default_login != quota::DefaultLogin::Unchecked;
        let logged = (one_login && same).then(|| quota_key(&provider, None));
        object.insert("defaultLogin".to_string(), json!(reading.default_login));
        insert_reading(object, reading, ledger_path, logged);
        if installed && agents::accounts(&provider).is_some() {
            let accounts = accounts(
                &profiles,
                &provider,
                dir,
                force,
                |account, reading| {
                    let mut entry = serde_json::Map::new();
                    let logged = Some(quota_key(&provider, Some(account)));
                    insert_reading(&mut entry, reading, ledger_path, logged);
                    entry
                },
                home,
                now,
            );
            object.insert("accounts".to_string(), accounts);
        }
    }
}

/// The added accounts of one agent. One is asked when the next start uses it,
/// or when the person asks for a fresh reading.
fn accounts(
    profiles: &Profiles,
    provider: &str,
    dir: &Path,
    force: bool,
    entry: impl Fn(&str, quota::Reading) -> serde_json::Map<String, Value>,
    home: Option<&Path>,
    now: u64,
) -> Value {
    let next = profiles.next(provider).map(|next| &next.reference);
    let entries = profiles.of(provider).map(|account| {
        let selected = next == Some(&account.reference);
        let ready = (selected || force).then(|| profiles::ready(dir, account, home));
        let ask = (matches!(ready, Some(Ok(_))), force);
        let folder = profiles::folder(dir, &account.reference);
        let reading = quota::account_reading(account, folder, ask, home, now);
        let mut entry = entry(&account.reference, reading);
        entry.insert("account".into(), json!(account.reference));
        entry.insert("label".into(), json!(account.label));
        entry.insert("selected".into(), json!(selected));
        let login_command = profiles::login_command(provider);
        entry.insert("loginCommand".into(), json!(login_command));
        Value::Object(entry)
    });
    Value::Array(entries.collect())
}

/// `logged` is the `quota_key` of the logs that stand in for a missing reading.
fn insert_reading(
    object: &mut serde_json::Map<String, Value>,
    reading: quota::Reading,
    ledger_path: &Path,
    logged: Option<String>,
) {
    let quotas = if reading.quotas.is_empty() {
        json!(logged.map_or_else(Vec::new, |key| cached_quotas(ledger_path, &key)))
    } else {
        Value::Array(reading.quotas)
    };
    object.insert("quotas".to_string(), quotas);
    object.insert("accountState".to_string(), json!(reading.state));
    object.insert("plan".to_string(), json!(reading.plan));
    object.insert("observedAt".to_string(), json!(reading.observed_at));
    object.insert("quotaNote".to_string(), json!(reading.note));
    object.insert("quotaPending".to_string(), json!(reading.pending));
}

fn quota_cache() -> &'static Mutex<QuotaCache> {
    QUOTA_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub(super) fn clear_quotas(ledger_path: &Path) {
    if let Ok(mut cache) = quota_cache().lock() {
        cache.remove(ledger_path);
    }
}

/// Whose quota a log tells: the CLI's own login, or an added account.
pub(super) fn quota_key(provider: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => format!("{provider}\0{account}"),
        None => provider.to_owned(),
    }
}

/// Drops what is known of an added account, in every workspace.
pub(super) fn forget_quotas(account: &str) {
    quota::forget_account(account);
    if let Ok(mut cache) = quota_cache().lock() {
        let end = quota_key("", Some(account));
        for providers in cache.values_mut() {
            providers.retain(|key, _| !key.ends_with(&end));
        }
    }
}

/// `key` is a `quota_key`.
pub(super) fn cache_quotas(ledger_path: &Path, key: &str, quotas: Vec<Quota>) {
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
    if !providers.contains_key(key) {
        while providers.len() >= MAX_QUOTA_PROVIDERS {
            let Some(first) = providers.keys().next().cloned() else {
                break;
            };
            providers.remove(&first);
        }
    }
    let entry = providers.entry(key.to_string()).or_default();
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

pub(super) fn cached_quotas(ledger_path: &Path, key: &str) -> Vec<Quota> {
    quota_cache()
        .lock()
        .ok()
        .and_then(|cache| {
            cache
                .get(ledger_path)
                .and_then(|providers| providers.get(key).cloned())
        })
        .unwrap_or_default()
}

//! CommandCode. Its `/usage` screen has no public interface: these are the
//! requests CLI 1.100.3 makes for it. A reply of another shape gives a note.
use reqwest::Url;

use super::*;

/// The login the CLI itself would use: its variable first, then its file.
fn login(deps: &Deps) -> Option<String> {
    let usable = |key: &str| Some(key.trim().to_string()).filter(|key| !key.is_empty());
    if let Some(key) = deps.commandcode_key.as_deref().and_then(usable) {
        return Some(key);
    }
    let path = deps.home.as_ref()?.join(".commandcode/auth.json");
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    usable(value.get("apiKey")?.as_str()?)
}

pub(super) fn cred_stamp(deps: &Deps) -> Option<String> {
    login(deps).map(|key| sha256_hex(key.as_bytes()))
}

fn get(deps: &Deps, key: &str, route: &str, params: &[(&str, &str)]) -> Result<Value, Http> {
    let base = format!("{}{route}", deps.commandcode_endpoint);
    let mut url = Url::parse(&base).map_err(|_| Http::Network)?;
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
    let reply = http_get(deps.claude_timeout, |client| {
        client
            .get(url)
            .bearer_auth(key)
            .header(reqwest::header::ACCEPT, "application/json")
            .build()
    });
    match reply {
        Http::Body(bytes) => serde_json::from_slice(&bytes).map_err(|_| Http::Garbage),
        other => Err(other),
    }
}

fn read(deps: &Deps, key: &str, now: u64) -> Result<Vec<Window>, Http> {
    // Without the account's organization the numbers could be another account's.
    let who = get(deps, key, "/v1/whoami", &[])?;
    let org = who.pointer("/org/id").and_then(Value::as_str);
    let org: Vec<_> = org.map(|id| ("orgId", id)).into_iter().collect();
    let credits = get(deps, key, "/v1/billing/credits", &org)?;
    let mut windows = map_limits(&credits, now).ok_or(Http::Garbage)?;
    // The limits stand on their own when the plan cannot be read.
    if let Ok(subscription) = get(deps, key, "/v1/billing/subscriptions", &org) {
        let start = subscription.pointer("/data/currentPeriodStart");
        if let Some(start) = start.and_then(Value::as_str) {
            let mut params = org.clone();
            params.push(("since", start));
            if let Ok(summary) = get(deps, key, "/v1/usage/summary", &params) {
                windows.extend(map_plan(&credits, &subscription, &summary, now));
            }
        }
    }
    Ok(windows)
}

fn amount(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number >= 0.0).then_some(number)
}

/// None when this is not a reply about credits at all.
pub(super) fn map_limits(credits: &Value, at: u64) -> Option<Vec<Window>> {
    credits.get("credits")?.as_object()?;
    let limits = credits.get("windowLimits");
    if limits.and_then(|l| l.get("limited")) != Some(&Value::Bool(true)) {
        return Some(vec![]);
    }
    let window = |name: &str, window_minutes| {
        let raw = limits?.get(name)?;
        let used = amount(raw.get("used"))?;
        let cap = amount(raw.get("cap")).filter(|cap| *cap > 0.0)?;
        Some(Window {
            window_minutes,
            used_percent: (used / cap * 100.0).min(100.0),
            resets_at: raw.get("resetAt").and_then(parse_resets_at),
            at,
            label: None,
        })
    };
    let windows = [window("fiveHour", 300), window("weekly", 10080)];
    Some(windows.into_iter().flatten().collect())
}

/// The credits of this billing period: spent against spent and left.
pub(super) fn map_plan(
    credits: &Value,
    subscription: &Value,
    summary: &Value,
    at: u64,
) -> Option<Window> {
    let plan = subscription.get("data")?;
    let start = plan.get("currentPeriodStart").and_then(parse_resets_at)?;
    let end = plan.get("currentPeriodEnd").and_then(parse_resets_at)?;
    // Months differ by an hour when the clocks change, so count whole days.
    let days = (end.checked_sub(start)? + 43_200_000) / 86_400_000;
    if end <= at || days == 0 {
        return None;
    }
    let spent = amount(summary.get("totalCost"))?;
    let credits = credits.get("credits")?;
    let mut left = amount(credits.get("monthlyCredits"))?;
    for extra in ["purchasedCredits", "freeCredits"] {
        left += amount(credits.get(extra)).unwrap_or(0.0);
    }
    if spent + left <= 0.0 {
        return None;
    }
    let name = plan.get("planId").and_then(Value::as_str).map(plan_name);
    let left_text = format!("${left:.2} left");
    Some(Window {
        window_minutes: days * 1440,
        used_percent: spent / (spent + left) * 100.0,
        resets_at: Some(end),
        at,
        label: Some(match name.filter(|name| !name.is_empty()) {
            Some(name) => format!("{name}, {left_text}"),
            None => left_text,
        }),
    })
}

/// `individual-pro-v1` is Pro, `teams-pro` is Teams Pro.
fn plan_name(id: &str) -> String {
    let id: String = id.chars().take(24).collect::<String>().to_lowercase();
    let version = |word: &str| {
        word.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    id.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty() && *word != "individual" && !version(word))
        .map(|word| word[..1].to_uppercase() + &word[1..])
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn fetch_commandcode(deps: &Deps, now: u64) -> (Stored, Option<Hold>) {
    let Some(key) = login(deps) else {
        return (failure(COMMANDCODE_SIGNED_OUT, now), None);
    };
    let (note, hold) = match read(deps, &key, now) {
        Ok(windows) => return (stored_windows(windows, now), None),
        Err(Http::Status(401 | 403, _)) => (
            COMMANDCODE_REFUSED,
            Some(Hold::Cred(sha256_hex(key.as_bytes()))),
        ),
        Err(Http::Status(429, retry_after)) => {
            let until = now.saturating_add(retry_hold_ms(retry_after.as_deref()));
            (COMMANDCODE_RATE_LIMITED, Some(Hold::Until(until)))
        }
        Err(Http::Timeout) => (COMMANDCODE_TIMEOUT_NOTE, None),
        Err(Http::Network) => (COMMANDCODE_NETWORK, None),
        Err(_) => (COMMANDCODE_UNAVAILABLE, None),
    };
    (failure(note, now), hold)
}

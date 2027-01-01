use super::super::inventory;
use std::path::Path;

use super::super::timestamp_ms;
use super::*;

// ---------------------------------------------------------------------------
// Claude

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The folder of the account, or the one this computer names.
fn own_folder(deps: &Deps) -> Option<&PathBuf> {
    deps.folder.as_ref().or(deps.config_dir.as_ref())
}

fn claude_config_dir(deps: &Deps) -> Option<PathBuf> {
    own_folder(deps)
        .cloned()
        .or_else(|| deps.home.as_ref().map(|home| home.join(".claude")))
}

fn claude_credentials_path(deps: &Deps) -> Option<PathBuf> {
    Some(claude_config_dir(deps)?.join(".credentials.json"))
}

pub(super) fn keychain_service(config_dir: &Path) -> String {
    let digest = sha256_hex(config_dir.to_string_lossy().as_bytes());
    format!("Claude Code-credentials-{}", &digest[..8])
}

fn read_keychain_item(deps: &Deps, service: &str) -> Option<String> {
    let program = deps.keychain_program.as_deref()?;
    let (code, stdout, _) = inventory::run_command(
        program,
        &[],
        &["find-generic-password", "-s", service, "-w"],
        deps.keychain_timeout,
        64 * 1024,
        &[],
    )
    .ok()?;
    if code != 0 {
        return None;
    }
    let trimmed = stdout.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

struct Candidate {
    raw: String,
    token: String,
    expires_at: Option<u64>,
}

struct Credentials {
    token: String,
    expires_at: Option<u64>,
    stamp: String,
}

fn push_candidate(out: &mut Vec<Candidate>, raw: Option<String>) {
    let Some(raw) = raw else {
        return;
    };
    if let Some((token, expires_at)) = parse_claude_credentials(&raw) {
        out.push(Candidate {
            raw,
            token,
            expires_at,
        });
    }
}

fn claude_credential(deps: &Deps) -> Option<Credentials> {
    let mut candidates = Vec::new();
    if let Some(dir) = claude_config_dir(deps) {
        let scoped = keychain_service(&dir);
        push_candidate(&mut candidates, read_keychain_item(deps, &scoped));
        if own_folder(deps).is_none() && scoped != "Claude Code-credentials" {
            push_candidate(
                &mut candidates,
                read_keychain_item(deps, "Claude Code-credentials"),
            );
        }
    }
    if let Some(path) = claude_credentials_path(deps) {
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() <= 1024 * 1024 {
                if let Ok(raw) = String::from_utf8(bytes) {
                    push_candidate(&mut candidates, Some(raw));
                }
            }
        }
    }
    // The fresher login wins; on a tie the keychain item comes first.
    let mut best: Option<&Candidate> = None;
    for candidate in &candidates {
        let found = candidate.expires_at.unwrap_or(0);
        let kept = best.and_then(|b| b.expires_at).unwrap_or(0);
        if best.is_none() || found > kept {
            best = Some(candidate);
        }
    }
    let best = best?;
    Some(Credentials {
        token: best.token.clone(),
        expires_at: best.expires_at,
        stamp: sha256_hex(best.raw.as_bytes()),
    })
}

pub(in crate::modules::agent_usage) fn claude_cred_stamp(deps: &Deps) -> Option<String> {
    claude_credential(deps).map(|creds| creds.stamp)
}

fn parse_claude_credentials(raw: &str) -> Option<(String, Option<u64>)> {
    let text = raw.trim_start_matches('\u{feff}');
    let value: Value = serde_json::from_str(text).ok()?;
    let oauth = value.get("claudeAiOauth")?;
    let token = oauth.get("accessToken").and_then(Value::as_str)?.trim();
    if token.is_empty() {
        return None;
    }
    let expires_at = oauth
        .get("expiresAt")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value as u64);
    Some((token.to_string(), expires_at))
}

pub(super) enum Http {
    Body(Vec<u8>),
    Status(u16, Option<String>),
    Garbage,
    Timeout,
    Network,
}

pub(super) fn claude_request(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
) -> Result<reqwest::Request, reqwest::Error> {
    client
        .get(endpoint)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header(reqwest::header::ACCEPT, "application/json")
        .build()
}

pub(super) fn http_get(
    timeout: Duration,
    request: impl FnOnce(&reqwest::Client) -> Result<reqwest::Request, reqwest::Error>,
) -> Http {
    let future = async move {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = match reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .build()
        {
            Ok(client) => client,
            Err(_) => return Http::Network,
        };
        let request = match request(&client) {
            Ok(request) => request,
            Err(_) => return Http::Network,
        };
        let response = match client.execute(request).await {
            Ok(response) => response,
            Err(error) => {
                return if error.is_timeout() {
                    Http::Timeout
                } else {
                    Http::Network
                }
            }
        };
        if !response.status().is_success() {
            let retry = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            return Http::Status(response.status().as_u16(), retry);
        }
        let mut response = response;
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_BYTES {
                        return Http::Garbage;
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    return if error.is_timeout() {
                        Http::Timeout
                    } else {
                        Http::Network
                    }
                }
            }
        }
        Http::Body(bytes)
    };
    tauri::async_runtime::block_on(future)
}

/// What `claude auth status --json` says: whether it is signed in, and the
/// plan. Its email and organisation are never taken.
fn claude_status(deps: &Deps) -> Option<(bool, Option<String>)> {
    let dirs = deps.dirs();
    let program = inventory::find_tool("claude", &dirs, deps.home.as_deref())?;
    let text = |path: &Path| path.to_str().map(str::to_owned);
    let home = deps.home.as_deref().and_then(text)?;
    let config = own_folder(deps).and_then(|dir| text(dir));
    let user = std::env::var("USER").unwrap_or_default();
    let mut env = vec![("HOME", home.as_str()), ("USER", user.as_str())];
    env.extend(config.as_deref().map(|dir| (CLAUDE_FOLDER, dir)));
    let (_, stdout, _) = inventory::run_command(
        &program,
        &dirs,
        &["auth", "status", "--json"],
        CLAUDE_STATUS_TIMEOUT,
        64 * 1024,
        &env,
    )
    .ok()?;
    let status: Value = serde_json::from_str(stdout.get(stdout.find('{')?..)?.trim()).ok()?;
    let plan = status.get("subscriptionType").and_then(Value::as_str);
    Some((status.get("loggedIn")?.as_bool()?, plan.and_then(plan_name)))
}

pub(in crate::modules::agent_usage) fn fetch_claude(
    deps: &Deps,
    now: u64,
) -> (Stored, Option<Hold>) {
    let (signed_in, plan) = claude_status(deps).unwrap_or((true, None));
    if !signed_in {
        return (failure(CLAUDE_SIGNED_OUT, now), None);
    }
    let (stored, hold) = fetch_claude_windows(deps, now);
    (Stored { plan, ..stored }, hold)
}

fn fetch_claude_windows(deps: &Deps, now: u64) -> (Stored, Option<Hold>) {
    let Some(creds) = claude_credential(deps) else {
        return (failure(CLAUDE_SIGNED_OUT, now), None);
    };
    if creds.expires_at.is_some_and(|expires| expires <= now) {
        return (failure(CLAUDE_EXPIRED, now), Some(Hold::Cred(creds.stamp)));
    }
    let reply = http_get(deps.claude_timeout, |client| {
        claude_request(client, &deps.claude_endpoint, &creds.token)
    });
    match reply {
        Http::Timeout => (failure(CLAUDE_TIMEOUT_NOTE, now), None),
        Http::Network => (failure(CLAUDE_NETWORK, now), None),
        Http::Status(401, _) => (failure(CLAUDE_EXPIRED, now), Some(Hold::Cred(creds.stamp))),
        Http::Status(403, _) => (
            failure(CLAUDE_FORBIDDEN, now),
            Some(Hold::Cred(creds.stamp)),
        ),
        Http::Status(429, retry_after) => {
            let wait_ms = retry_hold_ms(retry_after.as_deref());
            let mut result = failure(CLAUDE_RATE_LIMITED, now);
            result.at = now.saturating_sub(REUSE_MS);
            (result, Some(Hold::Until(now.saturating_add(wait_ms))))
        }
        Http::Status(_, _) | Http::Garbage => (failure(CLAUDE_GARBAGE, now), None),
        Http::Body(bytes) => {
            let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
                return (failure(CLAUDE_GARBAGE, now), None);
            };
            let Some(windows) = map_claude_usage(&value, now) else {
                return (failure(CLAUDE_GARBAGE, now), None);
            };
            if windows.is_empty() {
                return (failure("Claude reported no quota.", now), None);
            }
            (stored_windows(windows, now), None)
        }
    }
}

pub(super) fn retry_hold_ms(retry_after: Option<&str>) -> u64 {
    retry_after
        .and_then(parse_retry_after_ms)
        .unwrap_or(RATE_HOLD_MS)
        .clamp(MIN_RETRY_HOLD_MS, MAX_RETRY_HOLD_MS)
}

fn parse_retry_after_ms(value: &str) -> Option<u64> {
    let seconds = value.trim().parse::<f64>().ok()?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    Some((seconds * 1000.0).round().min(u64::MAX as f64) as u64)
}

pub(super) fn parse_resets_at(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => parse_reset_number(number.as_f64()?),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Ok(number) = trimmed.parse::<f64>() {
                return parse_reset_number(number);
            }
            timestamp_ms(trimmed).filter(|ms| *ms > 0)
        }
        _ => None,
    }
}

pub(super) fn parse_reset_number(number: f64) -> Option<u64> {
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    let ms = if number > 10_000_000_000.0 {
        number
    } else {
        number * 1000.0
    };
    if !ms.is_finite() || ms > MAX_RESET_MS {
        None
    } else {
        Some(ms as u64)
    }
}

fn map_claude_window(
    raw: Option<&Value>,
    window_minutes: u64,
    label: Option<&str>,
    at: u64,
) -> Option<Window> {
    let object = raw?.as_object()?;
    let percent = object
        .get("utilization")
        .and_then(Value::as_f64)
        .or_else(|| object.get("used_percentage").and_then(Value::as_f64))?;
    if !percent.is_finite() {
        return None;
    }
    Some(Window {
        window_minutes,
        used_percent: percent.clamp(0.0, 100.0),
        resets_at: object.get("resets_at").and_then(parse_resets_at),
        at,
        label: label.map(str::to_string),
    })
}

fn map_claude_fable(object: &serde_json::Map<String, Value>, at: u64) -> Option<Window> {
    let scoped = object
        .get("limits")
        .and_then(Value::as_array)
        .and_then(|limits| {
            limits.iter().find(|limit| {
                let Some(limit) = limit.as_object() else {
                    return false;
                };
                let kind_ok = limit.get("kind").and_then(Value::as_str) == Some("weekly_scoped");
                let percent_ok = limit
                    .get("percent")
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite);
                let model_ok = limit
                    .get("scope")
                    .and_then(|scope| scope.pointer("/model/display_name"))
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("fable"));
                kind_ok && percent_ok && model_ok
            })
        });
    if let Some(limit) = scoped {
        let percent = limit.get("percent").and_then(Value::as_f64)?;
        if percent.is_finite() {
            return Some(Window {
                window_minutes: 10080,
                used_percent: percent.clamp(0.0, 100.0),
                resets_at: limit.get("resets_at").and_then(parse_resets_at),
                at,
                label: Some("Fable".to_string()),
            });
        }
    }
    for key in ["fable_weekly", "fable_seven_day", "seven_day_fable"] {
        if let Some(window) = map_claude_window(object.get(key), 10080, Some("Fable"), at) {
            return Some(window);
        }
    }
    None
}

pub(super) fn map_claude_usage(value: &Value, at: u64) -> Option<Vec<Window>> {
    let object = value.as_object()?;
    let mut windows = Vec::new();
    if let Some(window) = map_claude_window(object.get("five_hour"), 300, None, at) {
        windows.push(window);
    }
    if let Some(window) = map_claude_window(object.get("seven_day"), 10080, None, at) {
        windows.push(window);
    }
    if let Some(window) = map_claude_fable(object, at) {
        windows.push(window);
    }
    Some(windows)
}

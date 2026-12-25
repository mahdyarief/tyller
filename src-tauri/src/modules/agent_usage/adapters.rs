//! Structured usage adapters for Claude Code transcripts and Codex rollouts.
//!
//! Parsing only reads an already-decoded JSON value; discovery only inspects
//! directory entries and never opens session files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::{opaque, timestamp_ms, Quota, Sample};

const MAX_MODEL_CHARS: usize = 120;
const DISCOVERY_BUDGET: usize = 4096;
/// Names looked at to find ended sessions again.
const FIND_BUDGET: usize = 50_000;
const MAX_SUBAGENT_LOGS: usize = 1000;
const CODEX_MAX_DEPTH: usize = 4;
const MS_THRESHOLD: u64 = 100_000_000_000;
const MAX_COST_MICROS: u64 = 1_000_000_000_000;
const MAX_COUNT: u64 = 1_000_000_000_000_000;

pub(super) fn parse(provider: &str, session: &str, value: &Value) -> (Option<Sample>, Vec<Quota>) {
    match provider.trim().to_ascii_lowercase().as_str() {
        "claude" => parse_claude(session, value),
        "codex" => parse_codex(session, value),
        _ => (None, Vec::new()),
    }
}

pub(super) fn discover(
    provider: &str,
    home: &Path,
    root: &Path,
    session: &str,
) -> Option<PathBuf> {
    let session = session.trim().to_ascii_lowercase();
    if !is_uuid(&session) {
        return None;
    }
    match provider.trim().to_ascii_lowercase().as_str() {
        "claude" => discover_claude(home, root, &session),
        "codex" => discover_codex(home, &session),
        _ => None,
    }
}

fn sanitize(value: Option<&str>) -> String {
    let cleaned: String = value
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    cleaned.trim().chars().take(MAX_MODEL_CHARS).collect()
}

fn as_count(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    let count = value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= MAX_COUNT as f64)
            .map(|n| n as u64)
    })?;
    (count <= MAX_COUNT).then_some(count)
}

fn session_matches(declared: &str, session: &str) -> bool {
    declared.trim().eq_ignore_ascii_case(session.trim())
}

fn usd_micros(value: &Value) -> Option<u64> {
    usd_to_micros(value.as_f64()?)
}

fn usd_to_micros(number: f64) -> Option<u64> {
    let micros = number * 1_000_000.0;
    if !micros.is_finite() || micros < 0.0 || micros > MAX_COST_MICROS as f64 {
        return None;
    }
    Some(micros.round() as u64)
}

fn cost_micros(containers: &[Option<&Value>]) -> Option<u64> {
    containers.iter().flatten().find_map(|container| {
        ["costUSD", "cost_usd"]
            .iter()
            .find_map(|field| container.get(*field).and_then(usd_micros))
    })
}

fn parse_claude(session: &str, value: &Value) -> (Option<Sample>, Vec<Quota>) {
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return (None, Vec::new());
    }
    let declared_session = value
        .get("sessionId")
        .or_else(|| value.get("session_id"))
        .and_then(Value::as_str);
    if let Some(declared) = declared_session {
        if !session_matches(declared, session) {
            return (None, Vec::new());
        }
    }
    let Some(at) = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(timestamp_ms)
    else {
        return (None, Vec::new());
    };
    let message = value.get("message");
    let Some(usage) = message.and_then(|m| m.get("usage")) else {
        return (None, Vec::new());
    };
    let input = as_count(usage.get("input_tokens")).unwrap_or(0);
    let output = as_count(usage.get("output_tokens")).unwrap_or(0);
    let cache_read = as_count(usage.get("cache_read_input_tokens")).unwrap_or(0);
    let written = |kind: &str| as_count(usage.get("cache_creation").and_then(|c| c.get(kind)));
    let split = match (written("ephemeral_5m_input_tokens"), written("ephemeral_1h_input_tokens")) {
        (None, None) => None,
        (short, hour) => Some((short.unwrap_or(0), hour.unwrap_or(0))),
    };
    let cache_write = as_count(usage.get("cache_creation_input_tokens"))
        .unwrap_or_else(|| split.map_or(0, |(short, hour)| short + hour));
    // A split that does not add up is no split.
    let cache_write_1h = split
        .filter(|(short, hour)| short + hour == cache_write)
        .map(|(_, hour)| hour);
    if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
        return (None, Vec::new());
    }

    let message_id = message
        .and_then(|m| m.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let request_id = value
        .get("requestId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let row_uuid = value
        .get("uuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let material = match (message_id, request_id, row_uuid) {
        (Some(id), Some(request), _) => format!("claude:{id}:{request}"),
        (Some(id), None, _) => format!("claude:msg:{id}"),
        (None, _, Some(uuid)) => format!("claude:uuid:{uuid}"),
        _ => format!(
            "claude:row:{}:{at}:{input}:{output}:{cache_read}:{cache_write}",
            session.trim()
        ),
    };
    let model = sanitize(
        message
            .and_then(|m| m.get("model"))
            .or_else(|| value.get("model"))
            .and_then(Value::as_str),
    );

    let cost = cost_micros(&[
        Some(value),
        message,
        value.get("usage"),
        message.and_then(|m| m.get("usage")),
    ]);

    (
        Some(Sample {
            at,
            key: opaque(&material),
            model,
            input,
            output,
            cache_read,
            cache_write,
            cache_write_1h,
            cumulative: false,
            last: None,
            cost_micros: cost,
        }),
        Vec::new(),
    )
}

fn parse_codex(session: &str, value: &Value) -> (Option<Sample>, Vec<Quota>) {
    let record_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    let payload = value.get("payload");
    let declared_session = value
        .get("sessionId")
        .or_else(|| value.get("session_id"))
        .or_else(|| payload.and_then(|p| p.get("session_id")))
        .and_then(Value::as_str);
    if let Some(declared) = declared_session {
        if !session_matches(declared, session) {
            return (None, Vec::new());
        }
    }
    if record_type == "session_meta" {
        if let Some(id) = payload.and_then(|p| p.get("id")).and_then(Value::as_str) {
            if !session_matches(id, session) {
                return (None, Vec::new());
            }
        }
        return (None, Vec::new());
    }
    if record_type != "event_msg"
        || payload.and_then(|p| p.get("type")).and_then(Value::as_str) != Some("token_count")
    {
        return (None, Vec::new());
    }
    let Some(at) = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(timestamp_ms)
    else {
        return (None, Vec::new());
    };

    let payload_info = payload.and_then(|p| p.get("info"));
    let cost = cost_micros(&[
        Some(value),
        payload,
        payload.and_then(|p| p.get("usage")),
        payload_info,
        payload_info.and_then(|i| i.get("total_token_usage")),
    ]);
    let sample = payload_info
        .and_then(|i| i.get("total_token_usage"))
        .and_then(|totals| {
            let [input, output, cache_read, cache_write] = codex_tokens(totals);
            if input == 0 && cache_read == 0 && cache_write == 0 && output == 0 {
                return None;
            }
            let raw_input = input + cache_read + cache_write;
            let reasoning = as_count(totals.get("reasoning_output_tokens")).unwrap_or(0);
            let total = as_count(totals.get("total_tokens")).unwrap_or(0);
            let key = opaque(&format!(
                "codex:{}:{at}:{raw_input}:{cache_read}:{output}:{reasoning}:{total}",
                session.trim()
            ));
            Some(Sample {
                at,
                key,
                model: codex_model(payload),
                input,
                output,
                cache_read,
                cache_write,
                cache_write_1h: None,
                cumulative: true,
                last: payload_info.and_then(|i| i.get("last_token_usage")).map(codex_tokens),
                cost_micros: cost,
            })
        });

    let mut quotas = Vec::new();
    if let Some(limits) = payload.and_then(|p| p.get("rate_limits")) {
        for slot in ["primary", "secondary"] {
            if let Some(quota) = parse_quota(limits.get(slot), at) {
                quotas.push(quota);
            }
        }
    }
    (sample, quotas)
}

/// Input, output, cache read and cache write. Codex counts both cache kinds
/// inside its input; here, as in Claude logs, input is what remains.
fn codex_tokens(usage: &Value) -> [u64; 4] {
    let count = |key: &str| as_count(usage.get(key)).unwrap_or(0);
    let raw_input = count("input_tokens");
    let read = count("cached_input_tokens").min(raw_input);
    let write = count("cache_write_input_tokens").min(raw_input - read);
    [raw_input - read - write, count("output_tokens"), read, write]
}

/// The model a Codex record names for the `token_count` events after it, which
/// carry none. `token_usage_record` repeats their tokens, so only its model is used.
pub(super) fn codex_context_model(session: &str, value: &Value) -> Option<String> {
    let payload = value.get("payload")?;
    let is = |kind: &str| {
        [value, payload].iter().any(|v| v.get("type").and_then(Value::as_str) == Some(kind))
    };
    if !is("turn_context") && !is("token_usage_record") {
        return None;
    }
    if payload
        .get("session_id")
        .and_then(Value::as_str)
        .is_some_and(|declared| !session_matches(declared, session))
    {
        return None;
    }
    Some(codex_model(Some(payload))).filter(|model| !model.is_empty())
}

fn codex_model(payload: Option<&Value>) -> String {
    let Some(payload) = payload else {
        return String::new();
    };
    let found = [
        payload.get("model"),
        payload.get("model_name"),
        payload.get("info").and_then(|i| i.get("model")),
        payload.get("info").and_then(|i| i.get("model_name")),
        payload.get("metadata").and_then(|m| m.get("model")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|s| !s.is_empty());
    sanitize(found)
}

fn parse_quota(raw: Option<&Value>, at: u64) -> Option<Quota> {
    let raw = raw?;
    let used_percent = raw.get("used_percent").and_then(Value::as_f64)?;
    if !used_percent.is_finite() {
        return None;
    }
    let used_percent = used_percent.clamp(0.0, 100.0);
    let window_minutes = as_count(raw.get("window_minutes"))
        .or_else(|| as_count(raw.get("window_seconds")).map(|seconds| seconds / 60))
        .filter(|minutes| *minutes > 0)?;
    let resets_at = raw.get("resets_at").and_then(reset_ms);
    Some(Quota {
        window_minutes,
        used_percent,
        resets_at,
        at,
    })
}

fn reset_ms(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_f64() {
        if !number.is_finite() || number <= 0.0 {
            return None;
        }
        let raw = number as u64;
        if raw >= MS_THRESHOLD {
            return Some(raw);
        }
        return raw.checked_mul(1000);
    }
    let text = value.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<f64>() {
        return reset_ms(&Value::from(number));
    }
    timestamp_ms(text)
}

fn is_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    value.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

fn claude_project_dir_name(root: &Path) -> String {
    root.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect()
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn contained_regular(base: &Path, candidate: &Path) -> Option<PathBuf> {
    let base_canon = fs::canonicalize(base).ok()?;
    let relative = candidate.strip_prefix(base).ok()?;
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return None;
    }
    let mut cursor = base.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        if !matches!(component, Component::Normal(_)) {
            return None;
        }
        cursor.push(component.as_os_str());
        let meta = fs::symlink_metadata(&cursor).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        if index + 1 == components.len() {
            if !meta.file_type().is_file() {
                return None;
            }
        } else if !meta.file_type().is_dir() {
            return None;
        }
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    if !canonical.starts_with(&base_canon) {
        return None;
    }
    Some(canonical)
}

fn discover_claude(home: &Path, root: &Path, session: &str) -> Option<PathBuf> {
    let claude_home = home.join(".claude");
    let base = claude_home.join("projects");
    if !real_dir(&claude_home) || !real_dir(&base) {
        return None;
    }
    let file_name = format!("{session}.jsonl");
    let encoded_roots = claude_roots(root);
    for encoded in &encoded_roots {
        if let Some(found) = contained_regular(&base, &base.join(encoded).join(&file_name)) {
            return Some(found);
        }
    }
    // Bounded scan of immediate project dirs for sessions started in a subdirectory of root.
    let mut dirs: Vec<PathBuf> = fs::read_dir(&base)
        .ok()?
        .flatten()
        .take(DISCOVERY_BUDGET)
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !in_claude_roots(&encoded_roots, name) || !real_dir(&dir) {
            continue;
        }
        if let Some(found) = contained_regular(&base, &dir.join(&file_name)) {
            return Some(found);
        }
    }
    None
}

/// Raw ids of the sessions whose opaque ids are in `wanted`, found by the names
/// of the log files: the ledger itself keeps no raw id.
pub(super) fn find_sessions(
    provider: &str,
    home: &Path,
    root: &Path,
    wanted: &BTreeSet<&str>,
) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut check = |path: &Path| {
        let Some(stem) = path.file_stem().and_then(|n| n.to_str()) else {
            return;
        };
        let id = stem
            .len()
            .checked_sub(36)
            .and_then(|start| stem.get(start..))
            .map(str::to_ascii_lowercase)
            .filter(|id| is_uuid(id));
        if let Some(id) = id {
            let hashed = opaque(&id);
            if wanted.contains(hashed.as_str()) {
                found.insert(hashed, id);
            }
        }
    };
    let mut stack = match provider {
        "claude" => {
            let base = home.join(".claude").join("projects");
            let encoded = claude_roots(root);
            sorted_entries(&base)
                .into_iter()
                .filter(|dir| {
                    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    in_claude_roots(&encoded, name)
                })
                .map(|dir| (dir, CODEX_MAX_DEPTH))
                .collect()
        }
        "codex" => ["archived_sessions", "sessions"]
            .map(|name| (home.join(".codex").join(name), 0))
            .to_vec(),
        _ => Vec::new(),
    };
    // Days sort by name, so the newest logs come first.
    let mut budget = FIND_BUDGET;
    while let Some((dir, depth)) = stack.pop() {
        if !real_dir(&dir) {
            continue;
        }
        for path in sorted_entries(&dir) {
            if budget == 0 {
                return found;
            }
            budget -= 1;
            if path.extension().is_some_and(|ext| ext == "jsonl") {
                check(&path);
            } else if depth < CODEX_MAX_DEPTH {
                stack.push((path, depth + 1));
            }
        }
    }
    found
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

fn claude_roots(root: &Path) -> Vec<String> {
    let mut encoded = vec![claude_project_dir_name(root)];
    if let Ok(canonical) = fs::canonicalize(root) {
        if canonical != root {
            encoded.push(claude_project_dir_name(&canonical));
        }
    }
    encoded
}

/// A project folder of the root itself or of a folder inside it.
fn in_claude_roots(encoded: &[String], name: &str) -> bool {
    encoded
        .iter()
        .any(|root| name.strip_prefix(root.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')))
}

/// Logs of the subagents a Claude session started, in a folder named after it.
/// True when there are more than are read.
pub(super) fn subagent_logs(provider: &str, log: &Path) -> (Vec<PathBuf>, bool) {
    let own = log.with_extension("");
    let dir = own.join("subagents");
    if provider != "claude" || !real_dir(&own) || !real_dir(&dir) {
        return (Vec::new(), false);
    }
    let mut logs: Vec<PathBuf> = sorted_entries(&dir)
        .into_iter()
        .filter(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with("agent-") && name.ends_with(".jsonl")
        })
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
        .collect();
    let more = logs.len() > MAX_SUBAGENT_LOGS;
    logs.truncate(MAX_SUBAGENT_LOGS);
    (logs, more)
}

fn uuid_v7_day(session: &str) -> Option<(i64, u32, u32)> {
    let bytes = session.as_bytes();
    if bytes.len() != 36 || bytes[14] != b'7' {
        return None;
    }
    let hi = u32::from_str_radix(session.get(0..8)?, 16).ok()?;
    let lo = u32::from_str_radix(session.get(9..13)?, 16).ok()?;
    let ms = ((hi as u64) << 16) | lo as u64;
    Some(civil_from_days((ms / 86_400_000) as i64))
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn codex_matches(base: &Path, dir: &Path, suffix: &str, plain: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = entries
        .flatten()
        .take(DISCOVERY_BUDGET)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(suffix) || name == plain {
                contained_regular(base, &entry.path())
            } else {
                None
            }
        })
        .collect();
    matches.sort();
    matches
}

fn discover_codex(home: &Path, session: &str) -> Option<PathBuf> {
    let codex_home = home.join(".codex");
    if !real_dir(&codex_home) {
        return None;
    }
    let sessions = codex_home.join("sessions");
    let archives = codex_home.join("archived_sessions");
    let suffix = format!("-{session}.jsonl");
    let plain = format!("{session}.jsonl");
    if real_dir(&sessions) {
        if let Some((year, month, day)) = uuid_v7_day(session) {
            let year_dir = sessions.join(format!("{year:04}"));
            let month_dir = year_dir.join(format!("{month:02}"));
            let day_dir = month_dir.join(format!("{day:02}"));
            if real_dir(&year_dir) && real_dir(&month_dir) && real_dir(&day_dir) {
                let mut matches = codex_matches(&sessions, &day_dir, &suffix, &plain);
                if let Some(found) = matches.pop() {
                    return Some(found);
                }
            }
        }
    }
    for base in [sessions, archives] {
        if !real_dir(&base) {
            continue;
        }
        let mut budget = DISCOVERY_BUDGET;
        let mut stack: Vec<(PathBuf, usize)> = vec![(base.clone(), 0)];
        let mut matches: Vec<PathBuf> = Vec::new();
        while budget > 0 {
            let Some((dir, depth)) = stack.pop() else {
                break;
            };
            if depth > CODEX_MAX_DEPTH {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut child_dirs = Vec::new();
            for entry in entries.flatten() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.file_type().is_dir() {
                    child_dirs.push(path);
                    continue;
                }
                if !meta.file_type().is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(&suffix) || name == plain {
                    if let Some(found) = contained_regular(&base, &path) {
                        matches.push(found);
                    }
                }
            }
            child_dirs.sort();
            for child in child_dirs.into_iter().rev() {
                stack.push((child, depth + 1));
            }
        }
        matches.sort();
        if let Some(found) = matches.pop() {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "12345678-1234-1234-1234-123456789abc";

    fn temp_home(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "tyller-usage-adapters-{}-{tag}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn claude_transcript_sample_is_parsed_and_key_stable() {
        let record = json!({
            "type": "assistant",
            "sessionId": SESSION,
            "timestamp": "2026-01-02T03:04:05.000Z",
            "uuid": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "requestId": "req_123",
            "message": {
                "id": "msg_abc",
                "model": "  claude-sonnet-4-5\u{0007}\n  ",
                "usage": {
                    "input_tokens": 120,
                    "output_tokens": 45,
                    "cache_read_input_tokens": 300,
                    "cache_creation_input_tokens": 20
                }
            }
        });
        let at = timestamp_ms("2026-01-02T03:04:05.000Z").unwrap();
        let (sample, quotas) = parse("claude", SESSION, &record);
        assert!(quotas.is_empty());
        let sample = sample.expect("sample");
        assert_eq!(sample.at, at);
        assert_eq!(sample.model, "claude-sonnet-4-5");
        assert_eq!(
            (sample.input, sample.output, sample.cache_read, sample.cache_write),
            (120, 45, 300, 20)
        );
        assert!(!sample.cumulative);
        assert_eq!(sample.cost_micros, None);
        assert!(!sample.key.is_empty());
        assert!(!sample.key.contains("msg_abc"));
        let (again, _) = parse("claude", SESSION, &record);
        assert_eq!(again.unwrap().key, sample.key);
        // Streaming rows with the same message id share a key.
        let mut streaming = record.clone();
        streaming["message"]["usage"]["output_tokens"] = json!(50);
        let (streamed, _) = parse("claude", SESSION, &streaming);
        assert_eq!(streamed.unwrap().key, sample.key);
    }

    #[test]
    fn claude_transcript_rejects_mismatch_non_assistant_and_empty_usage() {
        let mut record = json!({
            "type": "assistant",
            "sessionId": SESSION,
            "timestamp": "2026-01-02T03:04:05Z",
            "message": { "model": "claude-sonnet-4-5", "usage": { "input_tokens": 1 } }
        });
        assert!(parse("claude", "00000000-0000-0000-0000-000000000000", &record).0.is_none());
        record["sessionId"] = json!(SESSION);
        record["type"] = json!("user");
        assert!(parse("claude", SESSION, &record).0.is_none());
        record["type"] = json!("assistant");
        record["message"]["usage"] = json!({ "input_tokens": 0, "output_tokens": 0 });
        assert!(parse("claude", SESSION, &record).0.is_none());
        record["timestamp"] = json!("not-a-timestamp");
        assert!(parse("claude", SESSION, &record).0.is_none());
    }

    #[test]
    fn codex_token_count_yields_cumulative_sample_and_quotas() {
        let record = json!({
            "timestamp": "2026-01-02T03:04:05.000Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": 1000,
                        "cached_input_tokens": 400,
                        "output_tokens": 50,
                        "reasoning_output_tokens": 10,
                        "total_tokens": 1050
                    }
                },
                "rate_limits": {
                    "primary": { "used_percent": 12.5, "window_minutes": 300, "resets_at": 1767323045 },
                    "secondary": { "used_percent": 40, "window_minutes": 10080 }
                }
            }
        });
        let at = timestamp_ms("2026-01-02T03:04:05.000Z").unwrap();
        let (sample, quotas) = parse("codex", SESSION, &record);
        let sample = sample.expect("sample");
        assert_eq!(sample.at, at);
        assert_eq!((sample.input, sample.output, sample.cache_read, sample.cache_write), (600, 50, 400, 0));
        assert!(sample.cumulative);
        assert_eq!(sample.model, "");
        assert_eq!(sample.cost_micros, None);
        assert_eq!(quotas.len(), 2);
        assert_eq!(quotas[0].window_minutes, 300);
        assert_eq!(quotas[0].used_percent, 12.5);
        assert_eq!(quotas[0].resets_at, Some(1_767_323_045_000));
        assert_eq!(quotas[0].at, at);
        assert_eq!(quotas[1].window_minutes, 10080);
        assert_eq!(quotas[1].resets_at, None);
        let (again, _) = parse("codex", SESSION, &record);
        assert_eq!(again.unwrap().key, sample.key);
    }

    #[test]
    fn codex_session_meta_and_unknown_records_are_ignored() {
        let matching = json!({
            "type": "session_meta",
            "payload": { "id": SESSION, "model": "gpt-5" }
        });
        assert!(parse("codex", SESSION, &matching).0.is_none());
        assert!(parse("codex", SESSION, &matching).1.is_empty());
        let mismatch = json!({ "type": "session_meta", "payload": { "id": "other" } });
        assert!(parse("codex", SESSION, &mismatch).0.is_none());
        let other = json!({ "type": "event_msg", "payload": { "type": "task_complete" } });
        assert!(parse("codex", SESSION, &other).0.is_none());
        let explicit = json!({
            "timestamp": "2026-01-02T03:04:05Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "session_id": "00000000-0000-0000-0000-000000000000",
                "info": { "total_token_usage": { "input_tokens": 10, "output_tokens": 1 } }
            }
        });
        assert!(parse("codex", SESSION, &explicit).0.is_none());
        assert!(parse("codex", SESSION, &explicit).1.is_empty());
    }

    #[test]
    fn codex_quota_sanitizes_bounds_and_skips_invalid_slots() {
        let record = json!({
            "timestamp": "2026-01-02T03:04:05Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": { "total_token_usage": { "input_tokens": 5, "cached_input_tokens": 9, "output_tokens": 0 } },
                "rate_limits": {
                    "primary": { "used_percent": 140.0, "window_minutes": 300, "resets_at": "2026-01-03T00:00:00Z" },
                    "secondary": { "used_percent": -3.0 }
                }
            }
        });
        let (sample, quotas) = parse("codex", SESSION, &record);
        let sample = sample.expect("sample");
        assert_eq!((sample.input, sample.cache_read), (0, 5));
        assert_eq!(quotas.len(), 1);
        assert_eq!(quotas[0].used_percent, 100.0);
        assert_eq!(quotas[0].resets_at, timestamp_ms("2026-01-03T00:00:00Z"));
    }

    #[test]
    fn discover_rejects_untrusted_sessions() {
        let home = temp_home("untrusted");
        let root = home.join("work").join("proj");
        fs::create_dir_all(&root).unwrap();
        for session in ["../secret", "abc", "", "12345678-1234-1234-1234-123456789abc/.."] {
            assert_eq!(discover("claude", &home, &root, session), None);
            assert_eq!(discover("codex", &home, &root, session), None);
        }
        fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn discover_claude_finds_exact_project_session() {
        let home = temp_home("claude");
        let root = home.join("work").join("proj");
        let encoded = claude_project_dir_name(&root);
        let project = home.join(".claude").join("projects").join(&encoded);
        fs::create_dir_all(&project).unwrap();
        let file = project.join(format!("{SESSION}.jsonl"));
        fs::write(&file, b"{}\n").unwrap();
        let found = discover("claude", &home, &root, SESSION).expect("found");
        assert_eq!(found, fs::canonicalize(&file).unwrap());
        fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn discover_codex_finds_dated_rollout() {
        let home = temp_home("codex");
        let root = home.join("work");
        let base = home.join(".codex").join("sessions");
        let dir = base.join("2026").join("01").join("02");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl"));
        fs::write(&file, b"{}\n").unwrap();
        let found = discover("codex", &home, &root, SESSION).expect("found");
        assert_eq!(found, fs::canonicalize(&file).unwrap());
        fs::remove_dir_all(&home).ok();
    }

    #[cfg(unix)]
    #[test]
    fn discover_rejects_symlinks_and_out_of_tree_paths() {
        use std::os::unix::fs::symlink;

        let home = temp_home("symlink");
        let outside = temp_home("outside");
        let root = home.join("work").join("proj");
        fs::create_dir_all(&root).unwrap();
        let outside_file = outside.join(format!("{SESSION}.jsonl"));
        fs::write(&outside_file, b"{}\n").unwrap();

        let encoded = claude_project_dir_name(&root);
        let project = home.join(".claude").join("projects").join(&encoded);
        fs::create_dir_all(&project).unwrap();
        symlink(&outside_file, project.join(format!("{SESSION}.jsonl"))).unwrap();
        assert_eq!(discover("claude", &home, &root, SESSION), None);

        let codex_dir = home.join(".codex").join("sessions").join("2026").join("01").join("02");
        fs::create_dir_all(&codex_dir).unwrap();
        symlink(
            &outside_file,
            codex_dir.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl")),
        )
        .unwrap();
        assert_eq!(discover("codex", &home, &root, SESSION), None);

        let link_dir = home.join(".codex").join("archived_sessions");
        symlink(&outside, &link_dir).unwrap();
        assert_eq!(discover("codex", &home, &root, SESSION), None);

        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn claude_and_codex_explicit_cost_fields_are_validated() {
        let base = json!({
            "type": "assistant",
            "sessionId": SESSION,
            "timestamp": "2026-01-02T03:04:05Z",
            "message": {
                "id": "msg_cost",
                "model": "claude-sonnet-4-5",
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 2,
                    "cache_read_input_tokens": 3,
                    "cache_creation_input_tokens": 4
                }
            }
        });
        let mut record = base.clone();
        record["costUSD"] = json!(0.012345);
        assert_eq!(parse("claude", SESSION, &record).0.unwrap().cost_micros, Some(12345));
        let mut record = base.clone();
        record["cost_usd"] = json!(0.5);
        assert_eq!(parse("claude", SESSION, &record).0.unwrap().cost_micros, Some(500_000));
        let mut record = base.clone();
        record["cost_usd"] = json!(0);
        assert_eq!(parse("claude", SESSION, &record).0.unwrap().cost_micros, Some(0));
        let mut record = base.clone();
        record["message"]["usage"]["costUSD"] = json!(0.001);
        assert_eq!(parse("claude", SESSION, &record).0.unwrap().cost_micros, Some(1000));
        for bad in [
            json!("0.5"),
            json!(-0.5),
            json!(true),
            json!([1]),
            json!(1_000_001.0),
            json!(u64::MAX),
        ] {
            let mut record = base.clone();
            record["costUSD"] = bad.clone();
            assert_eq!(parse("claude", SESSION, &record).0.unwrap().cost_micros, None, "{bad}");
        }
        let mut record = base.clone();
        record["message"]["content"] = json!([{ "type": "text", "text": "costUSD 9.99" }]);
        assert_eq!(parse("claude", SESSION, &record).0.unwrap().cost_micros, None);
        assert_eq!(usd_to_micros(f64::NAN), None);
        assert_eq!(usd_to_micros(f64::INFINITY), None);
        assert_eq!(usd_to_micros(f64::NEG_INFINITY), None);
        assert_eq!(usd_micros(&Value::from(f64::NAN)), None);
        assert_eq!(usd_micros(&json!(-0.000001)), None);
        assert_eq!(usd_micros(&json!(1_000_000.0)), Some(1_000_000_000_000));
        assert_eq!(usd_micros(&json!(1_000_000.1)), None);

        let codex = json!({
            "timestamp": "2026-01-02T03:04:05Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "cost_usd": 0.0025,
                "info": {
                    "total_token_usage": {
                        "input_tokens": 10,
                        "cached_input_tokens": 4,
                        "output_tokens": 2
                    }
                }
            }
        });
        let (sample, quotas) = parse("codex", SESSION, &codex);
        assert!(quotas.is_empty());
        let sample = sample.unwrap();
        assert_eq!(sample.cost_micros, Some(2500));
        assert_eq!((sample.input, sample.cache_read), (6, 4));
    }

    #[test]
    fn cache_tokens_are_counted_and_invalid_counts_ignored() {
        let record = json!({
            "type": "assistant",
            "sessionId": SESSION,
            "timestamp": "2026-01-02T03:04:05Z",
            "message": {
                "id": "msg_cache",
                "model": "claude-sonnet-4-5",
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 7,
                    "cache_read_input_tokens": 500,
                    "cache_creation_input_tokens": 60
                }
            }
        });
        let (sample, _) = parse("claude", SESSION, &record);
        let sample = sample.unwrap();
        assert_eq!(
            (sample.input, sample.output, sample.cache_read, sample.cache_write),
            (10, 7, 500, 60)
        );

        let bad = json!({
            "type": "assistant",
            "sessionId": SESSION,
            "timestamp": "2026-01-02T03:04:05Z",
            "message": {
                "id": "msg_bad",
                "model": "m",
                "usage": {
                    "input_tokens": -5,
                    "output_tokens": 7,
                    "cache_read_input_tokens": 1e30,
                    "cache_creation_input_tokens": "60"
                }
            }
        });
        let (sample, _) = parse("claude", SESSION, &bad);
        let sample = sample.unwrap();
        assert_eq!(
            (sample.input, sample.output, sample.cache_read, sample.cache_write),
            (0, 7, 0, 0)
        );

        let empty = json!({
            "type": "assistant",
            "sessionId": SESSION,
            "timestamp": "2026-01-02T03:04:05Z",
            "message": {
                "id": "msg_empty",
                "model": "m",
                "usage": {
                    "input_tokens": -5,
                    "output_tokens": 0,
                    "cache_read_input_tokens": 1e30
                }
            }
        });
        assert!(parse("claude", SESSION, &empty).0.is_none());
    }

    #[test]
    fn session_ids_match_case_insensitively_without_cross_session() {
        let upper = SESSION.to_uppercase();
        let claude = json!({
            "type": "assistant",
            "sessionId": format!("  {} ", upper),
            "timestamp": "2026-01-02T03:04:05Z",
            "message": { "id": "msg_case", "model": "m", "usage": { "input_tokens": 3 } }
        });
        assert!(parse("claude", SESSION, &claude).0.is_some());
        let codex = json!({
            "timestamp": "2026-01-02T03:04:05Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "session_id": upper,
                "info": { "total_token_usage": { "input_tokens": 3 } }
            }
        });
        assert!(parse("codex", SESSION, &codex).0.is_some());
        let other = json!({
            "timestamp": "2026-01-02T03:04:05Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "session_id": "11111111-1111-1111-1111-111111111111",
                "info": { "total_token_usage": { "input_tokens": 3 } }
            }
        });
        assert!(parse("codex", SESSION, &other).0.is_none());
    }

    #[test]
    fn discover_claude_maps_root_and_bounds_project_scan() {
        let home = temp_home("clauderoot");
        let root = home.join("work").join("proj");
        fs::create_dir_all(&root).unwrap();
        let projects = home.join(".claude").join("projects");

        let other_dir = projects.join("-unrelated-project");
        fs::create_dir_all(&other_dir).unwrap();
        fs::write(other_dir.join(format!("{SESSION}.jsonl")), b"{}\n").unwrap();
        assert_eq!(discover("claude", &home, &root, SESSION), None);

        let sub_root = root.join("sub");
        fs::create_dir_all(&sub_root).unwrap();
        let sub_dir = projects.join(claude_project_dir_name(&sub_root));
        fs::create_dir_all(&sub_dir).unwrap();
        let sub_file = sub_dir.join(format!("{SESSION}.jsonl"));
        fs::write(&sub_file, b"{}\n").unwrap();
        assert_eq!(
            discover("claude", &home, &root, SESSION),
            Some(fs::canonicalize(&sub_file).unwrap())
        );

        fs::remove_dir_all(&home).ok();
    }

    #[cfg(unix)]
    #[test]
    fn discover_claude_maps_symlinked_root_to_canonical_dir() {
        use std::os::unix::fs::symlink;

        // Canonical: the temporary folder of macOS is itself behind a symlink.
        let home = fs::canonicalize(temp_home("claudecanon")).unwrap();
        let real = home.join("real").join("proj");
        fs::create_dir_all(&real).unwrap();
        let link_root = home.join("link-proj");
        symlink(&real, &link_root).unwrap();
        let project = home
            .join(".claude")
            .join("projects")
            .join(claude_project_dir_name(&real));
        fs::create_dir_all(&project).unwrap();
        let file = project.join(format!("{SESSION}.jsonl"));
        fs::write(&file, b"{}\n").unwrap();
        let found = discover("claude", &home, &link_root, SESSION).expect("found");
        assert_eq!(found, fs::canonicalize(&file).unwrap());
        fs::remove_dir_all(&home).ok();
    }

    #[cfg(unix)]
    #[test]
    fn discover_rejects_symlinked_parent_boundaries() {
        use std::os::unix::fs::symlink;

        let outside = temp_home("parentoutside");
        let outside_projects = outside.join("projects");

        let home = temp_home("parentclaude");
        let root = home.join("work").join("proj");
        fs::create_dir_all(&root).unwrap();
        let encoded = claude_project_dir_name(&root);
        let outside_project = outside_projects.join(&encoded);
        fs::create_dir_all(&outside_project).unwrap();
        fs::write(outside_project.join(format!("{SESSION}.jsonl")), b"{}\n").unwrap();
        symlink(&outside, home.join(".claude")).unwrap();
        assert_eq!(discover("claude", &home, &root, SESSION), None);

        let home2 = temp_home("parentclaude2");
        let root2 = home2.join("work").join("proj");
        fs::create_dir_all(&root2).unwrap();
        let projects2 = home2.join(".claude").join("projects");
        fs::create_dir_all(&projects2).unwrap();
        symlink(&outside_project, projects2.join(claude_project_dir_name(&root2))).unwrap();
        assert_eq!(discover("claude", &home2, &root2, SESSION), None);

        let home3 = temp_home("parentcodex");
        let root3 = home3.join("work");
        fs::create_dir_all(&root3).unwrap();
        let outside_codex = outside.join("codex");
        let dated = outside_codex
            .join("sessions")
            .join("2026")
            .join("01")
            .join("02");
        fs::create_dir_all(&dated).unwrap();
        fs::write(
            dated.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl")),
            b"{}\n",
        )
        .unwrap();
        symlink(&outside_codex, home3.join(".codex")).unwrap();
        assert_eq!(discover("codex", &home3, &root3, SESSION), None);

        let home4 = temp_home("parentcodex2");
        let root4 = home4.join("work");
        fs::create_dir_all(&root4).unwrap();
        let sessions = home4.join(".codex").join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        symlink(outside_codex.join("sessions").join("2026"), sessions.join("2026")).unwrap();
        assert_eq!(discover("codex", &home4, &root4, SESSION), None);

        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&home2).ok();
        fs::remove_dir_all(&home3).ok();
        fs::remove_dir_all(&home4).ok();
        fs::remove_dir_all(&outside).ok();
    }

    fn uuid_v7_session(ms: u64) -> String {
        format!(
            "{:08x}-{:04x}-7000-8000-{:012x}",
            ms >> 16,
            ms & 0xffff,
            0
        )
    }

    #[test]
    fn discover_codex_prefers_uuid_v7_date_and_falls_back_to_archives() {
        let ms = timestamp_ms("2026-03-04T05:06:07Z").unwrap();
        let session = uuid_v7_session(ms);
        assert_eq!(uuid_v7_day(&session), Some((2026, 3, 4)));
        assert_eq!(uuid_v7_day(SESSION), None);

        let home = temp_home("codexv7");
        let root = home.join("work");
        fs::create_dir_all(&root).unwrap();
        let dir = home
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("03")
            .join("04");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("rollout-2026-03-04T05-06-07-{session}.jsonl"));
        fs::write(&file, b"{}\n").unwrap();
        assert_eq!(
            discover("codex", &home, &root, &session),
            Some(fs::canonicalize(&file).unwrap())
        );

        let home2 = temp_home("codexv7fallback");
        let root2 = home2.join("work");
        fs::create_dir_all(&root2).unwrap();
        let wrong = home2
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("01")
            .join("02");
        fs::create_dir_all(&wrong).unwrap();
        let wrong_file = wrong.join(format!("rollout-2026-01-02T03-04-05-{session}.jsonl"));
        fs::write(&wrong_file, b"{}\n").unwrap();
        assert_eq!(
            discover("codex", &home2, &root2, &session),
            Some(fs::canonicalize(&wrong_file).unwrap())
        );

        let home3 = temp_home("codexarchive");
        let root3 = home3.join("work");
        fs::create_dir_all(&root3).unwrap();
        let archive = home3.join(".codex").join("archived_sessions");
        fs::create_dir_all(&archive).unwrap();
        let archived = archive.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl"));
        fs::write(&archived, b"{}\n").unwrap();
        assert_eq!(
            discover("codex", &home3, &root3, SESSION),
            Some(fs::canonicalize(&archived).unwrap())
        );

        fs::remove_dir_all(&home).ok();
        fs::remove_dir_all(&home2).ok();
        fs::remove_dir_all(&home3).ok();
    }
}

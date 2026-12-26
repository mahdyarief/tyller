//! Structured usage adapters for Claude Code transcripts and Codex rollouts.
//!
//! Parsing only reads an already-decoded JSON value; discovery only inspects
//! directory entries and never opens session files.

#[cfg(test)]
use std::path::PathBuf;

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
    let split = match (
        written("ephemeral_5m_input_tokens"),
        written("ephemeral_1h_input_tokens"),
    ) {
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
                last: payload_info
                    .and_then(|i| i.get("last_token_usage"))
                    .map(codex_tokens),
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
    [
        raw_input - read - write,
        count("output_tokens"),
        read,
        write,
    ]
}

/// The model a Codex record names for the `token_count` events after it, which
/// carry none. `token_usage_record` repeats their tokens, so only its model is used.
pub(super) fn codex_context_model(session: &str, value: &Value) -> Option<String> {
    let payload = value.get("payload")?;
    let is = |kind: &str| {
        [value, payload]
            .iter()
            .any(|v| v.get("type").and_then(Value::as_str) == Some(kind))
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

mod discovery;

#[cfg(test)]
use discovery::{claude_project_dir_name, uuid_v7_day};
pub(super) use discovery::{discover, find_sessions, subagent_logs};

#[cfg(test)]
mod tests;

use super::super::agents::{AGY_FOLDER, AGY_LOGIN_IN_FOLDER};
use super::super::inventory;
use super::*;

// ---------------------------------------------------------------------------
// agy

fn parse_version_parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .split('.')
        .map_while(|part| part.parse::<u64>().ok())
        .collect()
}

pub(super) fn version_at_least(version: &str, minimum: &str) -> bool {
    let found = parse_version_parts(version);
    let needed = parse_version_parts(minimum);
    if found.is_empty() || needed.is_empty() {
        return false;
    }
    for index in 0..found.len().max(needed.len()) {
        let left = found.get(index).copied().unwrap_or(0);
        let right = needed.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    true
}

pub(super) fn agy_usage_args(version: &str) -> Option<&'static [&'static str]> {
    if !version_at_least(version, AGY_MIN_SUBCOMMAND_VERSION) {
        return None;
    }
    Some(&["usage", "--output-format", "json"])
}

fn agy_env(deps: &Deps) -> Vec<(&str, &str)> {
    let mut env: Vec<(&str, &str)> = vec![
        ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
        ("NO_UPDATE_NOTIFIER", "1"),
    ];
    if deps.folder.is_some() {
        env.push(AGY_LOGIN_IN_FOLDER);
    }
    for (key, value) in &deps.proxy_env {
        env.push((key.as_str(), value.as_str()));
    }
    env
}

pub(in crate::modules::agent_usage) fn fetch_agy(deps: &Deps, now: u64) -> Stored {
    let dirs = deps.dirs();
    let Some(path) = inventory::find_tool("agy", &dirs, deps.home.as_deref()) else {
        return failure(AGY_FAILED, now);
    };
    let (code, stdout, stderr) = match inventory::run_command(
        &path,
        &dirs,
        &["--version"],
        deps.agy_version_timeout,
        1024,
        &[],
    ) {
        Ok(result) => result,
        Err(inventory::RunError::Spawn) => return failure(AGY_CANNOT_START, now),
        Err(inventory::RunError::Timeout) => return failure(AGY_TIMEOUT_NOTE, now),
    };
    if code != 0 {
        return failure(AGY_UPDATE, now);
    }
    let version_text = if stdout.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    let Some(version) = inventory::parse_version(&version_text) else {
        return failure(AGY_UPDATE, now);
    };
    let Some(args) = agy_usage_args(&version) else {
        return failure(AGY_UPDATE, now);
    };
    let env = agy_env(deps);
    let folder = deps.folder.as_deref().map(Path::to_str);
    let folder = match folder {
        Some(None) => return failure(AGY_FAILED, now),
        Some(Some(folder)) => Some(format!("{AGY_FOLDER}={folder}")),
        None => None,
    };
    let args: Vec<&str> = folder
        .as_deref()
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    // No shutdown hook is available to this module when Tyller exits; agy keeps
    // the same outer limit as before (killed with its group at this deadline).
    let (_, stdout, stderr) =
        match inventory::run_command(&path, &dirs, &args, deps.agy_timeout, MAX_AGY_OUTPUT, &env) {
            Ok(result) => result,
            Err(inventory::RunError::Spawn) => return failure(AGY_CANNOT_START, now),
            Err(inventory::RunError::Timeout) => return failure(AGY_TIMEOUT_NOTE, now),
        };
    let Some(windows) = parse_agy_stdout(&stdout, now) else {
        // Its own words; they are not shown.
        if [&stdout, &stderr]
            .iter()
            .any(|text| text.contains("Please sign in"))
        {
            return failure(AGY_SIGNED_OUT, now);
        }
        return failure(AGY_FAILED, now);
    };
    if windows.is_empty() {
        return failure("agy reported no quota.", now);
    }
    stored_windows(windows, now)
}

pub(super) fn parse_agy_stdout(stdout: &str, at: u64) -> Option<Vec<Window>> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(windows) = map_agy_envelope(&value, at) {
            return Some(windows);
        }
    }
    None
}

const AGY_KNOWN_BUCKETS: [(&str, &str); 4] = [
    ("gemini-weekly", "Gemini weekly"),
    ("gemini-5h", "Gemini 5-hour"),
    ("3p-weekly", "Partner weekly"),
    ("3p-5h", "Partner 5-hour"),
];

fn agy_known_label(id: &str, name: &str) -> Option<&'static str> {
    let id = id.trim().to_ascii_lowercase();
    let name: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch == ' ' || ch == '_' { '-' } else { ch })
        .collect();
    AGY_KNOWN_BUCKETS
        .iter()
        .find(|(key, _)| id == *key || name == *key)
        .map(|(_, label)| *label)
}

pub(in crate::modules::agent_usage) fn is_direction_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069
    )
}

fn clean_label(text: &str) -> String {
    let mut out = String::new();
    let mut spaced = false;
    for ch in text.chars() {
        if ch.is_control() || is_direction_char(ch) {
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() && !spaced {
                out.push(' ');
                spaced = true;
            }
            continue;
        }
        if out.chars().count() >= MAX_LABEL_CHARS {
            break;
        }
        out.push(ch);
        spaced = false;
    }
    out.trim_end().to_string()
}

pub(super) fn map_agy_envelope(value: &Value, at: u64) -> Option<Vec<Window>> {
    if value.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return None;
    }
    let command = value.get("command")?.as_object()?;
    if command.get("name").and_then(Value::as_str) != Some("usage") {
        return None;
    }
    let data = command.get("data")?.as_object()?;
    let groups = data.get("groups")?.as_array()?;
    let mut windows = Vec::new();
    for group in groups {
        let Some(group) = group.as_object() else {
            continue;
        };
        let group_name = group
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        let enabled: Vec<&Value> = buckets
            .iter()
            .filter(|bucket| bucket.get("disabled").and_then(Value::as_bool) != Some(true))
            .collect();
        for bucket in enabled.iter() {
            let fraction = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite());
            let Some(fraction) = fraction else {
                continue;
            };
            let window = match bucket.get("window").and_then(Value::as_str) {
                Some("5h") => 300,
                Some("weekly") => 10080,
                _ => continue,
            };
            let percent = ((1.0 - fraction) * 100.0).round().clamp(0.0, 100.0);
            let resets_at = bucket.get("reset_time").and_then(parse_resets_at);
            let bucket_name = bucket
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let bucket_id = bucket.get("id").and_then(Value::as_str).unwrap_or("");
            let label = if let Some(known) = agy_known_label(bucket_id, bucket_name) {
                Some(known.to_string())
            } else {
                let raw_label =
                    if enabled.len() > 1 && !bucket_name.is_empty() && !group_name.is_empty() {
                        format!("{group_name} · {bucket_name}")
                    } else if !group_name.is_empty() {
                        group_name.to_string()
                    } else {
                        bucket_name.to_string()
                    };
                let cleaned = clean_label(&raw_label);
                (!cleaned.is_empty()).then_some(cleaned)
            };
            windows.push(Window {
                window_minutes: window,
                used_percent: percent,
                resets_at,
                at,
                label,
            });
            if windows.len() >= MAX_WINDOWS {
                return Some(windows);
            }
        }
    }
    Some(windows)
}

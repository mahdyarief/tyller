//! Only offer bounded identifiers explicitly advertised by the peer.
#[cfg(unix)]
use serde_json::Value;

#[cfg(unix)]
pub(super) const REFUSED: &str = "effort_refused";
pub(super) const RESET: &str = "effort_reset";

#[cfg(unix)]
pub(super) fn levels<'a>(
    values: impl Iterator<Item = &'a str>,
    default: &Value,
) -> (Vec<String>, Option<String>) {
    let mut levels = Vec::new();
    for value in values.take(64) {
        if (1..=48).contains(&value.len())
            && value.as_bytes()[0].is_ascii_alphanumeric()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
            && !matches!(value.to_ascii_lowercase().as_str(), "default" | "ultracode")
            && !levels.iter().any(|v| v == value)
        {
            levels.push(value.to_owned());
        }
    }
    let default = levels.iter().find(|v| default == v.as_str()).cloned();
    (levels, default)
}

#[cfg(unix)]
pub(super) fn model(row: &Value, codex: bool) -> (Vec<String>, Option<String>) {
    if codex {
        levels(
            row["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["reasoningEffort"].as_str()),
            &row["defaultReasoningEffort"],
        )
    } else if row["supportsEffort"] == true {
        levels(
            row["supportedEffortLevels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
            &row["defaultEffort"],
        )
    } else {
        Default::default()
    }
}

#[cfg(unix)]
pub(super) fn rejected(v: &Value) -> bool {
    [
        &v["message"],
        &v["result"],
        &v["error"],
        &v["error"]["message"],
        &v["error"]["type"],
        &v["codexErrorInfo"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .any(|s| {
        let message = s.to_ascii_lowercase();
        message.contains("effort")
            && [
                "invalid",
                "unsupported",
                "not supported",
                "does not support",
                "unknown",
                "unavailable",
                "not allowed",
            ]
            .iter()
            .any(|word| message.contains(word))
    })
}

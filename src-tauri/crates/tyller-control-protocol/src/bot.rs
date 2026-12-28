//! Private bridge socket frames. Never routed through public.call.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};

pub const READS: &[&str] = &["task_list", "agent_list", "agent_status"];
pub const DIRECT: &[&str] = &["file_read", "file_write", "recipe_run"];
pub const MEMORY: &[&str] = &[
    "memory_list",
    "memory_read",
    "memory_remember",
    "memory_update",
    "memory_forget",
    "memory_write",
];
pub const MINDMAP: &str = "mindmap_create";
pub const TOOLS: &[&str] = &[
    MINDMAP,
    "memory_list",
    "memory_read",
    "memory_remember",
    "memory_update",
    "memory_forget",
    "memory_write",
    "task_list",
    "agent_list",
    "agent_status",
    "task_create",
    "task_update",
    "agent_spawn",
    "agent_assign",
    "task_send",
    "file_read",
    "file_write",
    "recipe_run",
];
pub const MODE: &str = "TYLLER_PRIVATE_MCP";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub name: String,
    pub arguments: Value,
}

pub fn send(writer: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut frame = serde_json::to_vec(value).map_err(|_| io::ErrorKind::InvalidData)?;
    frame.push(b'\n');
    if frame.len() > crate::MAX_MESSAGE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writer.write_all(&frame)?;
    writer.flush()
}

pub fn receive<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<T> {
    let mut frame = Vec::new();
    reader
        .take(crate::MAX_MESSAGE_BYTES as u64)
        .read_until(b'\n', &mut frame)?;
    if frame.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&frame).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// Extensions belong to the private Coordinator bridge only.
pub fn validate_task(op: &str, mut args: Value) -> Result<Value, String> {
    use crate::public::agents::{forbidden, validate};
    if !matches!(op, "task_create" | "task_update") {
        return validate(op, args);
    }
    let bad = "invalid_params: invalid owner question or parent task";
    let Some(map) = args.as_object_mut() else {
        return Err(bad.into());
    };
    let mut extra = serde_json::Map::new();
    if op == "task_create" {
        if let Some(parent) = map.remove("parentTask") {
            if map.contains_key("name") || !matches!(parent.as_u64(), Some(1..=4294967295)) {
                return Err(bad.into());
            }
            extra.insert("parentTask".into(), parent);
        }
    } else if let Some(question) = map.remove("question") {
        let valid = |v: &Value, n| {
            v.as_str().is_some_and(|s| {
                !s.trim().is_empty() && s.chars().count() <= n && !s.chars().any(forbidden)
            })
        };
        if !valid(&question, 140)
            || map.get("status").and_then(Value::as_str) != Some("needs_you")
            || !map.get("note").is_some_and(|v| valid(v, 240))
        {
            return Err(bad.into());
        }
        extra.insert("question".into(), question);
        if let Some(choices) = map.remove("choices") {
            let items = choices.as_array().ok_or(bad)?;
            if items.len() > 4
                || items
                    .iter()
                    .enumerate()
                    .any(|(i, v)| !valid(v, 80) || items[..i].contains(v))
            {
                return Err(bad.into());
            }
            if let Some(rec) = map.remove("recommended") {
                if !items.contains(&rec) {
                    return Err(bad.into());
                }
                extra.insert("recommended".into(), rec);
            }
            extra.insert("choices".into(), choices);
        }
    }
    let mut result = validate(op, args)?;
    result.as_object_mut().ok_or(bad)?.extend(extra);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_question_is_private_bounded_and_recommended_by_label() {
        use serde_json::json;
        let mut args = json!({"task":1,"revision":1,"status":"needs_you","note":"Pick","question":"Which?","choices":["A","B"],"recommended":"A"});
        assert!(validate_task("task_update", args.clone()).is_ok());
        assert!(crate::public::agents::validate("task_update", args.clone()).is_err());
        for (field, value) in [
            ("question", json!("x".repeat(141))),
            ("question", json!("a\nb")),
            ("choices", json!(["A", "B", "C", "D", "E"])),
            ("recommended", json!("Z")),
            ("status", json!("done")),
        ] {
            let mut bad = args.clone();
            bad[field] = value;
            assert!(validate_task("task_update", bad).is_err());
        }
        args.as_object_mut().unwrap().remove("recommended");
        args["choices"] = json!([]);
        assert!(validate_task("task_update", args).is_ok());
    }
    #[test]
    fn reject_claims_and_truncated_frames() {
        for mut input in [
            br#"{"name":"task_list","arguments":{}}"#.as_slice(),
            b"{\"name\":\"task_list\",\"arguments\":{},\"owner\":1}\n",
        ] {
            assert!(receive::<Call>(&mut input).is_err());
        }
        let mut buf = Vec::new();
        assert!(send(&mut buf, &"a".repeat(crate::MAX_MESSAGE_BYTES)).is_err());
        assert!(buf.is_empty());
    }
}

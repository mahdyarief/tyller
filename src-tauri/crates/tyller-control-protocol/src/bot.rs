//! Private bridge socket frames. Never routed through public.call.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};

pub mod flow;
pub mod questions;
pub mod waits;
pub const TASK_WAIT: &str = "task_wait";

/// Calls with fields that only the chat Coordinator has.
pub const CHECKED: [&str; 7] = [
    TASK_WAIT,
    REQUEST_STATUS,
    "task_create",
    "task_update",
    "ask_owner",
    "agent_spawn",
    "agent_assign",
];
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
pub const REQUEST_STATUS: &str = "request_status";
pub const REQUEST_OPERATIONS: [&str; 6] = [
    "agent_spawn",
    "agent_assign",
    "task_create",
    "task_send",
    "task_update",
    "ask_owner",
];
pub const HISTORY: &str = "history_read";
pub const MINDMAP: &str = "mindmap_create";
pub const GUIDE: &str = "coordinator_guide";
pub const GUIDES: [&str; 5] = ["tasks", "workers", "decisions", "evidence", "notes"];
pub const TOOLS: &[&str] = &[
    MINDMAP,
    TASK_WAIT,
    REQUEST_STATUS,
    HISTORY,
    GUIDE,
    "memory_list",
    "memory_read",
    "memory_remember",
    "memory_update",
    "memory_forget",
    "memory_write",
    "task_list",
    "agent_list",
    "agent_status",
    "ask_owner",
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

fn reason(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.trim().is_empty()
            && s.chars().count() <= 140
            && !s.chars().any(crate::public::agents::forbidden)
    })
}

const TEXTS: [(&str, usize); 9] = [
    ("context", 240),
    ("question", 140),
    ("choices", 80),
    ("title", 80),
    ("note", 240),
    ("doneMeans", 240),
    ("nextSteps", 80),
    ("why", 240),
    ("remindWhy", 140),
];

/// Names the one text that is too long, so a retry can shorten only that.
fn fits(args: &Value) -> Result<(), String> {
    for (name, max) in TEXTS {
        let texts = match &args[name] {
            Value::Array(items) => items.as_slice(),
            one => std::slice::from_ref(one),
        };
        let long = texts.iter().filter_map(Value::as_str);
        let long = long.map(|s| s.chars().count()).find(|n| *n > max);
        if let Some(n) = long {
            return Err(format!(
                "invalid_params: {name} has {n} characters, the limit is {max}. Shorten only {name} and send the rest unchanged"
            ));
        }
    }
    Ok(())
}

/// The two operations with host-derived keys use their original inputs.
/// Accept no caller-supplied identity, location, grant or activation.
fn status_query(mut args: Value) -> Result<Value, String> {
    let bad = "invalid_params: supply operation and its requestId, or original arguments for task_update and ask_owner";
    let map = args.as_object_mut().filter(|m| m.len() == 2).ok_or(bad)?;
    let op = map
        .get("operation")
        .and_then(Value::as_str)
        .filter(|s| REQUEST_OPERATIONS.contains(s))
        .ok_or(bad)?;
    if matches!(op, "task_update" | "ask_owner") {
        let input = map.get("arguments").ok_or(bad)?.clone();
        let clean = validate_task(op, input)?;
        map.insert("arguments".into(), clean);
    } else {
        let id = map.get("requestId").and_then(Value::as_str).ok_or(bad)?;
        if id.trim().is_empty()
            || id.chars().count() > 128
            || id.chars().any(crate::public::agents::forbidden)
        {
            return Err(bad.into());
        }
    }
    Ok(args)
}

/// Extensions belong to the private Coordinator bridge only.
pub fn validate_task(op: &str, mut args: Value) -> Result<Value, String> {
    if op == TASK_WAIT {
        return waits::parse(&args).map(|_| args);
    }
    if op == REQUEST_STATUS {
        return status_query(args);
    }
    let flow = flow::take(op, &mut args)?;
    if flow.is_empty() {
        return validate_rest(op, args);
    }
    // Alone they are a change too, which the shared rules cannot know.
    let alone = op == "task_update" && args.as_object().is_some_and(|map| map.len() == 2);
    if alone {
        args["status"] = "planned".into();
    }
    let mut result = validate_rest(op, args)?;
    let map = result.as_object_mut().ok_or("invalid_params")?;
    if alone {
        map.remove("status");
    }
    map.extend(flow);
    Ok(result)
}

fn validate_rest(op: &str, mut args: Value) -> Result<Value, String> {
    use crate::public::agents::{forbidden, validate};
    if matches!(op, "ask_owner" | "task_create" | "task_update") {
        fits(&args)?;
    }
    if op == "ask_owner" {
        // Reuse the exact question rules. The host resolves the revision under
        // the task lock, and derives the receipt key, never the caller.
        let mut update = args.clone();
        let map = update.as_object_mut().ok_or("invalid_params")?;
        if let Some(rows) = map.remove("questions") {
            if map.contains_key("choices") || map.contains_key("recommended") {
                return Err("invalid_params: put choices and recommended on each question".into());
            }
            questions::parse(&rows)?;
        }
        if map.keys().any(|key| {
            !matches!(
                key.as_str(),
                "context" | "question" | "choices" | "recommended" | "task" | "title" | "doneMeans"
            )
        }) || !map.contains_key("question")
        {
            return Err("invalid_params".into());
        }
        if map.contains_key("task") && (map.contains_key("title") || map.contains_key("doneMeans"))
        {
            return Err("invalid_params: with task, leave out title and doneMeans".into());
        }
        let context = map.remove("context").ok_or("invalid_params")?;
        map.insert("note".into(), context);
        map.insert("status".into(), "needs_you".into());
        map.entry("task").or_insert(1.into());
        map.insert("revision".into(), 1.into());
        validate_task("task_update", update)?;
        return Ok(args);
    }
    if !matches!(op, "task_create" | "task_update") {
        return validate(op, args);
    }
    let bad = "invalid_params: invalid owner question or parent task";
    let Some(map) = args.as_object_mut() else {
        return Err(bad.into());
    };
    if let Some(minutes) = (op == "task_update")
        .then(|| map.remove("remindIn"))
        .flatten()
    {
        let why = map.remove("remindWhy");
        let status = map.get("status").and_then(Value::as_str);
        let valid = match (minutes.as_u64(), &why) {
            (Some(0), None) => true,
            (Some(5..=129_600), Some(why)) => {
                !matches!(status, Some("done" | "canceled")) && reason(why)
            }
            _ => false,
        };
        if !valid {
            return Err("invalid_params: remindIn is 5 to 129600 minutes with remindWhy of at most 140 characters on an open task, or 0 alone to cancel".into());
        }
        let mut result = validate_task(op, args)?;
        let map = result.as_object_mut().ok_or(bad)?;
        map.insert("remindIn".into(), minutes);
        map.extend(why.map(|why| ("remindWhy".into(), why)));
        return Ok(result);
    }
    let mut extra = serde_json::Map::new();
    let valid = |v: &Value, n| {
        v.as_str().is_some_and(|s| {
            !s.trim().is_empty() && s.chars().count() <= n && !s.chars().any(forbidden)
        })
    };
    let labels = |list: &Value, n| {
        list.as_array().is_some_and(|items| {
            items.len() <= n
                && items
                    .iter()
                    .enumerate()
                    .all(|(i, v)| valid(v, 80) && !items[..i].contains(v))
        })
    };
    if op == "task_create" {
        if let Some(parent) = map.remove("parentTask") {
            if map.contains_key("name") || !matches!(parent.as_u64(), Some(1..=4294967295)) {
                return Err(bad.into());
            }
            extra.insert("parentTask".into(), parent);
        }
    } else {
        let done = map.get("status").and_then(Value::as_str) == Some("done");
        if let Some(steps) = map
            .remove("nextSteps")
            .filter(|v| v != &Value::Array(vec![]))
        {
            if !done || !labels(&steps, 3) {
                return Err(
                    "invalid_params: nextSteps needs status done and up to 3 short labels".into(),
                );
            }
            extra.insert("nextSteps".into(), steps);
            if let Some(why) = map.remove("why") {
                if !valid(&why, 240) {
                    return Err(bad.into());
                }
                extra.insert("why".into(), why);
            }
        }
        if let Some(question) = map.remove("question") {
            if !valid(&question, 140)
                || map.get("status").and_then(Value::as_str) != Some("needs_you")
                || !map.get("note").is_some_and(|v| valid(v, 240))
            {
                return Err(bad.into());
            }
            extra.insert("question".into(), question);
            if let Some(choices) = map.remove("choices") {
                if !labels(&choices, 4) {
                    return Err(bad.into());
                }
                if let Some(rec) = map.remove("recommended") {
                    if !choices.as_array().is_some_and(|items| items.contains(&rec)) {
                        return Err(bad.into());
                    }
                    extra.insert("recommended".into(), rec);
                }
                extra.insert("choices".into(), choices);
            }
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
    fn ask_owner_is_private_and_uses_the_question_limits() {
        use serde_json::json;
        let ask = json!({"context":"Export","question":"Format?","choices":["CSV","PDF"],"recommended":"CSV"});
        assert_eq!(validate_task("ask_owner", ask.clone()).unwrap(), ask);
        assert!(!crate::public::agents::AGENT_OPS.contains(&"ask_owner"));
        for (key, value) in [
            ("question", json!("x".repeat(141))),
            ("context", json!(" ")),
            ("choices", json!(["1", "2", "3", "4", "5"])),
            ("recommended", json!("X")),
            ("task", json!(0)),
            ("revision", json!(1)),
            ("status", json!("done")),
            ("name", json!("worker")),
            ("title", json!("x".repeat(81))),
        ] {
            let mut invalid = ask.clone();
            invalid[key] = value;
            assert!(validate_task("ask_owner", invalid).is_err(), "{key}");
        }
        let mut existing = ask;
        existing["task"] = json!(7);
        assert!(validate_task("ask_owner", existing.clone()).is_ok());
        existing["title"] = json!("Replace");
        let error = validate_task("ask_owner", existing).unwrap_err();
        assert!(error.contains("leave out title and doneMeans"), "{error}");
    }

    #[test]
    fn a_refused_text_names_itself_its_length_and_the_limit() {
        use serde_json::json;
        let ask = json!({"context":"é".repeat(245),"question":"Test today?","choices":["Today","Monday"],"recommended":"Today"});
        let error = validate_task("ask_owner", ask.clone()).unwrap_err();
        assert!(
            error.contains("context has 245 characters, the limit is 240"),
            "{error}"
        );
        // Only that text changes, and the first retry passes.
        let mut retry = ask;
        retry["context"] = json!("é".repeat(240));
        assert_eq!(validate_task("ask_owner", retry.clone()).unwrap(), retry);
        retry["choices"][1] = json!("x".repeat(81));
        let error = validate_task("ask_owner", retry).unwrap_err();
        assert!(error.contains("choices has 81 characters, the limit is 80"));
        let done = json!({"task":1,"revision":1,"status":"done","note":"n".repeat(241)});
        let error = validate_task("task_update", done).unwrap_err();
        assert!(error.contains("note has 241 characters"));
    }

    #[test]
    fn a_reminder_needs_a_time_a_reason_and_an_open_task() {
        use serde_json::json;
        let ask = |extra: Value| {
            let mut args = json!({"task":1,"revision":1,"status":"waiting"});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            args
        };
        for good in [
            json!({"remindIn":60,"remindWhy":"Check CI"}),
            json!({"remindIn":0}),
        ] {
            let args = ask(good);
            assert_eq!(validate_task("task_update", args.clone()).unwrap(), args);
            assert!(crate::public::agents::validate("task_update", args).is_err());
        }
        for bad in [
            json!({"remindIn":60}),
            json!({"remindWhy":"Check CI"}),
            json!({"remindIn":0,"remindWhy":"Check CI"}),
            json!({"remindIn":4,"remindWhy":"Check CI"}),
            json!({"remindIn":129_601,"remindWhy":"Check CI"}),
            json!({"remindIn":60,"remindWhy":"x".repeat(141)}),
            json!({"remindIn":60,"remindWhy":"a\nb"}),
            json!({"remindIn":60,"remindWhy":"Check CI","status":"done"}),
        ] {
            assert!(validate_task("task_update", ask(bad)).is_err());
        }
    }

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
    fn next_steps_need_finished_work_and_stay_private() {
        use serde_json::json;
        let args = json!({"task":1,"revision":1,"status":"done","note":"Audit done","nextSteps":["Fix P1"],"why":"Totals differ"});
        assert_eq!(validate_task("task_update", args.clone()).unwrap(), args);
        assert!(crate::public::agents::validate("task_update", args.clone()).is_err());
        for (field, value) in [
            ("nextSteps", json!(["1", "2", "3", "4"])),
            ("nextSteps", json!(["1", "1"])),
            ("nextSteps", json!("1")),
            ("why", json!(" ")),
            ("status", json!("needs_you")),
            ("question", json!("Which?")),
        ] {
            let mut bad = args.clone();
            bad[field] = value;
            assert!(validate_task("task_update", bad).is_err(), "{field}");
        }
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

#[test]
fn request_status_only_accepts_private_scoped_inputs() {
    use serde_json::json;
    for args in [
        json!({"operation":"agent_spawn","requestId":"x"}),
        json!({"operation":"task_update","arguments":{"task":1,"revision":2,"status":"waiting"}}),
        json!({"operation":"ask_owner","arguments":{"context":"Export","question":"Which?"}}),
    ] {
        assert!(validate_task(REQUEST_STATUS, args.clone()).is_ok());
        assert!(crate::public::agents::validate(REQUEST_STATUS, args).is_err());
    }
    for args in [
        json!({"operation":"task_create","requestId":"x","space":"other"}),
        json!({"operation":"agent_assign","requestId":"x","owner":"desktop"}),
        json!({"operation":"task_update","requestId":"x"}),
        json!({"operation":"ask_owner","arguments":{"activation":4}}),
        json!({"operation":"agent_spawn","requestId":""}),
        json!({"operation":"file_write","requestId":"x"}),
    ] {
        assert!(validate_task(REQUEST_STATUS, args).is_err());
    }
}

#[test]
fn grouped_owner_questions_reach_the_private_bridge_and_receipt() {
    let args = serde_json::json!({
        "context":"Choose export settings", "question":"How should we export?",
        "questions":[
            {"id":"format","question":"Which formats?","multiple":true,
             "choices":["PDF","CSV"],"recommended":"CSV","detail":"One file per format."},
            {"id":"name","question":"File name?","allowText":true}
        ]
    });
    assert_eq!(validate_task("ask_owner", args.clone()).unwrap(), args);
    let status = serde_json::json!({"operation":"ask_owner","arguments":args});
    assert_eq!(
        validate_task("request_status", status.clone()).unwrap(),
        status
    );
}

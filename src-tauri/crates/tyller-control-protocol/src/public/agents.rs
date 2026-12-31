//! Strict validation for the public agent operations exposed to MCP callers.

use serde_json::{Map, Value};

pub mod links;

pub const AGENT_OPS: &[&str] = &[
    "agent_list",
    "agent_status",
    "agent_spawn",
    "agent_assign",
    "agent_stop",
    "task_create",
    "task_update",
    "task_list",
    "task_send",
    "task_artifact",
    "task_inbox",
    "task_report",
    "task_complete",
];

/// Whether the host may get this call: it is offered, or it is the try of a
/// worker to start another one. Only the host knows why not and what to do.
pub fn reaches_host(op: &str, offered: &[String]) -> bool {
    let has = |name: &str| offered.iter().any(|o| o == name);
    has(op) || matches!(op, "agent_spawn" | "agent_assign") && has("task_report")
}

fn invalid(message: impl Into<String>) -> String {
    format!("invalid_params: {}", message.into())
}

pub fn validate(op: &str, args: Value) -> Result<Value, String> {
    if !AGENT_OPS.contains(&op) {
        return Err(format!("unsupported: {op}"));
    }
    check(op, args, &str::to_owned).map_err(|problems| invalid(problems.join("; ")))
}

/// Everything wrong with `args`, or the clean arguments of an operation in
/// `AGENT_OPS`. `name` turns a field into what the caller typed for it.
pub fn check(op: &str, args: Value, name: &dyn Fn(&str) -> String) -> Result<Value, Vec<String>> {
    let obj = args
        .as_object()
        .ok_or_else(|| vec!["args must be an object".to_owned()])?;
    let fields: &[(&str, usize, bool)] = match op {
        "agent_list" => &[],
        "task_list" => &[("after", 0, false)],
        "agent_status" => &[("name", 64, false)],
        "agent_spawn" => &[
            ("name", 64, false),
            ("title", 0, false),
            ("provider", 64, false),
            ("model", 64, false),
            ("brief", 8192, true),
            ("placement", 16, false),
            ("target", 200, false),
            ("task", 0, false),
            ("doneMeans", 0, false),
            ("requestId", 128, false),
            ("newWorker", 0, false),
            ("switch", 0, false),
        ],
        "agent_assign" => &[
            ("name", 64, false),
            ("title", 0, false),
            ("brief", 8192, true),
            ("placement", 16, false),
            ("target", 200, false),
            ("task", 0, false),
            ("doneMeans", 0, false),
            ("requestId", 128, false),
        ],
        "task_create" => &[
            ("name", 64, false),
            ("title", 0, false),
            ("brief", 8192, true),
            ("note", 0, false),
            ("doneMeans", 0, false),
            ("requestId", 128, false),
        ],
        "task_update" => &[
            ("task", 0, false),
            ("revision", 0, false),
            ("status", 0, false),
            ("note", 0, false),
            ("doneMeans", 0, false),
            ("title", 0, false),
            ("links", 0, false),
        ],
        "agent_stop" => &[("name", 64, false), ("requestId", 128, false)],
        "task_inbox" => &[],
        "task_send" => &[
            ("questionRevision", 0, false),
            ("id", 128, false),
            ("requestId", 128, false),
            ("message", 2048, false),
        ],
        "task_artifact" => &[
            ("id", 128, false),
            ("requestId", 128, false),
            ("message", 2048, false),
            ("artifact", 1024, false),
        ],
        "task_report" => &[
            ("message", 2048, true),
            ("artifact", 1024, false),
            ("state", 16, false),
            ("recipient", 16, false),
            ("choices", 80, false),
            ("suggestedIndex", 0, false),
            ("reviewResult", 16, false),
            ("passed", 0, false),
            ("total", 0, false),
            ("verified", 1024, true),
            ("unchecked", 1024, true),
            ("files", 1024, true),
        ],
        "task_complete" => &[("name", 64, false), ("revision", 0, false)],
        _ => return Err(vec![format!("unsupported: {op}")]),
    };
    let mut problems: Vec<String> = obj
        .keys()
        .filter(|k| !fields.iter().any(|(f, _, _)| *f == k.as_str()))
        .map(|extra| format!("unexpected field: {}", name(extra)))
        .collect();
    let old_task_form =
        op == "task_create" && (obj.contains_key("name") || obj.contains_key("brief"));
    for key in ["note", "doneMeans"] {
        if old_task_form && obj.contains_key(key) {
            problems.push(format!(
                "{} is not allowed with {} or {}",
                name(key),
                name("name"),
                name("brief")
            ));
        }
    }
    let mut out = Map::new();
    for &(key, max, multiline) in fields {
        let optional = match (op, key) {
            // The host answers a missing provider with the names it can use.
            ("task_list", "after")
            | ("agent_spawn", "title" | "provider" | "model" | "task" | "newWorker" | "switch")
            | ("agent_assign", "title" | "task")
            | ("agent_spawn" | "agent_assign", "placement" | "target" | "doneMeans")
            | ("task_create", "note" | "doneMeans")
            | ("task_update", "status" | "note" | "doneMeans" | "title" | "links")
            | ("task_send", "questionRevision")
            | (
                "task_report",
                "artifact" | "state" | "recipient" | "choices" | "suggestedIndex" | "verified"
                | "unchecked" | "files" | "reviewResult" | "passed" | "total",
            ) => true,
            ("task_create", "name" | "brief") => !old_task_form,
            ("task_create", "title") => old_task_form,
            _ => false,
        };
        let Some(value) = obj.get(key) else {
            if optional {
                continue;
            }
            problems.push(format!("{} is required", name(key)));
            continue;
        };
        match clean(key, value, max, multiline, &name(key)) {
            Ok(value) => {
                out.insert(key.to_string(), value);
            }
            Err(problem) => problems.push(problem),
        }
    }
    if op == "task_update"
        && !["status", "note", "doneMeans", "title", "links"]
            .iter()
            .any(|key| obj.contains_key(*key))
    {
        problems.push(format!(
            "at least one of {}, {}, {}, {} or {} is required",
            name("status"),
            name("note"),
            name("doneMeans"),
            name("title"),
            name("links")
        ));
    }
    if op == "task_report" {
        let counts = obj.contains_key("passed") || obj.contains_key("total");
        let review = obj.contains_key("reviewResult");
        if (counts || review) && obj.get("state").and_then(Value::as_str) != Some("done") {
            problems.push(format!("{} must be done for check results", name("state")));
        }
        if counts
            && (review
                || !matches!((out.get("passed").and_then(Value::as_u64), out.get("total").and_then(Value::as_u64)), (Some(p),Some(t)) if p <= t))
        {
            problems.push(format!("Send {} and {} together for a test, with passed at most total. Report a review separately", name("passed"), name("total")));
        }
        if ["recipient", "choices", "suggestedIndex"]
            .iter()
            .any(|k| obj.contains_key(*k))
            && obj.get("state").and_then(Value::as_str) != Some("question")
        {
            problems.push(format!("{} must be question", name("state")));
        }
        if let Some(index) = out.get("suggestedIndex").and_then(Value::as_u64) {
            if out
                .get("choices")
                .and_then(Value::as_array)
                .is_none_or(|a| index >= a.len() as u64)
            {
                problems.push(format!("{} must index a choice", name("suggestedIndex")));
            }
        }
    }
    if op == "agent_spawn" {
        check_spawn(&out, name, &mut problems);
    }
    if problems.is_empty() {
        Ok(Value::Object(out))
    } else {
        Err(problems)
    }
}

/// One value, or what is wrong with it under the name `called`.
fn clean(
    key: &str,
    value: &Value,
    max: usize,
    multiline: bool,
    called: &str,
) -> Result<Value, String> {
    let positive = |least: u32| {
        value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n >= least)
    };
    Ok(match key {
        "passed" | "total" => positive(0).ok_or_else(|| format!("{called} must be a u32"))?.into(),
        "reviewResult" => value.as_str().filter(|s| matches!(*s,"passed"|"failed"|"unchecked")).ok_or_else(|| format!("{called} must be passed, failed or unchecked"))?.into(),
        "title" => Value::String(title(value, called)?),
        "note" | "doneMeans" => Value::String(note(value, called)?),
        "state" => value
            .as_str()
            .filter(|s| matches!(*s, "progress" | "question" | "done" | "failed"))
            .ok_or_else(|| format!("{called} must be progress, question, done or failed"))?
            .into(),
        "status" => value
            .as_str()
            .filter(|s| TASK_STATUSES.contains(s))
            .ok_or_else(|| {
                format!(
                    "{called} must be planned, in_progress, waiting, needs_you, done or canceled"
                )
            })?
            .into(),
        "placement" => value
            .as_str()
            .filter(|s| matches!(*s, "worktree" | "shared"))
            .ok_or_else(|| format!("{called} must be worktree or shared"))?
            .into(),
        "newWorker" | "switch" => value
            .as_bool()
            .ok_or_else(|| format!("{called} must be true or false"))?
            .into(),
        "recipient" => value
            .as_str()
            .filter(|s| matches!(*s, "person" | "coordinator"))
            .ok_or_else(|| format!("{called} must be person or coordinator"))?
            .into(),
        "choices" => {
            let choices = value
                .as_array()
                .filter(|a| (1..=4).contains(&a.len()))
                .ok_or_else(|| format!("{called} must contain 1 to 4 choices"))?;
            for choice in choices {
                text(choice, called, max, false)?;
            }
            value.clone()
        }
        "links" => links::list(value).ok_or_else(|| {
            format!(
                "{called} must be 1 to {} commit hashes, pull request numbers like #12, or https addresses of a commit or pull request",
                links::MAX_LINKS
            )
        })?,
        "after" | "revision" | "questionRevision" | "suggestedIndex" => positive(0)
            .ok_or_else(|| format!("{called} must be a u32"))?
            .into(),
        "task" => positive(1)
            .ok_or_else(|| format!("{called} must be a positive u32"))?
            .into(),
        _ => Value::String(text(value, called, max, multiline)?),
    })
}

const TASK_STATUSES: [&str; 6] = [
    "planned",
    "in_progress",
    "waiting",
    "needs_you",
    "done",
    "canceled",
];

fn check_spawn(
    args: &Map<String, Value>,
    name: &dyn Fn(&str) -> String,
    problems: &mut Vec<String>,
) {
    let field = |key: &str| args.get(key).and_then(Value::as_str);
    // Only the shape: the host owns the agent list and answers unknown_agent.
    let id = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if field("provider")
        .is_some_and(|p| !p.starts_with(|c: char| c.is_ascii_lowercase()) || !p.chars().all(id))
    {
        problems.push(format!("{} must be an agent id", name("provider")));
    }
    // A leading dash would reach the agent CLI as an option.
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._:/[]-".contains(c);
    if field("model").is_some_and(|m| m.starts_with('-') || !m.chars().all(allowed)) {
        problems.push(format!("{} has unsupported characters", name("model")));
    }
}

pub fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x200E..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069
        )
}

fn title(value: &Value, key: &str) -> Result<String, String> {
    let s = value
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))?;
    if s.trim().is_empty() {
        return Err(format!("{key} must not be blank"));
    }
    if s.chars().count() > 80 {
        return Err(format!("{key} exceeds 80 characters"));
    }
    if s.chars().any(forbidden) {
        return Err(format!("{key} contains forbidden characters"));
    }
    Ok(s.to_string())
}

fn note(value: &Value, key: &str) -> Result<String, String> {
    let s = value
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))?;
    if s.chars().count() > 240 {
        return Err(format!("{key} exceeds 240 characters"));
    }
    if s.chars().any(forbidden) {
        return Err(format!("{key} contains forbidden characters"));
    }
    Ok(s.to_string())
}

fn text(value: &Value, key: &str, max: usize, multiline: bool) -> Result<String, String> {
    let s = value
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))?;
    if s.trim().is_empty() {
        return Err(format!("{key} must not be blank"));
    }
    if s.len() > max {
        return Err(format!("{key} exceeds {max} bytes"));
    }
    let bad = |c: char| c.is_control() && !(multiline && (c == '\n' || c == '\t'));
    if s.chars().any(bad) {
        return Err(format!("{key} contains control characters"));
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests;

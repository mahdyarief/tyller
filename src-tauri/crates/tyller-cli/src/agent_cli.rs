use serde_json::{Map, Value};
use tyller_control_protocol::public::agents;

const FLAGS: &[(&str, &str)] = &[
    ("--tab", "name"),
    ("--request-id", "requestId"),
    ("--brief", "brief"),
    ("--provider", "provider"),
    ("--model", "model"),
    ("--artifact", "artifact"),
    ("--id", "id"),
    ("--revision", "revision"),
    ("--message", "message"),
    ("--verified", "verified"),
    ("--review-result", "reviewResult"),
    ("--passed", "passed"),
    ("--total", "total"),
    ("--unchecked", "unchecked"),
    ("--files", "files"),
    ("--title", "title"),
    ("--state", "state"),
    ("--recipient", "recipient"),
    ("--choices", "choices"),
    ("--suggested-index", "suggestedIndex"),
    ("--question-revision", "questionRevision"),
    ("--placement", "placement"),
    ("--target", "target"),
    ("--task", "task"),
    ("--note", "note"),
    ("--done-means", "doneMeans"),
    ("--links", "links"),
    ("--status", "status"),
    (NEW_WORKER, "newWorker"),
];
/// The only flag without a value.
const NEW_WORKER: &str = "--new-worker";

pub(super) enum Parsed {
    Call(String, Value),
    /// The command to explain.
    Help(String),
}

/// What an agent typed. A refusal names every wrong option as it was typed and
/// ends with the exact form of the command, so one more try is enough.
pub(super) fn parse(args: &[String]) -> Result<Parsed, String> {
    let [group, sub, rest @ ..] = args else {
        return Err("usage: missing agent command".to_string());
    };
    if is_help(sub) {
        return Ok(Parsed::Help(group.clone()));
    }
    let op = op(group, sub).map_err(|error| format!("{error}. {}", usage(group)))?;
    let command = format!("{group} {sub}");
    let parsed = if op == "agent_wait" {
        wait_args(rest)
    } else {
        call_args(op, rest)
    };
    match parsed {
        Ok(Some(params)) => Ok(Parsed::Call(op.to_string(), params)),
        Ok(None) => Ok(Parsed::Help(command)),
        Err(problems) => Err(format!(
            "invalid_params: {}. {}",
            problems.join("; "),
            usage(&command)
        )),
    }
}

pub(super) fn is_help(arg: &str) -> bool {
    matches!(arg, "--help" | "-h")
}

/// Without the name of this program: a model ran the word it read here.
fn usage(command: &str) -> String {
    let forms: Vec<_> = super::help::forms(command)
        .map(|form| format!("`{form}`"))
        .collect();
    format!("Use: {}", forms.join(" or "))
}

/// A field as its option.
fn flag(key: &str) -> String {
    FLAGS
        .iter()
        .find(|(_, field)| *field == key)
        .map_or_else(|| key.to_owned(), |(flag, _)| (*flag).to_owned())
}

/// `None` when help was asked for.
fn call_args(op: &str, rest: &[String]) -> Result<Option<Value>, Vec<String>> {
    let mut params = Map::new();
    let mut problems = Vec::new();
    let mut wrong = Vec::new();
    let mut rest = rest.iter().peekable();
    while let Some(typed) = rest.next() {
        if is_help(typed) {
            return Ok(None);
        }
        let Some(&(_, key)) = FLAGS.iter().find(|(known, _)| known == typed) else {
            problems.push(format!("unknown option: {typed}"));
            // Its value is not another mistake.
            if typed.starts_with("--") {
                rest.next_if(|next| !next.starts_with("--"));
            }
            continue;
        };
        let value = if typed == NEW_WORKER {
            Value::Bool(true)
        } else {
            let Some(value) = rest.next() else {
                problems.push(format!("option requires a value: {typed}"));
                wrong.push(key);
                continue;
            };
            if matches!(key, "choices" | "links") {
                serde_json::from_str(value).unwrap_or(Value::Null)
            } else if matches!(
                key,
                "revision" | "task" | "suggestedIndex" | "questionRevision" | "passed" | "total"
            ) {
                let Ok(number) = value.parse::<u32>() else {
                    problems.push(format!("{typed} must be a u32"));
                    wrong.push(key);
                    continue;
                };
                Value::from(number)
            } else {
                Value::String(value.clone())
            }
        };
        if params.insert(key.to_string(), value).is_some() {
            problems.push(format!("duplicate option: {typed}"));
        }
    }
    let no_provider =
        op == "agent_spawn" && !params.contains_key("provider") && !wrong.contains(&"provider");
    let checked = agents::check(op, Value::Object(params), &flag);
    if let Err(more) = &checked {
        // An option typed with a bad value is there, only wrong.
        let told = |problem: &String| {
            wrong
                .iter()
                .any(|key| *problem == format!("{} is required", flag(key)))
        };
        problems.extend(more.iter().filter(|problem| !told(problem)).cloned());
    }
    match checked {
        Ok(params) if problems.is_empty() => Ok(Some(params)),
        _ => {
            // Missing alone, Tyller answers it with the agents that are turned on.
            if no_provider {
                problems.push("--provider is required".to_owned());
            }
            Err(problems)
        }
    }
}

pub(crate) fn known(group: &str, sub: &str) -> bool {
    op(group, sub).is_ok()
}

fn op(group: &str, sub: &str) -> Result<&'static str, String> {
    match (group, sub) {
        ("agent", "list") => Ok("agent_list"),
        ("agent", "status") => Ok("agent_status"),
        ("agent", "spawn") => Ok("agent_spawn"),
        ("agent", "assign") => Ok("agent_assign"),
        ("agent", "stop") => Ok("agent_stop"),
        ("agent", "wait") => Ok("agent_wait"),
        ("task", "create") => Ok("task_create"),
        ("task", "update") => Ok("task_update"),
        ("task", "list") => Ok("task_list"),
        ("task", "send") => Ok("task_send"),
        ("task", "artifact") => Ok("task_artifact"),
        ("task", "inbox") => Ok("task_inbox"),
        ("task", "report") => Ok("task_report"),
        ("task", "complete") => Ok("task_complete"),
        _ => Err(format!("unknown command: {group} {sub}")),
    }
}

fn wait_args(rest: &[String]) -> Result<Option<Value>, Vec<String>> {
    let mut params = Map::new();
    let mut problems = Vec::new();
    let mut rest = rest.iter().peekable();
    while let Some(typed) = rest.next() {
        if is_help(typed) {
            return Ok(None);
        }
        let key = match typed.as_str() {
            "--since" => "since",
            "--seconds" => "seconds",
            _ => {
                problems.push(format!("unknown option: {typed}"));
                if typed.starts_with("--") {
                    rest.next_if(|next| !next.starts_with("--"));
                }
                continue;
            }
        };
        let Some(value) = rest.next() else {
            problems.push(format!("option requires a value: {typed}"));
            continue;
        };
        let value = if key == "since" {
            Value::String(value.clone())
        } else {
            let Some(seconds) = value.parse::<u64>().ok().filter(|n| (1..=600).contains(n)) else {
                problems.push("--seconds must be from 1 to 600".to_owned());
                continue;
            };
            Value::from(seconds)
        };
        if params.insert(key.to_string(), value).is_some() {
            problems.push(format!("duplicate option: {typed}"));
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    params.entry("seconds").or_insert_with(|| Value::from(50));
    Ok(Some(Value::Object(params)))
}

#[cfg(test)]
#[path = "tests/agent_cli.rs"]
mod tests;

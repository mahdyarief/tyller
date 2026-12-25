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
    ("--title", "title"),
    ("--state", "state"),
    ("--task", "task"),
    ("--note", "note"),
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
    let parsed = if op == "agent_wait" { wait_args(rest) } else { call_args(op, rest) };
    match parsed {
        Ok(Some(params)) => Ok(Parsed::Call(op.to_string(), params)),
        Ok(None) => Ok(Parsed::Help(command)),
        Err(problems) => Err(format!("invalid_params: {}. {}", problems.join("; "), usage(&command))),
    }
}

pub(super) fn is_help(arg: &str) -> bool {
    matches!(arg, "--help" | "-h")
}

/// Without the name of this program: a model ran the word it read here.
fn usage(command: &str) -> String {
    let forms: Vec<_> = super::help::forms(command).map(|form| format!("`{form}`")).collect();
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
            if matches!(key, "revision" | "task") {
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
    let no_provider = op == "agent_spawn" && !params.contains_key("provider") && !wrong.contains(&"provider");
    let checked = agents::check(op, Value::Object(params), &flag);
    if let Err(more) = &checked {
        // An option typed with a bad value is there, only wrong.
        let told = |problem: &String| wrong.iter().any(|key| *problem == format!("{} is required", flag(key)));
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
mod tests {
    use super::*;
    use serde_json::json;

    fn run(args: &[&str]) -> Result<(String, Value), String> {
        match parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())? {
            Parsed::Call(op, params) => Ok((op, params)),
            Parsed::Help(command) => Err(format!("help {command}")),
        }
    }

    #[test]
    fn maps_commands_and_flags() {
        let cases: &[(&[&str], &str, Value)] = &[
            (&["agent", "list"], "agent_list", json!({})),
            (
                &["agent", "status", "--tab", "work"],
                "agent_status",
                json!({"name": "work"}),
            ),
            (
                &[
                    "agent",
                    "spawn",
                    "--tab",
                    "w",
                    "--provider",
                    "claude",
                    "--brief",
                    "b",
                    "--request-id",
                    "q",
                ],
                "agent_spawn",
                json!({"name": "w", "provider": "claude", "brief": "b", "requestId": "q"}),
            ),
            (
                &[
                    "agent",
                    "assign",
                    "--tab",
                    "w",
                    "--brief",
                    "b",
                    "--request-id",
                    "q",
                ],
                "agent_assign",
                json!({"name": "w", "brief": "b","requestId":"q"}),
            ),
            (
                &[
                    "agent",
                    "spawn",
                    "--new-worker",
                    "--tab",
                    "w",
                    "--brief",
                    "b",
                    "--request-id",
                    "q",
                ],
                "agent_spawn",
                json!({"name": "w", "brief": "b", "requestId": "q", "newWorker": true}),
            ),
            (
                &["agent", "stop", "--tab", "w", "--request-id", "q"],
                "agent_stop",
                json!({"name": "w", "requestId": "q"}),
            ),
            (
                &[
                    "task",
                    "create",
                    "--tab",
                    "w",
                    "--brief",
                    "b",
                    "--request-id",
                    "q",
                ],
                "task_create",
                json!({"name": "w", "brief": "b", "requestId": "q"}),
            ),
            (
                &[
                    "task",
                    "create",
                    "--title",
                    "Fix CSV import",
                    "--note",
                    "Check the parser",
                    "--request-id",
                    "q",
                ],
                "task_create",
                json!({"title": "Fix CSV import", "note": "Check the parser", "requestId": "q"}),
            ),
            (
                &[
                    "task",
                    "update",
                    "--task",
                    "3",
                    "--revision",
                    "5",
                    "--status",
                    "waiting",
                    "--note",
                    "Waiting for review",
                ],
                "task_update",
                json!({"task": 3, "revision": 5, "status": "waiting", "note": "Waiting for review"}),
            ),
            (&["task", "list"], "task_list", json!({})),
            (
                &[
                    "agent",
                    "spawn",
                    "--tab",
                    "w",
                    "--provider",
                    "claude",
                    "--brief",
                    "b",
                    "--task",
                    "3",
                    "--request-id",
                    "q",
                ],
                "agent_spawn",
                json!({"name": "w", "provider": "claude", "brief": "b", "task": 3, "requestId": "q"}),
            ),
            (
                &["task", "report", "--message", "ok", "--state", "done"],
                "task_report",
                json!({"message": "ok", "state": "done"}),
            ),
            (
                &["task", "report", "--message", "ok"],
                "task_report",
                json!({"message": "ok"}),
            ),
            (
                &["task", "report", "--message", "ok", "--artifact", r"C:\ws\a b.md"],
                "task_report",
                json!({"message": "ok", "artifact": r"C:\ws\a b.md"}),
            ),
            (
                &["task", "report", "--message", "ok", "--artifact", "/ws/a.md"],
                "task_report",
                json!({"message": "ok", "artifact": "/ws/a.md"}),
            ),
            (
                &["task", "report", "--message", "ok", "--artifact", "out/a b.md"],
                "task_report",
                json!({"message": "ok", "artifact": "out/a b.md"}),
            ),
            (
                &["task", "complete", "--tab", "w", "--revision", "3"],
                "task_complete",
                json!({"name": "w", "revision": 3}),
            ),
            (
                &["agent", "spawn", "--tab", "w", "--title", "Fix", "--provider", "claude",
                  "--brief", "b", "--request-id", "q"],
                "agent_spawn",
                json!({"name": "w", "title": "Fix", "provider": "claude", "brief": "b", "requestId": "q"}),
            ),
            (
                &["task", "create", "--tab", "w", "--title", "Fix", "--brief", "b", "--request-id", "q"],
                "task_create",
                json!({"name": "w", "title": "Fix", "brief": "b", "requestId": "q"}),
            ),
            (
                &["task", "report", "--message", "ok", "--state", "question"],
                "task_report",
                json!({"message": "ok", "state": "question"}),
            ),
            (
                &["agent", "wait"],
                "agent_wait",
                json!({"seconds": 50}),
            ),
            (
                &["agent", "wait", "--since", "abc", "--seconds", "5"],
                "agent_wait",
                json!({"since": "abc", "seconds": 5}),
            ),
        ];
        for (args, op, params) in cases {
            assert_eq!(
                run(args).unwrap(),
                (op.to_string(), params.clone()),
                "{args:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_input_and_duplicates() {
        let invalid: &[&[&str]] = &[
            &[],
            &["agent"],
            &["agent", "bogus"],
            &["ship", "list"],
            &["agent", "list", "--tab", "w"],
            &["agent", "list", "extra"],
            &["agent", "status", "--tab", "w", "--tab", "x"],
            &["agent", "status", "--tab"],
            &["agent", "status", "--name", "w"],
            &["agent", "status", "--tab", "w", "--brief", "b"],
            &["agent", "status"],
            &["agent", "spawn", "--tab", "w", "--brief", "b"],
            &["agent", "spawn", "--tab", "w", "--role", "r", "--brief", "b", "--request-id", "q"],
            &["role", "list"],
            &["skill", "list"],
            &["skill", "read", "--id", "s"],
            &[
                "agent",
                "spawn",
                "--tab",
                "w",
                "--provider",
                "claude",
                "--model",
                "-opus",
                "--brief",
                "b",
                "--request-id",
                "q",
            ],
            &[
                "agent", "spawn", "--tab", "w", "--provider", "claude", "--brief", "b",
            ],
            &["task", "report", "--message", "x", "--message", "y"],
            &["task", "complete", "--tab", "w"],
            &["task", "complete", "--tab", "w", "--revision", "-1"],
            &["task", "complete", "--tab", "w", "--revision", "nope"],
            &["task", "complete", "--tab", "w", "--revision", "4294967296"],
            &["task", "report", "--message", "bad\rline"],
            &["task", "report", "--message", "x", "--state", "finished"],
            &["task", "create", "--title", "t", "--request-id", "q", "--tab", "w"],
            &["task", "create", "--title", "t", "--note", "n", "--brief", "b", "--request-id", "q"],
            &["task", "create", "--note", "n", "--request-id", "q"],
            &["task", "update", "--task", "3", "--revision", "5"],
            &["task", "update", "--task", "3", "--status", "waiting"],
            &["task", "update", "--task", "0", "--revision", "5", "--status", "waiting"],
            &["task", "update", "--task", "x", "--revision", "5", "--status", "waiting"],
            &["task", "update", "--task", "3", "--revision", "5", "--status", "Done"],
            &["task", "update", "--task", "3", "--revision", "5", "--note", "a\nb"],
            &["task", "list", "--tab", "w"],
            &["agent", "spawn", "--tab", "w", "--title", "", "--provider", "claude", "--brief", "b", "--request-id", "q"],
            &["agent", "spawn", "--tab", "w", "--provider", "claude", "--brief", "b", "--request-id", "q", "--title", "a\nb"],
            &["agent", "wait", "--seconds", "0"],
            &["agent", "wait", "--seconds", "601"],
            &["agent", "wait", "--seconds", "nope"],
            &["agent", "wait", "--since"],
            &["agent", "wait", "--bogus"],
            &["agent", "wait", "--since", "a", "--since", "b"],
        ];
        for args in invalid {
            assert!(run(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn a_refusal_names_every_option_as_typed_and_ends_with_the_form() {
        const SPAWN: &str = "Use: `agent spawn --tab <name> --provider <agent> \
            --brief \"<text>\" --request-id <id> [--title \"<title>\"] [--task <n>] \
            [--model <model>] [--new-worker]`";
        for (args, problems) in [
            (&["agent", "spawn", "--provider", "opencode"][..],
                "--tab is required; --brief is required; --request-id is required"),
            (&["agent", "spawn", "--name", "w", "--brief", "b", "--task", "x"],
                "unknown option: --name; --task must be a u32; --tab is required; --request-id is required; --provider is required"),
        ] {
            assert_eq!(run(args).unwrap_err(), format!("invalid_params: {problems}. {SPAWN}"));
        }
        assert_eq!(
            run(&["task", "complete", "--tab", "w", "--revision"]).unwrap_err(),
            "invalid_params: option requires a value: --revision. Use: `task complete --tab <name> --revision <n>`"
        );
        assert_eq!(
            run(&["agent", "status", "--tab", "w", "--brief", "b"]).unwrap_err(),
            "invalid_params: unexpected field: --brief. Use: `agent status --tab <name>`"
        );
        let wait = run(&["agent", "wait", "--seconds", "0", "--bogus", "1"]).unwrap_err();
        assert_eq!(
            wait,
            "invalid_params: --seconds must be from 1 to 600; unknown option: --bogus. \
             Use: `agent wait [--since <cursor>] [--seconds <1-600>]`"
        );
        assert!(run(&["agent", "start"]).unwrap_err().contains("`agent spawn --tab"));
    }

    #[test]
    fn a_missing_provider_alone_is_left_to_tyller() {
        assert!(run(&["agent", "spawn", "--tab", "w", "--brief", "b", "--request-id", "q"]).is_ok());
    }

    #[test]
    fn help_is_an_answer_on_every_command() {
        for args in [&["agent", "--help"][..], &["agent", "spawn", "-h"], &["task", "report", "--message", "m", "--help"],
            &["agent", "wait", "--help"]] {
            assert!(run(args).unwrap_err().starts_with("help "), "{args:?}");
        }
        // As a value it is only text.
        assert!(run(&["task", "report", "--message", "--help"]).is_ok());
    }

    #[test]
    fn every_form_in_the_help_is_accepted() {
        let mut seen = std::collections::BTreeSet::new();
        for form in super::super::help::forms("agent").chain(super::super::help::forms("task")) {
            let words: Vec<String> = form
                .replace("\"<text>\"", "text")
                .replace("\"<title>\"", "title")
                .replace("\"<note>\"", "note")
                .replace(['[', ']'], "")
                .split_whitespace()
                .map(|word| match word {
                    "<n>" | "<1-600>" => "3".to_owned(),
                    word => word.split('|').next().unwrap().trim_matches(['<', '>']).to_owned(),
                })
                .collect();
            let Ok(Parsed::Call(op, _)) = parse(&words) else { panic!("{form}") };
            seen.insert(op);
        }
        for op in agents::AGENT_OPS.iter().chain(&["agent_wait"]) {
            assert!(seen.contains(*op), "{op} has no form in the help");
        }
    }
}

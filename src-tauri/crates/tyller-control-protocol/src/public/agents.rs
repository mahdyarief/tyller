//! Strict validation for the public agent operations exposed to MCP callers.

use serde_json::{Map, Value};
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
pub fn check(
    op: &str,
    args: Value,
    name: &dyn Fn(&str) -> String,
) -> Result<Value, Vec<String>> {
    let obj = args
        .as_object()
        .ok_or_else(|| vec!["args must be an object".to_owned()])?;
    let fields: &[(&str, usize, bool)] = match op {
        "agent_list" | "task_list" => &[],
        "agent_status" => &[("name", 64, false)],
        "agent_spawn" => &[
            ("name", 64, false),
            ("title", 0, false),
            ("provider", 64, false),
            ("model", 64, false),
            ("brief", 8192, true),
            ("task", 0, false),
            ("requestId", 128, false),
            ("newWorker", 0, false),
        ],
        "agent_assign" => &[
            ("name", 64, false),
            ("title", 0, false),
            ("brief", 8192, true),
            ("task", 0, false),
            ("requestId", 128, false),
        ],
        "task_create" => &[
            ("name", 64, false),
            ("title", 0, false),
            ("brief", 8192, true),
            ("note", 0, false),
            ("requestId", 128, false),
        ],
        "task_update" => &[
            ("task", 0, false),
            ("revision", 0, false),
            ("status", 0, false),
            ("note", 0, false),
            ("title", 0, false),
        ],
        "agent_stop" => &[("name", 64, false), ("requestId", 128, false)],
        "task_inbox" => &[],
        "task_send" => &[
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
    if old_task_form && obj.contains_key("note") {
        problems.push(format!(
            "{} is not allowed with {} or {}",
            name("note"),
            name("name"),
            name("brief")
        ));
    }
    let mut out = Map::new();
    for &(key, max, multiline) in fields {
        let optional = match (op, key) {
            // The host answers a missing provider with the names it can use.
            ("agent_spawn", "title" | "provider" | "model" | "task" | "newWorker")
            | ("agent_assign", "title" | "task")
            | ("task_create", "note")
            | ("task_update", "status" | "note" | "title")
            | ("task_report", "artifact" | "state") => true,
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
        && !["status", "note", "title"]
            .iter()
            .any(|key| obj.contains_key(*key))
    {
        problems.push(format!(
            "at least one of {}, {} or {} is required",
            name("status"),
            name("note"),
            name("title")
        ));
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
fn clean(key: &str, value: &Value, max: usize, multiline: bool, called: &str) -> Result<Value, String> {
    let positive = |least: u32| {
        value.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n >= least)
    };
    Ok(match key {
        "title" => Value::String(title(value, called)?),
        "note" => Value::String(note(value, called)?),
        "state" => value
            .as_str()
            .filter(|s| matches!(*s, "progress" | "question" | "done" | "failed"))
            .ok_or_else(|| format!("{called} must be progress, question, done or failed"))?
            .into(),
        "status" => value
            .as_str()
            .filter(|s| TASK_STATUSES.contains(s))
            .ok_or_else(|| {
                format!("{called} must be planned, in_progress, waiting, needs_you, done or canceled")
            })?
            .into(),
        "newWorker" => value
            .as_bool()
            .ok_or_else(|| format!("{called} must be true or false"))?
            .into(),
        "revision" => positive(0).ok_or_else(|| format!("{called} must be a u32"))?.into(),
        "task" => positive(1).ok_or_else(|| format!("{called} must be a positive u32"))?.into(),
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

fn check_spawn(args: &Map<String, Value>, name: &dyn Fn(&str) -> String, problems: &mut Vec<String>) {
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

fn forbidden(c: char) -> bool {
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
mod tests {
    use super::*;
    use serde_json::json;
    fn assert_invalid(op: &str, args: Value) {
        let e = validate(op, args.clone()).unwrap_err();
        assert!(e.starts_with("invalid_params:"), "{op} {args}: {e}");
    }
    #[test]
    fn ops_lists_and_unknown_ops_are_rejected() {
        assert_eq!(
            (
                AGENT_OPS.len(),
                AGENT_OPS[0],
                AGENT_OPS[AGENT_OPS.len() - 1]
            ),
            (13, "agent_list", "task_complete")
        );
        for op in ["run_command", "role_list", "skill_list", "skill_read"] {
            assert!(validate(op, json!({})).unwrap_err().starts_with("unsupported:"), "{op}");
        }
        for op in AGENT_OPS {
            assert_invalid(op, json!(null));
            assert_invalid(op, json!([]));
            assert_invalid(op, json!("x"));
        }
    }

    #[test]
    fn titles_and_report_states_are_validated() {
        for op in ["agent_spawn", "agent_assign", "task_create"] {
            let mut args = json!({"name":"a","brief":"b","requestId":"q"});
            if op == "agent_spawn" { args["provider"] = json!("claude"); }
            args["title"] = json!("short title");
            assert_eq!(validate(op, args.clone()).unwrap(), args);
            for bad in [json!(""), json!("   "), json!("a\nb"), json!("a".repeat(81)), json!(1)] {
                let mut args = args.clone();
                args["title"] = bad.clone();
                assert_invalid(op, args);
            }
            let mut long = args.clone();
            long["title"] = json!("é".repeat(80));
            assert_eq!(validate(op, long.clone()).unwrap(), long, "80 characters, not bytes");
            let mut args = json!({"name":"a","brief":"b","requestId":"q"});
            if op == "agent_spawn" { args["provider"] = json!("claude"); }
            assert!(validate(op, args).is_ok(), "title is optional");
        }
        for state in ["progress", "question", "done", "failed"] {
            let args = json!({"message":"m","state":state});
            assert_eq!(validate("task_report", args.clone()).unwrap(), args);
        }
        for bad in [json!(""), json!("Done"), json!("in_progress"), json!(1)] {
            assert_invalid("task_report", json!({"message":"m","state":bad}));
        }
        for direction in ["a\u{200E}b", "a\u{202E}b", "a\u{2066}b"] {
            assert_invalid("task_create", json!({"title": direction, "requestId": "q"}));
            assert_invalid("task_create", json!({"title": "t", "note": direction, "requestId": "q"}));
        }
        for note in [json!("a\nb"), json!("a".repeat(241)), json!(1)] {
            assert_invalid("task_create", json!({"title": "t", "note": note, "requestId": "q"}));
        }
        let note = json!({"title": "t", "note": "n".repeat(240), "requestId": "q"});
        assert_eq!(validate("task_create", note.clone()).unwrap(), note);
        let empty_note = json!({"title": "t", "note": "", "requestId": "q"});
        assert_eq!(validate("task_create", empty_note.clone()).unwrap(), empty_note);
    }

    #[test]
    fn task_create_accepts_each_form_and_refuses_a_mix() {
        let new_form = json!({"title": "Fix CSV import", "note": "Check the parser", "requestId": "q"});
        assert_eq!(validate("task_create", new_form.clone()).unwrap(), new_form);
        let old_form = json!({"name": "a", "title": "Fix", "brief": "b", "requestId": "q"});
        assert_eq!(validate("task_create", old_form.clone()).unwrap(), old_form);
        let old_without_title = json!({"name": "a", "brief": "b", "requestId": "q"});
        assert_eq!(validate("task_create", old_without_title.clone()).unwrap(), old_without_title);
        for mixed in [
            json!({"name": "a", "brief": "b", "note": "n", "requestId": "q"}),
            json!({"name": "a", "title": "t", "requestId": "q"}),
            json!({"brief": "b", "title": "t", "requestId": "q"}),
            json!({"title": "t", "note": "n"}),
            json!({"requestId": "q"}),
        ] {
            assert_invalid("task_create", mixed);
        }
    }

    #[test]
    fn task_update_needs_a_change_and_a_known_status() {
        let full = json!({"task": 3, "revision": 5, "status": "waiting", "note": "Waiting", "title": "Fix"});
        assert_eq!(validate("task_update", full.clone()).unwrap(), full);
        for status in ["planned", "in_progress", "waiting", "needs_you", "done", "canceled"] {
            let args = json!({"task": 1, "revision": 0, "status": status});
            assert_eq!(validate("task_update", args.clone()).unwrap(), args);
        }
        for bad in [
            json!({"task": 3, "revision": 5}),
            json!({"task": 3, "revision": 5, "status": "Done"}),
            json!({"task": 0, "revision": 5, "status": "done"}),
            json!({"task": 3, "status": "done"}),
            json!({"task": 3, "revision": 5, "note": "a".repeat(241)}),
            json!({"task": 3, "revision": 5, "title": ""}),
            json!({"task": 3, "revision": 5, "status": "done", "extra": 1}),
        ] {
            assert_invalid("task_update", bad);
        }
    }

    #[test]
    fn task_links_are_optional_and_positive() {
        for op in ["agent_spawn", "agent_assign"] {
            let mut args = json!({"name": "a", "brief": "b", "requestId": "q"});
            if op == "agent_spawn" { args["provider"] = json!("claude"); }
            let with = json!({"task": 3});
            args.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
            assert_eq!(validate(op, args.clone()).unwrap(), args);
            for task in [json!(0), json!(-1), json!("3"), json!(1.5), json!(4294967296u64)] {
                let mut bad = args.clone();
                bad["task"] = task;
                assert_invalid(op, bad);
            }
        }
    }

    #[test]
    fn empty_ops_accept_only_an_empty_object() {
        for op in ["agent_list", "task_list"] {
            assert_eq!(validate(op, json!({})).unwrap(), json!({}));
            let extras = [
                json!({"origin": 1}),
                json!({"pane": 1}),
                json!({"token": "x"}),
                json!({"name": "x"}),
            ];
            for extra in extras {
                assert_invalid(op, extra);
            }
        }
    }
    #[test]
    fn valid_args_are_normalized() {
        let cases = [
            ("agent_status", json!({"name": "a"})),
            (
                "agent_spawn",
                json!({"name": "a", "provider": "claude", "brief": "line\n\tend", "requestId": "q"}),
            ),
            (
                "agent_assign",
                json!({"name": "a", "brief": "b", "requestId": "q"}),
            ),
            ("agent_stop", json!({"name": "a", "requestId": "q"})),
            (
                "task_create",
                json!({"name": "a", "brief": "b", "requestId": "q"}),
            ),
            (
                "task_create",
                json!({"title": "Fix", "note": "Note", "requestId": "q"}),
            ),
            ("task_update", json!({"task": 3, "revision": 5, "status": "waiting"})),
            ("task_list", json!({})),
            ("agent_spawn", json!({"name": "a", "provider": "claude", "brief": "b", "task": 3, "requestId": "q"})),
            ("task_report", json!({"message": "ok\n\t"})),
            ("task_report", json!({"message": "ok", "artifact": "out/a.md"})),
            ("task_report", json!({"message": "ok", "state": "done"})),
            ("task_complete", json!({"name": "a", "revision": 3})),
        ];
        for (op, args) in cases {
            assert_eq!(validate(op, args.clone()).unwrap(), args, "{op}");
        }
    }
    #[test]
    fn spawn_accepts_a_provider_and_leaves_a_missing_one_to_the_host() {
        let spawn = |extra: Value| {
            let mut args = json!({"name": "a", "brief": "b", "requestId": "q"});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            args
        };
        for extra in [
            json!({}),
            json!({"model": "opus"}),
            json!({"provider": "claude"}),
            json!({"provider": "codex", "model": "gpt-5"}),
            json!({"provider": "claude", "model": "claude-opus-5-6[1m]"}),
            json!({"provider": "claude", "model": "us.vendor/model_x:1"}),
            json!({"provider": "claude", "model": "m".repeat(64)}),
            json!({"provider": "commandcode"}),
            json!({"provider": "my-agent-2"}),
            json!({"provider": "a".repeat(64)}),
        ] {
            let args = spawn(extra);
            assert_eq!(validate("agent_spawn", args.clone()).unwrap(), args);
        }
        for extra in [
            json!({"provider": null}),
            json!({"provider": " "}),
            json!({"role": "r"}),
            json!({"role": "r", "provider": "claude"}),
            json!({"provider": "Claude"}),
            json!({"provider": "2agent"}),
            json!({"provider": "-agent"}),
            json!({"provider": "my_agent"}),
            json!({"provider": "codex --yolo"}),
            json!({"provider": "/bin/sh"}),
            json!({"provider": "a\n"}),
            json!({"provider": "a".repeat(65)}),
            json!({"provider": "claude", "command": "sh"}),
            json!({"provider": "claude", "effort": "high"}),
        ] {
            assert_invalid("agent_spawn", spawn(extra));
        }
        for model in [
            "",
            "-opus",
            "--model",
            "a b",
            "opus\n",
            "a;b",
            "é",
            &"m".repeat(65),
        ] {
            assert_invalid(
                "agent_spawn",
                spawn(json!({"provider": "claude", "model": model})),
            );
        }
        assert_invalid(
            "agent_assign",
            json!({"name": "a", "brief": "b", "requestId": "q", "model": "opus"}),
        );
    }
    #[test]
    fn rejects_bad_fields_and_enforces_bounds() {
        let invalid = [
            ("agent_status", json!({})),
            ("agent_status", json!({"name": "a", "origin": "remote"})),
            ("agent_status", json!({"name": "a\nb"})),
            ("agent_status", json!({"name": "a\u{0}b"})),
            ("task_report", json!({"message": "a\rb"})),
            (
                "agent_spawn",
                json!({"name": "a", "provider": "claude", "brief": "b"}),
            ),
            ("agent_stop", json!({"name": "a"})),
            ("task_report", json!({"message": 1})),
            ("task_report", json!({"message": "a", "artifact": null})),
            ("task_report", json!({"message": "a", "artifact": "a\nb"})),
            ("task_report", json!({"message": "a", "artifact": "a".repeat(1025)})),
            ("task_report", json!({"artifact": "a.md"})),
            ("task_complete", json!({"name": "a"})),
            ("task_complete", json!({"name": "a", "revision": -1})),
            ("task_complete", json!({"name": "a", "revision": 1.5})),
            ("task_complete", json!({"name": "a", "revision": "1"})),
            (
                "task_complete",
                json!({"name": "a", "revision": 4294967296u64}),
            ),
            ("agent_status", json!({"name": "é".repeat(33)})),
            (
                "agent_stop",
                json!({"name": "a", "requestId": "q".repeat(129)}),
            ),
            (
                "task_create",
                json!({"name": "a", "brief": "b".repeat(8193), "requestId": "q"}),
            ),
            ("task_report", json!({"message": "m".repeat(2049)})),
        ];
        for (op, args) in invalid {
            assert_invalid(op, args);
        }
        let ok = [
            ("agent_status", json!({"name": "é".repeat(32)})),
            (
                "agent_assign",
                json!({"name": "a", "brief": "b".repeat(8192), "requestId": "q"}),
            ),
            ("task_report", json!({"message": "m".repeat(2048)})),
            (
                "task_complete",
                json!({"name": "a", "revision": 4294967295u64}),
            ),
        ];
        for (op, args) in ok {
            assert_eq!(validate(op, args.clone()).unwrap(), args, "{op}");
        }
    }

    #[test]
    fn one_answer_names_every_problem_as_the_caller_calls_it() {
        let args = json!({"model": "-x", "extra": 1, "requestId": "q"});
        assert_eq!(
            validate("agent_spawn", args.clone()).unwrap_err(),
            "invalid_params: unexpected field: extra; name is required; brief is required; \
             model has unsupported characters"
        );
        let shout = |key: &str| key.to_uppercase();
        assert_eq!(
            check("agent_spawn", args, &shout).unwrap_err()[1..3],
            ["NAME is required", "BRIEF is required"]
        );
    }
}

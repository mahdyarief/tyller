use serde_json::{json, Value};
use tyller_control_protocol::public::agents::AGENT_OPS;

fn text(max: usize) -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": max })
}

fn placement() -> Value {
    json!({"type":"string","enum":["worktree","shared"],"description":"Local Git uses a separate worktree. Shared explicitly uses the Space folder. Pass target as a local branch for detached HEAD."})
}

fn provider() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "pattern": "^[a-z][a-z0-9-]*$",
        "description": "Agent name from the start text or an unknown_agent answer, such as claude or codex.",
    })
}

fn model() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "pattern": r"^[A-Za-z0-9._:/\[\]][A-Za-z0-9._:/\[\]-]*$",
        "description": "Omit it unless the person asked for a model: the agent then uses its own default. Else an exact name from the supplied list or from a refusal, never one from memory.",
    })
}

fn title() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 80,
        "description": "Short title shown in the Tasks list. Defaults to the first line of the brief.",
    })
}

fn new_worker() -> Value {
    json!({
        "type": "boolean",
        "description": "True only when a second worker of this agent is really wanted while one is free. Without it that spawn answers worker_free with the name to use.",
    })
}

mod questions;
use questions::*;

fn task_number() -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "maximum": 4294967295u32,
        "description": "Task number from task_create or task_list.",
    })
}

fn after() -> Value {
    json!({
        "type": "integer",
        "minimum": 0,
        "maximum": 4294967295u32,
        "description": "nextAfter of the answer before. Omit for the first one.",
    })
}

fn task_status() -> Value {
    json!({
        "type": "string",
        "enum": ["planned", "in_progress", "waiting", "needs_you", "done", "canceled"],
        "description": "planned (not started), in_progress (you are doing it), waiting (the coordinator must act, suggest a short reason in note), needs_you (the person must answer; add a note), done (you checked the result), canceled (dropped).",
    })
}

fn note() -> Value {
    json!({
        "type": "string",
        "maxLength": 240,
        "description": "One line of text, up to 240 characters, without control or direction characters.",
    })
}

fn links() -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "maxItems": 10,
        "items": text(300),
        "description": "Commits and pull requests of this task, added to those it has: a commit hash, #12, or the https address when it is in another repository. Save links before Done. Every PR in the Space repository must be verified merged at completion.",
    })
}

fn done_means() -> Value {
    json!({
        "type": "string",
        "maxLength": 240,
        "description": "Checks that prove a new task done, on one line. Without them the brief is used. Not used with task.",
    })
}

fn annotations(op: &str) -> Option<Value> {
    match op {
        "agent_list" | "agent_status" | "agent_wait" | "task_list" => {
            Some(json!({ "readOnlyHint": true }))
        }
        "agent_spawn" | "agent_assign" | "task_create" | "task_update" | "task_send"
        | "task_artifact" | "task_inbox" | "task_report" | "task_complete" => {
            Some(json!({ "destructiveHint": false, "openWorldHint": false }))
        }
        "agent_stop" => Some(json!({ "destructiveHint": true })),
        _ => None,
    }
}

pub(super) fn wait_tool() -> Value {
    json!({
        "name": "agent_wait",
        "description": "Wait until a worker's or task's status changes, or up to 50 seconds. Polls agent_list and, when offered, task_list. With changed false the answer is {changed, cursor} only, except that without a cursor it always carries all current agents and tasks and answers at once with changed true when a worker already reported, is complete or ended. With changed true and a cursor it carries only the agents and tasks changed since the cursor, the tasks of returned runs with their current revision, and a departed run as {runId, name, status: gone}; pass cursor as since next time. While work is left, next says what to do; do not end your turn before every worker has reported. Stops at once when the call is cancelled or the client closes the pipe.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "since": {
                    "type": "string",
                    "description": "Cursor returned by an earlier agent_wait. Omit to report the first change after the wait starts.",
                },
                "seconds": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 50,
                    "description": "Seconds to wait, from 1 to 50. Defaults to 50.",
                },
            },
            "required": [],
            "additionalProperties": false,
        },
        "annotations": annotations("agent_wait").unwrap_or_else(|| json!({})),
    })
}

mod coordinator;
pub(super) use coordinator::catalog_tool;

pub(super) fn tool(op: &str) -> Option<Value> {
    if !AGENT_OPS.contains(&op) {
        return None;
    }
    let (description, properties, required) = match op {
        "agent_list" => (
            "List the named workers in this workspace. lastOutputAt is when its terminal last printed; quiet only means that it prints nothing, not that it is done. free marks a finished worker that waits for its next task: give it one with agent_assign.",
            json!({}),
            json!([]),
        ),
        "agent_status" => (
            "Read a worker’s current status and its checkout (task, path, branch, base and state).",
            json!({ "name": text(64) }),
            json!(["name"]),
        ),
        "agent_spawn" => (
            "Propose one new named worker with its initial brief, a provider and an optional model. Give new work first to a free worker of that agent with agent_assign; spawn only when none is free, parts must run at the same time, the work needs a clean start, or the person asks for a new worker. Pass task to say which task it works on. Call once per worker to propose several; a person approves them before anything starts, so call agent_wait next and keep calling it until every worker has reported.",
            json!({
                "name": text(64),
                "title": title(),
                "provider": provider(),
                "model": model(),
                "brief": text(8192),
                "placement": placement(),
                "target": text(200),
                "task": task_number(),
                "doneMeans": done_means(),
                "requestId": text(128),
                "newWorker": new_worker(),
            }),
            json!(["name", "provider", "brief", "requestId"]),
        ),
        "agent_assign" => (
            "Give the next task to a worker you already have. It reuses the tab and name. Only a follow-up in the same checkout can continue its session; the answer says so. Pass task to add the run to that task.",
            json!({
                "name": text(64),
                "title": title(),
                "brief": text(8192),
                "placement": placement(),
                "target": text(200),
                "task": task_number(),
                "doneMeans": done_means(),
                "requestId": text(128),
            }),
            json!(["name", "brief", "requestId"]),
        ),
        "agent_stop" => (
            "Stop a named worker.",
            json!({ "name": text(64), "requestId": text(128) }),
            json!(["name", "requestId"]),
        ),
        "task_create" => (
            "Create a task for your plan with title, optional note, optional doneMeans (acceptance criteria) and requestId. With name and brief instead, it proposes a follow-up run for that worker; title is optional there and neither note nor doneMeans is accepted.",
            json!({
                "name": text(64),
                "title": title(),
                "brief": text(8192),
                "doneMeans": note(), "note": note(),
                "requestId": text(128),
            }),
            json!(["requestId"]),
        ),
        "task_update" => (
            "Update one task by number at its current revision with at least one of status, note, doneMeans, title or links. Use empty doneMeans to clear the criteria. Use status to say where the work is and when it needs the person. A stale revision answers stale_context with the current task as {task, revision, status}.",
            json!({
                "task": task_number(),
                "revision": revision(),
                "status": task_status(),
                "doneMeans": note(), "note": note(),
                "title": title(),
                "links": links(),
            }),
            json!(["task", "revision"]),
        ),
        "task_list" => (
            "List the open tasks and the 10 newest closed tasks in this Space with their status and revision. A long list comes in pages: while an answer has nextAfter, call again with it as after. A worker gets only its own task, with its whole brief, and the parts it started.",
            json!({ "after": after() }),
            json!([]),
        ),
        "task_inbox" => (
            "Read messages addressed to your own run.",
            json!({}),
            json!([]),
        ),
        "task_send" => (
            "Send inbox text to a run. For a directed question include questionRevision from the run. Escalate human decisions via task_update needs_you.",
            json!({"id":text(128),"requestId":text(128),"message":text(2048),"questionRevision":revision()}),
            json!(["id", "requestId", "message"]),
        ),
        "task_artifact" => (
            "Send a message to a worker by run ID with a file from the workspace folder.",
            json!({"id":text(128),"requestId":text(128),"message":text(2048),"artifact":text(1024)}),
            json!(["id", "requestId", "message", "artifact"]),
        ),
        "task_report" => (
            "Report progress, a question, done when you finished, or failed when you cannot go on, optionally with a result file, which must be in the workspace folder. Use done when the work is complete, with verified (how you checked each part of what done means) and files (the files you changed, or none), and unchecked for what you did not check; the coordinator checks it. For combined work report reviewResult for a review or passed and total for tests, including failures. For questions use recipient coordinator (falls back to person), or person for human decisions. Optional choices up to 80 bytes each and zero-based suggestedIndex never grant permissions.",
            json!({ "message": text(2048), "artifact": text(1024), "reviewResult":{"type":"string","enum":["passed","failed","unchecked"]},"passed":{"type":"integer","minimum":0,"maximum":4294967295u64},"total":{"type":"integer","minimum":0,"maximum":4294967295u64},"verified": text(1024), "unchecked": text(1024), "files": text(1024), "state": report_state(), "recipient":{"type":"string","enum":["coordinator","person"]},"choices":{"type":"array","minItems":1,"maxItems":4,"items":text(80)},"suggestedIndex":{"type":"integer","minimum":0,"maximum":3} }),
            json!(["message"]),
        ),
        "task_complete" => (
            "Mark a named worker's task complete at its current revision.",
            json!({ "name": text(64), "revision": revision() }),
            json!(["name", "revision"]),
        ),
        _ => unreachable!("AGENT_OPS covers every handled operation"),
    };
    let mut tool = json!({
        "name": op,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
    });
    if let Some(annotations) = annotations(op) {
        tool["annotations"] = annotations;
    }
    Some(tool)
}

#[cfg(test)]
mod schema_tests;

#[cfg(test)]
mod tests {
    use super::schema_tests::{max_len, optional};
    use super::*;
    use tyller_control_protocol::public::agents::validate;

    const FIELDS: [(&str, &[&str]); 13] = [
        ("agent_list", &[]),
        ("agent_status", &["name"]),
        ("agent_spawn", &["name", "provider", "brief", "requestId"]),
        ("agent_assign", &["name", "brief", "requestId"]),
        ("agent_stop", &["name", "requestId"]),
        ("task_create", &["requestId"]),
        ("task_update", &["task", "revision"]),
        ("task_list", &[]),
        ("task_inbox", &[]),
        ("task_send", &["id", "requestId", "message"]),
        ("task_artifact", &["id", "requestId", "message", "artifact"]),
        ("task_report", &["message"]),
        ("task_complete", &["name", "revision"]),
    ];

    fn sample(op: &str, fields: &[&str]) -> Value {
        let mut object = serde_json::Map::new();
        for field in fields {
            let value = match *field {
                "revision" => json!(0),
                "task" => json!(1),
                _ => json!("x"),
            };
            object.insert((*field).to_string(), value);
        }
        let extra = match op {
            // The new task_create form needs a title beside requestId.
            "task_create" => Some(("title", json!("title"))),
            // task_update needs one of status, note, doneMeans or title beside task and revision.
            "task_update" => Some(("status", json!("planned"))),
            _ => None,
        };
        if let Some((key, value)) = extra {
            object.insert(key.to_string(), value);
        }
        Value::Object(object)
    }

    #[test]
    fn only_agent_ops_have_tool_schemas() {
        assert_eq!(FIELDS.len(), AGENT_OPS.len());
        for op in ["run_command", "get_context", "open_file", "", "AGENT_OPS"] {
            assert!(tool(op).is_none(), "{op}");
        }
    }

    #[test]
    fn every_schema_matches_validation_fields_and_bounds() {
        for (op, fields) in FIELDS {
            assert!(AGENT_OPS.contains(&op), "{op}");
            let schema = tool(op).unwrap_or_else(|| panic!("{op}: missing tool"));
            assert_eq!(schema["name"], op);
            assert!(
                schema["description"]
                    .as_str()
                    .is_some_and(|d| !d.is_empty()),
                "{op}"
            );
            let input = &schema["inputSchema"];
            assert_eq!(input["type"], "object", "{op}");
            assert_eq!(input["additionalProperties"], false, "{op}");
            assert_eq!(input["required"], json!(fields), "{op}");
            let properties = input["properties"].as_object().expect("properties");
            let optional = optional(op);
            let optional = optional.as_object().unwrap();
            assert_eq!(properties.len(), fields.len() + optional.len(), "{op}");
            for (field, schema) in optional {
                assert_eq!(properties.get(field), Some(schema), "{op}: {field}");
            }
            for field in fields {
                let property = properties
                    .get(*field)
                    .unwrap_or_else(|| panic!("{op}: {field}"));
                if *field == "revision" {
                    assert_eq!(property, &revision(), "{op}");
                } else if *field == "task" {
                    assert_eq!(property, &task_number(), "{op}");
                } else if *field == "provider" {
                    assert_eq!(property, &provider(), "{op}");
                } else {
                    let max = max_len(field).unwrap_or_else(|| panic!("{op}: unknown {field}"));
                    assert_eq!(property, &text(max), "{op}: {field}");
                }
            }
        }
    }

    fn cli_params(words: &[String]) -> Result<Value, String> {
        match crate::agent_cli::parse(words)? {
            crate::agent_cli::Parsed::Call(_, params) => Ok(params),
            crate::agent_cli::Parsed::Help(command) => Err(command),
        }
    }

    #[test]
    fn spawn_arguments_match_between_mcp_and_cli() {
        let properties = tool("agent_spawn").unwrap()["inputSchema"]["properties"].clone();
        let cases = [
            vec![("provider", "claude"), ("model", "opus")],
            vec![("provider", "codex"), ("model", "gpt-5")],
            vec![],
            vec![("provider", "claude"), ("model", "-opus")],
            vec![("provider", "claude"), ("model", "a b")],
            vec![("provider", "commandcode")],
            vec![("provider", "Not An Id")],
            vec![("provider", "claude"), ("title", "Short title")],
            vec![("provider", "claude"), ("task", "3")],
        ];
        for extra in cases {
            let mut words = ["agent", "spawn"].map(String::from).to_vec();
            let mut args = serde_json::Map::new();
            for (key, value) in [("name", "w"), ("brief", "b"), ("requestId", "q")]
                .into_iter()
                .chain(extra)
            {
                assert!(properties.get(key).is_some(), "{key}");
                let flag = match key {
                    "name" => "--tab".to_string(),
                    "requestId" => "--request-id".to_string(),
                    _ => format!("--{key}"),
                };
                words.extend([flag, value.to_string()]);
                let json = if key == "task" {
                    json!(value.parse::<u32>().unwrap())
                } else {
                    json!(value)
                };
                args.insert(key.to_string(), json);
            }
            let mcp = validate("agent_spawn", Value::Object(args));
            let cli = cli_params(&words);
            // The CLI says the same in the words of its options.
            assert_eq!(cli.is_err(), mcp.is_err(), "{words:?}");
            assert_eq!(cli.ok(), mcp.ok(), "{words:?}");
        }
    }

    #[test]
    fn report_state_matches_between_mcp_and_cli() {
        let properties = tool("task_report").unwrap()["inputSchema"]["properties"].clone();
        assert!(properties.get("state").is_some());
        for state in ["progress", "question", "failed", "done"] {
            let words: Vec<String> = ["task", "report", "--message", "m", "--state", state]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let mcp = validate("task_report", json!({"message": "m", "state": state}));
            let cli = cli_params(&words);
            assert_eq!(cli.is_ok(), mcp.is_ok(), "{state}");
            assert_eq!(cli, mcp, "{state}");
        }
    }

    #[test]
    fn schema_required_fields_are_accepted_and_each_one_is_required() {
        for (op, fields) in FIELDS {
            let args = sample(op, fields);
            assert_eq!(validate(op, args.clone()).unwrap(), args, "{op}");
            // Without a provider the host answers with the names it can use.
            for missing in fields.iter().filter(|field| **field != "provider") {
                let mut object = args.as_object().unwrap().clone();
                object.remove(*missing);
                let error = validate(op, Value::Object(object)).unwrap_err();
                assert!(error.starts_with("invalid_params:"), "{op}: {error}");
            }
        }
    }

    #[test]
    fn wait_and_task_update_descriptions_explain_changes_and_a_stale_revision() {
        let wait = wait_tool()["description"].as_str().unwrap().to_string();
        assert!(wait.contains("{changed, cursor}"), "{wait}");
        assert!(wait.contains("changed since the cursor"), "{wait}");
        assert!(wait.contains("without a cursor"), "{wait}");
        assert!(wait.contains("{runId, name, status: gone}"), "{wait}");
        assert!(wait.contains("current revision"), "{wait}");
        assert!(
            wait.contains("do not end your turn before every worker has reported"),
            "{wait}"
        );
        let spawn = tool("agent_spawn").unwrap()["description"].to_string();
        assert!(
            spawn.contains("call agent_wait next and keep calling it"),
            "{spawn}"
        );
        let update = tool("task_update").unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(update.contains("stale_context"), "{update}");
        assert!(update.contains("{task, revision, status}"), "{update}");
    }

    #[test]
    fn tools_carry_honest_annotations() {
        for op in ["agent_list", "agent_status", "agent_wait", "task_list"] {
            let annotations =
                annotations(op).unwrap_or_else(|| panic!("{op}: missing annotations"));
            assert_eq!(annotations, json!({ "readOnlyHint": true }), "{op}");
        }
        for op in [
            "agent_spawn",
            "agent_assign",
            "task_create",
            "task_update",
            "task_send",
            "task_artifact",
            "task_inbox",
            "task_report",
            "task_complete",
        ] {
            let annotations =
                annotations(op).unwrap_or_else(|| panic!("{op}: missing annotations"));
            assert_eq!(
                annotations,
                json!({ "destructiveHint": false, "openWorldHint": false }),
                "{op}"
            );
        }
        let stop = annotations("agent_stop").unwrap();
        assert_eq!(stop, json!({ "destructiveHint": true }));
        for op in AGENT_OPS {
            let tool = tool(op).unwrap();
            assert!(tool.get("annotations").is_some(), "{op}");
            assert!(annotations(op).is_some(), "{op}");
        }
        assert!(annotations("get_context").is_none());
        let wait = wait_tool();
        assert_eq!(wait["name"], "agent_wait");
        assert_eq!(wait["annotations"], json!({ "readOnlyHint": true }));
        assert_eq!(wait["inputSchema"]["additionalProperties"], false);
        assert_eq!(wait["inputSchema"]["required"], json!([]));
        assert_eq!(wait["inputSchema"]["properties"]["seconds"]["maximum"], 50);
        assert_eq!(wait["inputSchema"]["properties"]["seconds"]["minimum"], 1);
    }
}

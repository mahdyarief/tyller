use super::*;
use tyller_control_protocol::bot::flow;

fn texts(fields: &[(&str, usize)], more: Value) -> Value {
    let mut properties = more;
    for (name, max) in fields {
        properties[*name] = text(*max);
    }
    let required: Vec<_> = properties
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys().cloned())
        .collect();
    json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
}

fn kind() -> Value {
    json!({"type":"string","enum":flow::KINDS,"description":"feature: something new or an improvement, needs plan. fix: a bug or small correction. risky_fix: a fix that another worker should review. question: a question or study, no phases."})
}

fn test_policy() -> Value {
    json!({"type":"string","enum":flow::TEST_POLICIES,"description":"Choose when creating a phased task. must_pass (default) requires all tests to pass and a nonzero total. Use investigation for reporting findings even when tests fail. Use not_applicable only when tests do not apply, with zero counts and the reason in summary.unchecked. Never relax a recorded requirement at closure."})
}

fn plan() -> Value {
    let part = texts(&flow::PART, json!({}));
    let mut plan = texts(
        &flow::PLAN,
        json!({"parts":{"type":"array","minItems":1,"maxItems":flow::MAX_PARTS,"items":part}}),
    );
    plan["description"] = json!("For kind feature, before any worker starts, in the owner's language. parts: the work, the worker or agent that does it, and its files or folders. verify: how the result is checked. Save changes before done, then review and test again.");
    plan
}

fn summary() -> Value {
    let list = |least: usize, most: usize, max: usize| json!({"type":"array","minItems":least,"maxItems":most,"items":text(max)});
    let count = json!({"type":"integer","minimum":0});
    let mut summary = texts(
        &flow::SUMMARY,
        json!({
            "parts":list(1, flow::MAX_PARTS, flow::HOW), "files":list(0, flow::MAX_FILES, flow::FILE),
            "passed":count, "total":count
        }),
    );
    summary["description"] = json!("Required with done for feature, fix and risky_fix, in the owner's language. done: what was done. parts: how, one line per part of the plan in its order. files: what changed. passed and total: the tests of the last run, 0 and 0 for untested work never proves a pass. unchecked: what nobody checked, or that nothing is left. Tyller adds who ran the tests.");
    summary
}

pub(in super::super) fn catalog_tool(op: &str, bot: bool) -> Option<Value> {
    if !bot {
        return tool(op);
    }
    if op == "ask_owner" {
        let mut reason = text(240);
        reason["description"] =
            json!("One short reason: what blocks it and why the first choice is best.");
        return Some(json!({
            "name": op,
            "description": "Ask only for decisions the owner must make. For related decisions use question as the heading, questions for 1 to 4 independent rows with stable ids. Put options on each row only. Set multiple to pick several, allowText to permit a written alternative. On revision resend the whole group with the same ids, heading and context to keep unchanged answers. Start independent authorized work first. Supply task for existing work. A new ask replaces its open question. For an independent decision omit task and supply title and doneMeans. Give one short reason in context. Give two to four real choices, best first, with its exact label in recommended. Omit choices for a missing fact and never add Other. For a new choice arising from verified completion use task_update instead.",
            "inputSchema": {
                "type":"object", "additionalProperties":false,
                "required":["context","question"],
                "properties":{
                    "context":reason, "question":text(140),
                    "questions":{"type":"array","minItems":1,"maxItems":tyller_control_protocol::bot::questions::MAX_QUESTIONS,
                        "items":{"type":"object","additionalProperties":false,"required":["id","question"],
                            "properties":{
                                "id":{"type":"string","pattern":"^[A-Za-z0-9_-]{1,32}$"},
                                "question":text(140), "detail":text(240),
                                "choices":{"type":"array","maxItems":4,"uniqueItems":true,"items":text(80)},
                                "recommended":text(80), "multiple":{"type":"boolean"}, "allowText":{"type":"boolean"}
                            }
                        }
                    },
                    "choices":{"type":"array","maxItems":4,"uniqueItems":true,"items":text(80)},
                    "recommended":text(80), "task":task_number(), "title":text(80), "doneMeans":text(240)
                }
            },
            "annotations":annotations("task_update")
        }));
    }
    let mut entry = tool(op)?;
    if matches!(op, "agent_spawn" | "agent_assign") {
        entry["inputSchema"]["properties"]["brief"]["description"] = json!(
            "The whole task for a worker that knows nothing else. Start with the exact Space-relative repository folder from the original request, even after a short approval. Then give the goal, the scope and files, the facts it needs, the checks to run, the authorized actions and what it must not do. Tyller adds who it is, its task number, the other workers, doneMeans and how to report."
        );
    }
    if matches!(op, "agent_spawn" | "agent_assign") {
        let fields = &mut entry["inputSchema"]["properties"];
        fields["phase"] = json!({"type":"string","enum":flow::PHASES,"description":"What this worker does for the task. execute is the default. review and test need a worker that did not do the work."});
        fields["kind"] = kind();
        fields["testPolicy"] = test_policy();
        fields["kind"]["description"] = json!("Only without task: fix, risky_fix or question. A feature needs task_create with its plan first.");
    }
    if op == "agent_spawn" {
        entry["inputSchema"]["properties"]["switch"] = json!({"type":"string","enum":flow::SWITCHES,"description":"Only when the owner explicitly asked to replace the worker that has this task now. Never for a preferred agent for later work. Needs task, provider and a brief of at most 7500 characters. Tyller ends the old worker itself, waits until its process is gone and then starts this one, so nobody presses Stop. safe waits until the old one has reported or ended its turn. now is for an owner who said not to wait: its unfinished step can be lost."});
    }
    match op {
        "agent_spawn" => entry["description"] = json!("Propose a worker for repository, command, git, PR, web or long work. Include provider, goal, relative folder, checks and authorized actions. Without task it creates one from title and doneMeans. Reuse free workers via agent_assign. Up to four independent proposals. A request without brief or doneMeans is refused with what is missing. Report status and stop. Never poll. If the answer is waiting_paste, give the owner the returned prompt unchanged."),
        "agent_assign" => entry["description"] = json!("Give a worker of yours its next task, by name. In a review of one task it always goes to the worker that reported. outcome is resume (same conversation), fresh (new one with the last report quoted) or blocked with a reason. When the criteria change, save them with task_update first."),
        "task_create" => {
            entry["inputSchema"]["properties"] = json!({
                "title":text(80), "note":note(), "doneMeans":note(),
                "requestId":text(128), "parentTask":task_number(), "kind":kind(), "plan":plan(), "testPolicy":test_policy()
            });
            entry["inputSchema"]["required"] = json!(["title","doneMeans","requestId"]);
            entry["description"] = json!("Create one task per accepted piece of work before it starts, with title, kind, doneMeans and requestId, and for a feature its plan. Only a part with parentTask needs no kind. Follow-ups reuse their task. No task for plain questions. Only split steps use parentTask.");
        }
        "task_update" => {
            let fields = &mut entry["inputSchema"]["properties"];
            fields["nextSteps"] = json!({
                "type":"array","maxItems":3,"uniqueItems":true,"items":text(80),
                "description":"Only with done, when the result opens work not yet authorized (a study, audit, plan or review, or listed leftovers): 1-3 concrete next tasks from the result in the owner's language, best next action first. Never invent one or add stopping: the owner always gets it."
            });
            fields["kind"] = kind();
        fields["testPolicy"] = test_policy();
            fields["plan"] = plan();
            fields["summary"] = summary();
            fields["remindIn"] = json!({"type":"integer","minimum":0,"maximum":129600});
            fields["remindWhy"] = text(140);
            fields["why"] = text(240);
            fields["why"]["description"] = json!("With nextSteps: a short reason for the first one.");
            entry["description"] = json!("Update one task at its current revision. For verified done send summary, or for a question the result, checks and gaps in note, and actual commit or PR links. Close it yourself. Include a linked follow-up decision in the same update, with nextSteps and why, only when further work needs a choice. Never request generic acceptance. Waiting for something outside: status waiting, what for in note, remindIn (minutes) and remindWhy. Tyller wakes you once. Use task_wait separately for passive checks when offered. On any other open status remindIn reminds the owner instead. remindIn 0 cancels.");
        }
        "task_send" => entry["description"] = json!("Send inbox text to a worker that still works. One that has reported needs agent_assign. Include questionRevision for directed replies."),
        _ => {}
    }
    Some(entry)
}

#[test]
fn only_the_private_catalog_offers_owner_decisions() {
    assert!(catalog_tool("ask_owner", false).is_none());
    let ask = catalog_tool("ask_owner", true).unwrap();
    assert_eq!(
        ask["inputSchema"]["required"],
        json!(["context", "question"])
    );
    assert_eq!(ask["inputSchema"]["properties"]["choices"]["maxItems"], 4);
    let rows = &ask["inputSchema"]["properties"]["questions"];
    assert_eq!(rows["maxItems"], 4);
    assert_eq!(rows["items"]["required"], json!(["id", "question"]));
    assert_eq!(rows["items"]["properties"]["multiple"]["type"], "boolean");
    let description = ask["description"].as_str().unwrap();
    for part in [
        "independent authorized work first",
        "exact label",
        "never add Other",
        "use task_update instead",
    ] {
        assert!(description.contains(part), "{part}");
    }
    let fields = |op, bot| catalog_tool(op, bot).unwrap()["inputSchema"]["properties"].clone();
    for field in ["question", "choices", "recommended"] {
        assert!(fields("task_update", true)[field].is_null(), "{field}");
    }
    for field in ["nextSteps", "why"] {
        assert!(fields("task_update", true)[field].is_object(), "{field}");
        assert!(fields("task_update", false)[field].is_null(), "{field}");
        assert!(fields("task_create", true)[field].is_null(), "{field}");
    }
    for (op, own) in [
        ("task_create", &["kind", "plan", "testPolicy"][..]),
        ("task_update", &["kind", "plan", "summary", "testPolicy"]),
        ("agent_spawn", &["kind", "phase", "testPolicy", "switch"]),
        ("agent_assign", &["kind", "phase", "testPolicy"]),
    ] {
        for field in own {
            assert!(fields(op, true)[field].is_object(), "{op} {field}");
            assert!(fields(op, false)[field].is_null(), "{op} {field}");
        }
    }
    assert_eq!(
        fields("task_create", true)["testPolicy"]["enum"],
        json!(flow::TEST_POLICIES)
    );
    let summary = &fields("task_update", true)["summary"];
    assert_eq!(summary["required"].as_array().unwrap().len(), 6);
    for op in ["task_create", "task_update"] {
        assert!(fields(op, true)["name"].is_null() && fields(op, true)["brief"].is_null());
    }
    assert!(
        catalog_tool("task_create", false).unwrap()["inputSchema"]["properties"]["brief"]
            .is_object()
    );
}

#[test]
fn coordinator_briefs_identify_the_repository_for_new_and_reused_workers() {
    for op in ["agent_spawn", "agent_assign"] {
        let entry = catalog_tool(op, true).unwrap();
        let brief = &entry["inputSchema"]["properties"]["brief"];
        assert!(brief["description"]
            .as_str()
            .unwrap()
            .contains("repository folder"));
        assert_eq!(brief["maxLength"], 8192);
    }
}

use super::*;

pub(in super::super) fn catalog_tool(op: &str, bot: bool) -> Option<Value> {
    if !bot {
        return tool(op);
    }
    if op == "ask_owner" {
        return Some(json!({
            "name": op,
            "description": "Ask the owner one decision only they can make. Start independent authorized work first, then pause only what depends on the answer. Send 2-4 real choices as buttons, best first, recommended as its exact label and why in context. Omit choices for a missing fact and never add Other: the owner always gets it last. Never ask to accept checked work: task_update done closes it, with nextSteps for new work. Supply task for existing work: a new question replaces its open one. Otherwise this creates a task, optionally with title and doneMeans.",
            "inputSchema": {
                "type":"object", "additionalProperties":false,
                "required":["context","question"],
                "properties":{
                    "context":text(240), "question":text(140),
                    "choices":choices(),
                    "recommended":text(80), "task":task_number(), "title":text(80), "doneMeans":text(240)
                }
            },
            "annotations":annotations("task_update")
        }));
    }
    let mut entry = tool(op)?;
    if matches!(op, "agent_spawn" | "agent_assign") {
        entry["inputSchema"]["properties"]["brief"]["description"] = json!(
            "Start with the exact Space-relative repository folder from the original request, even after a short approval. Include the goal, checks and authorized actions."
        );
    }
    match op {
        "agent_spawn" => entry["description"] = json!("Propose a worker for repository, command, git, PR, web or long work. Include provider, goal, relative folder, checks and authorized actions. Without task it creates one from title and doneMeans. Reuse free workers via agent_assign. Up to four independent proposals. Report status and stop. Never poll. An agent whose prompt the owner pastes (Freebuff) is assigned the same way: Tyller opens its tab and types nothing. Give the owner the returned prompt unchanged. After an approval it is on the task card and in agent_status."),
        "task_create" => {
            entry["inputSchema"]["properties"] = json!({
                "title":text(80), "note":note(), "doneMeans":note(),
                "requestId":text(128), "parentTask":task_number()
            });
            entry["inputSchema"]["required"] = json!(["title","doneMeans","requestId"]);
            entry["description"] = json!("Create one task per accepted piece of work before it starts, with title, doneMeans and requestId. Follow-ups reuse their task. No task for plain questions. Only split steps use parentTask.");
        }
        "task_update" => {
            let fields = &mut entry["inputSchema"]["properties"];
            fields["nextSteps"] = json!({
                "type":"array","maxItems":3,"uniqueItems":true,"items":text(80),
                "description":"Only with done, when the result opens work not yet authorized (a study, audit, plan or review, or listed leftovers): 1-3 concrete next tasks from the result in the owner's language, best next action first. Never invent one or add stopping: the owner always gets it."
            });
            fields["why"] = text(240);
            fields["why"]["description"] = json!("With nextSteps: a short reason for the first one.");
            // A report review has no ask_owner, so it asks here.
            fields["question"] = text(140);
            fields["question"]["description"] = json!("With needs_you: one decision only the owner can make, the reason in note.");
            fields["choices"] = choices();
            fields["recommended"] = text(80);
            entry["description"] = json!("Update at the current revision. Send done yourself once the evidence meets doneMeans, with result, checks and gaps in note, and its commits and pull request in links. Never send it while a check is missing, and never ask the owner to accept. nextSteps asks one linked question about new work; a pick there is the go for it.");
        }
        "task_send" => entry["description"] = json!("Send inbox text to a worker that still works. One that has reported needs agent_assign. Include questionRevision for directed replies."),
        _ => {}
    }
    Some(entry)
}

fn choices() -> Value {
    json!({"type":"array","maxItems":4,"uniqueItems":true,"items":text(80)})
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
    let description = ask["description"].as_str().unwrap();
    assert!(description.contains("independent authorized work first"));
    assert!(description.contains("exact label") && !description.contains("and stop"));
    assert!(description.contains("never add Other") && description.contains("nextSteps"));
    let fields = |op, bot| catalog_tool(op, bot).unwrap()["inputSchema"]["properties"].clone();
    for field in ["nextSteps", "why", "question", "choices", "recommended"] {
        assert!(fields("task_update", true)[field].is_object(), "{field}");
        assert!(fields("task_update", false)[field].is_null(), "{field}");
        assert!(fields("task_create", true)[field].is_null(), "{field}");
    }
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

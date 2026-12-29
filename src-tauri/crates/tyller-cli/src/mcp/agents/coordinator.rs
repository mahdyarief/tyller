use super::*;

pub(in super::super) fn catalog_tool(op: &str, bot: bool) -> Option<Value> {
    if !bot {
        return tool(op);
    }
    if op == "ask_owner" {
        return Some(json!({
            "name": op,
            "description": "Ask the owner one decision only they can make. Start independent authorized work first, then pause only what depends on the answer. Send 2-4 real choices as buttons, best first, recommended as its exact label and why in context. Omit choices for a missing fact and never add Other: the owner always gets it last. To confirm checked work use task_update done instead. For the next step after a confirmed task omit task and give title and doneMeans. Supply task for existing work: a new question replaces its open one. Otherwise this creates a task, optionally with title and doneMeans.",
            "inputSchema": {
                "type":"object", "additionalProperties":false,
                "required":["context","question"],
                "properties":{
                    "context":text(240), "question":text(140),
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
            "Start with the exact Space-relative repository folder from the original request, even after a short approval. Include the goal, checks and authorized actions."
        );
    }
    match op {
        "agent_spawn" => entry["description"] = json!("Propose a worker for repository, command, git, PR, web or long work. Include provider, goal, relative folder, checks and authorized actions. Without task it creates one from title and doneMeans. Reuse free workers via agent_assign. Up to four independent proposals. Report status and stop. Never poll. An agent whose prompt the owner pastes (Freebuff) is assigned the same way: Tyller opens its tab and types nothing. Give the owner the returned prompt unchanged. After an approval it is on the task card and in agent_status."),
        "agent_assign" => entry["description"] = json!("Give a worker of yours its next task, by name. In a review of one task it always goes to the worker that reported. outcome is resume (same conversation), fresh (new one with the last report quoted) or blocked with a reason."),
        "task_create" => {
            entry["inputSchema"]["properties"] = json!({
                "title":text(80), "note":note(), "doneMeans":note(),
                "requestId":text(128), "parentTask":task_number()
            });
            entry["inputSchema"]["required"] = json!(["title","doneMeans","requestId"]);
            entry["description"] = json!("Create one task per accepted piece of work before it starts, with title, doneMeans and requestId. Follow-ups reuse their task. No task for plain questions. Only split steps use parentTask.");
        }
        "task_update" => {
            entry["inputSchema"]["properties"]["remindIn"] =
                json!({"type":"integer","minimum":0,"maximum":129600});
            entry["inputSchema"]["properties"]["remindWhy"] = text(140);
            entry["description"] = json!("Update at the current revision. Before delivering work send done with result, checks and gaps in note, and its commits and pull request in links. Owners confirm root results. Waiting for something outside: status waiting with remindIn (minutes) and remindWhy. Tyller then reminds the owner once, and nobody watches in between, so never promise more. remindIn 0 cancels.");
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
    let description = ask["description"].as_str().unwrap();
    assert!(description.contains("independent authorized work first"));
    assert!(description.contains("exact label") && !description.contains("and stop"));
    assert!(description.contains("never add Other") && description.contains("omit task"));
    for field in ["name", "brief", "question", "choices", "recommended"] {
        for op in ["task_create", "task_update"] {
            let schema = catalog_tool(op, true).unwrap();
            assert!(schema["inputSchema"]["properties"].get(field).is_none());
        }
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

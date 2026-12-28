use super::*;

pub(in super::super) fn catalog_tool(op: &str, bot: bool) -> Option<Value> {
    if !bot {
        return tool(op);
    }
    if op == "ask_owner" {
        return Some(json!({
            "name": op,
            "description": "Ask the owner for a decision and stop. Send choices as buttons and recommended as an exact label. Supply task for existing work. Otherwise this creates a task, optionally with title and doneMeans.",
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
    match op {
        "agent_spawn" => entry["description"] = json!("Propose one named worker with provider and brief. Reuse a free worker with agent_assign where possible. Propose independent jobs together (up to four). Report what started or needs approval and end the turn. Worker reports trigger review when enabled. Never poll."),
        "task_create" => {
            entry["inputSchema"]["properties"] = json!({
                "title":text(80), "note":note(), "doneMeans":note(),
                "requestId":text(128), "parentTask":task_number()
            });
            entry["inputSchema"]["required"] = json!(["title","requestId"]);
            entry["description"] = json!("Create work with title, doneMeans and requestId. Only split steps use parentTask.");
        }
        "task_update" => entry["description"] = json!("Update at the current revision. Before delivering work send done with result, checks and gaps in note. Owners confirm root results."),
        "task_send" => entry["description"] = json!("Send inbox text to a run. Include questionRevision for directed replies."),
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

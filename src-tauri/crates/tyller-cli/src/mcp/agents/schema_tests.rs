use super::*;

pub(super) fn max_len(field: &str) -> Option<usize> {
    match field {
        "name" => Some(64),
        "id" | "requestId" => Some(128),
        "artifact" => Some(1024),
        "brief" => Some(8192),
        "message" => Some(2048),
        _ => None,
    }
}

pub(super) fn optional(op: &str) -> Value {
    match op {
        "agent_spawn" => json!({
            "title": title(), "model": model(), "task": task_number(), "doneMeans": done_means(),
            "placement":placement(),"target":text(200),"newWorker": new_worker()
        }),
        "agent_assign" => {
            json!({ "title": title(), "task": task_number(), "doneMeans": done_means(),"placement":placement(),"target":text(200) })
        }
        "task_create" => json!({
            "name": text(64), "title": title(), "brief": text(8192), "doneMeans": note(), "note": note()
        }),
        "task_update" => json!({
            "status": task_status(), "doneMeans": note(), "note": note(), "title": title(),
            "links": links()
        }),
        "task_list" => json!({ "after": after() }),
        "task_send" => json!({"questionRevision":revision()}),
        "task_report" => {
            json!({ "artifact": text(1024), "reviewResult":{"type":"string","enum":["passed","failed","unchecked"]},"passed":{"type":"integer","minimum":0,"maximum":4294967295u64},"total":{"type":"integer","minimum":0,"maximum":4294967295u64},"verified": text(1024), "unchecked": text(1024), "files": text(1024), "state": report_state(), "recipient":{"type":"string","enum":["coordinator","person"]},"choices":{"type":"array","minItems":1,"maxItems":4,"items":text(80)},"suggestedIndex":{"type":"integer","minimum":0,"maximum":3} })
        }
        _ => json!({}),
    }
}

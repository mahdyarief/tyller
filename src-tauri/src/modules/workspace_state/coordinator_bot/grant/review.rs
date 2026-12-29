use super::*;

pub(super) fn prepare(
    app: &AppHandle,
    identity: &VerifiedConnection,
    op: &str,
    input: Value,
) -> Result<Value, String> {
    let mut args = bot::validate_task(op, input)?;
    if op == "ask_owner" {
        if args.get("task").is_none() {
            check(app, identity, &identity.key, ReadTool::TaskCreate)?;
        }
        // Retries in this turn replay the same card. A later turn can ask again.
        args["requestId"] =
            super::super::super::worker_request::fingerprint((&identity.key.turn, &args))?.into();
        args["status"] = "needs_you".into();
    }
    Ok(args)
}

pub(super) fn restrict(
    identity: &VerifiedConnection,
    tool: ReadTool,
    args: &Value,
) -> Result<Option<(u32, String)>, String> {
    let review = identity
        .entries
        .lock()
        .map_err(|_| DENIED)?
        .0
        .get(&identity.key.space.id)
        .filter(|e| identity.matches(e))
        .ok_or(DENIED)?
        .grant
        .review
        .clone();
    if let Some((task, run)) = &review {
        let valid = match tool {
            ReadTool::TaskList => true,
            ReadTool::TaskSend => args["id"] == *run,
            ReadTool::TaskUpdate => {
                args["task"] == *task
                    && args.get("title").is_none()
                    && match args.get("status").and_then(Value::as_str) {
                        Some(status) => matches!(status, "done" | "needs_you"),
                        None => args.get("doneMeans").is_some(),
                    }
            }
            // The worker of this task or another idle one, by name.
            ReadTool::AgentAssign => args["task"] == *task && args.get("title").is_none(),
            ReadTool::AgentSpawn => args["task"] == *task && args["newWorker"] == true,
            _ => false,
        };
        if !valid {
            return Err(DENIED.into());
        }
    }
    Ok(review)
}

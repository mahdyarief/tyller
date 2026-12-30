use super::*;

pub(super) fn prepare(
    app: &AppHandle,
    identity: &VerifiedConnection,
    op: &str,
    input: Value,
) -> Result<Value, String> {
    let mut args = bot::validate_task(op, input)?;
    // Before the receipt, so the corrected request may keep its id.
    worker_host::check_asked_model(app, &identity.key.space.id, op, &args)?;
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
    args: &mut Value,
    after_part: impl FnOnce(u32) -> Option<u32>,
) -> Result<Bound, String> {
    let entries = identity.entries.lock().map_err(|_| DENIED)?;
    let grant = &entries
        .0
        .get(&identity.key.space.id)
        .filter(|e| identity.matches(e))
        .ok_or(DENIED)?
        .grant;
    let (mut review, about) = (grant.review.clone(), grant.about);
    drop(entries);
    // It closed the last part of a task, and that task is what it goes on with.
    if let Some(parent) = review.as_ref().and_then(|(task, _)| after_part(*task)) {
        let named = args.get("task").or(args.get("id"));
        if named.is_none() || args["task"] == parent {
            review = Some((parent, String::new()));
        }
    }
    if let Some((task, run)) = &review {
        let valid = match tool {
            ReadTool::TaskList | ReadTool::AgentStatus => true,
            ReadTool::TaskSend => args["id"] == *run,
            ReadTool::TaskUpdate => {
                args["task"] == *task
                    && args.get("title").is_none()
                    && match args.get("status").and_then(Value::as_str) {
                        Some("waiting") => args["remindIn"].as_u64().is_some_and(|n| n > 0),
                        // Nobody ever had it, so its check may leave it for later.
                        Some("planned") => run.is_empty(),
                        Some(status) => matches!(status, "done" | "needs_you"),
                        None => ["doneMeans", "kind", "plan"]
                            .iter()
                            .any(|key| args.get(key).is_some()),
                    }
            }
            ReadTool::AgentAssign => args["task"] == *task && args.get("title").is_none(),
            ReadTool::AgentSpawn => args["task"] == *task && args["newWorker"] == true,
            _ => false,
        };
        if !valid {
            return Err(scope(*task));
        }
        // The host names the worker. Its name can belong to another one by now.
        if matches!(tool, ReadTool::AgentAssign) && !run.is_empty() {
            args["reviewedRun"] = run.as_str().into();
        }
    }
    Ok((review, about))
}

fn scope(task: u32) -> String {
    format!(
        "review_scope:This turn reviews only task #{task}. Nothing was done. Use that number and \
         its own worker, and only the fields a review may change. Other work needs a message of \
         the owner."
    )
}

/// A review reads its own task and the workers of that task.
pub(super) fn keep(review: Option<&(u32, String)>, value: &mut Value) -> Result<(), String> {
    let Some((task, _)) = review else {
        return Ok(());
    };
    if let Some(tasks) = value["tasks"].as_array_mut() {
        tasks.retain(|t| t["id"] == *task);
        return Ok(());
    }
    (value["task"] == *task)
        .then_some(())
        .ok_or_else(|| scope(*task))
}

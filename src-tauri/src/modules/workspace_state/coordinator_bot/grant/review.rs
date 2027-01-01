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
        .get(&identity.key)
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
        if args.get("switch").is_some() {
            return Err(format!("switch_needs_owner:Nothing was stopped. A review never replaces a worker that still runs. Ask the owner about task #{task} with ask_owner. Their answer can"));
        }
        let valid = match tool {
            ReadTool::TaskList | ReadTool::AgentStatus | ReadTool::RequestStatus => true,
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
        "review_scope:This turn reviews only task #{task}. Nothing was done. Send \
         the step again in this turn with task {task}, without title, and with only what a \
         review may change. When the evidence meets the criteria, send task_update with status \
         done. Other work needs a message of the owner."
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

impl VerifiedConnection {
    /// Remembers what the turn was refused, for the next check of the task.
    pub(crate) fn heard(&self, tool: &str, named: Option<u32>, refused: Option<&str>) {
        let writes = matches!(
            ReadTool::parse(tool),
            Ok(ReadTool::TaskCreate
                | ReadTool::TaskUpdate
                | ReadTool::AgentSpawn
                | ReadTool::AgentAssign
                | ReadTool::TaskSend
                | ReadTool::Direct)
        );
        if !writes {
            return;
        }
        let own = self.entries.lock().ok().and_then(|entries| {
            let grant = &entries.0.get(&self.key)?.grant;
            let review = grant.review.as_ref().map(|(task, _)| *task);
            Some((review, grant.about))
        });
        let (review, about) = own.unwrap_or_default();
        let task = review.or(named).or(about);
        runner::wake::heard(&self.key.turn, task, tool, refused);
    }
}

pub(super) fn probe(
    app: &AppHandle,
    identity: &VerifiedConnection,
    tool: ReadTool,
    args: &Value,
) -> Result<Option<worker_host::evidence::Close>, String> {
    if !matches!(tool, ReadTool::TaskUpdate) || args["status"] != "done" {
        return Ok(None);
    }
    let captured = authorized(app, identity, Some(tool), |s, owner| {
        worker_host::evidence::prepare_done(s, app, owner, args)
    })?;
    Ok(captured.map(|p| p.probe(&app.state::<crate::modules::workspace::WorkspaceRegistry>())))
}

pub(super) fn workspace(
    app: &AppHandle,
    identity: &VerifiedConnection,
    tool: ReadTool,
) -> Result<std::path::PathBuf, String> {
    authorized(app, identity, Some(tool), |session, _| {
        Ok(session.path.clone())
    })
}

pub(super) fn bind(
    app: &AppHandle,
    identity: &VerifiedConnection,
    tool: ReadTool,
    args: &mut Value,
) -> Result<Bound, String> {
    let repair = matches!(tool, ReadTool::AgentSpawn)
        && args["newWorker"] == true
        && args["phase"] == "execute"
        && args.get("title").is_none();
    let child = args["task"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|_| repair);
    let after = |part| worker_host::after_part(app, &identity.key.space.id, part, child);
    restrict(identity, tool, args, after)
}

pub(super) fn dispatch(
    app: &AppHandle,
    identity: &VerifiedConnection,
    tool: ReadTool,
    call: bot::Call,
) -> Result<Value, String> {
    let key = &identity.key;
    let mut args = prepare(app, identity, &call.name, call.arguments)?;
    let (review, about) = bind(app, identity, tool, &mut args)?;
    if tool == ReadTool::RequestStatus {
        let workspace = workspace(app, identity, tool)?;
        let mut value = journal::status::lookup(&workspace, key, &args)?;
        return authorized(app, identity, Some(tool), |session, owner| {
            if session.path != workspace || owner != Owner::Bot(key.space.clone(), key.activation) {
                return Err(DENIED.into());
            }
            keep(review.as_ref(), &mut value)?;
            if value["result"] == "pending_review" && value["proposalId"].is_string() {
                let state = worker_host::refresh_proposal(app, &owner, &value)?;
                journal::status::refresh(&mut value, &state);
            }
            Ok(value)
        });
    }
    if bot::READS.contains(&call.name.as_str()) {
        return authorized(app, identity, Some(tool), |session, owner| {
            let mut value = worker_host::bot_read(app, session, owner, tool, &args)?;
            keep(review.as_ref(), &mut value)?;
            Ok(worker_host::page(value, &args))
        })?;
    }
    let workspace = workspace(app, identity, tool)?;
    let mut replay = true;
    let result = journal::receipts::dispatch(&workspace, key, &call.name, &args, |request| {
        replay = false;
        let probe = probe(app, identity, tool, &args)?;
        let mut pending = None;
        let result = worker_host::evidence::pulls::guard(
            app,
            probe,
            worker_host::evidence::Close::recheck,
            |gate, probe| {
                authorized(app, identity, Some(tool), |session, owner| {
                    if session.path != workspace {
                        return Err(DENIED.into());
                    }
                    Ok(worker_host::bot_write(
                        session,
                        app,
                        owner,
                        &call.name,
                        &args,
                        (about, probe, gate),
                        &mut pending,
                    ))
                })?
            },
        )
        .inspect_err(|reason| worker_host::evidence::flush_refusal(app, reason))?;
        if let Some(start) = pending.as_mut() {
            start.permit = Some(AutoPermit {
                request: request.into(),
                key: key.clone(),
                connection: identity.connection,
                tool,
            });
        }
        worker_host::finish_call(app, &call.name, result, pending)
    })?;
    if replay && result["proposalId"].is_string() && result["runId"].is_null() {
        return authorized(app, identity, Some(tool), |_, owner| {
            worker_host::refresh_proposal(app, &owner, &result)
        });
    }
    Ok(result)
}

//! A call from an agent, and the longer answers to one.

use super::*;

pub(crate) fn public_agent(
    app: &AppHandle,
    pane: u32,
    pty: u32,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
    // A proposal leads to a review: capture the login PATH before any lock.
    if matches!(op, "agent_spawn" | "agent_assign" | "task_create") {
        crate::modules::agent_command::find_freebuff_auth(app);
    }
    let service = app.state::<WorkspaceService>();
    let space = service
        .with_session(|s| Ok(resolve_control_context(&s.model, Some(pane)).map(|c| c.space_id)))?;
    if let Some(space) = space {
        check_asked_model(app, &space, op, args)?;
    }
    let report = evidence::prepare_report(app, pane, pty, op, args)?;
    let mut pending: Option<PendingStart> = None;
    let result = evidence::pulls::guard(
        app,
        report,
        |proof, registry| evidence::Report::recheck(proof, registry, args),
        |gate, report| {
            let inputs = (report, gate);
            service.with_session(|s| {
                dispatch_scoped(s, app, (pane, pty), op, args, &mut pending, inputs)
            })
        },
    );
    if result.is_err() && op == "task_report" {
        tasks::flush_tasks(app.state::<Mutex<Workers>>().inner());
    }
    finish_call(app, op, result?, pending)
}

/// Refuses a model the agent does not have, before anything is recorded or
/// started. It may ask the agent for its list, so it holds no lock.
pub(in super::super::super) fn check_asked_model(
    app: &AppHandle,
    space: &str,
    op: &str,
    args: &Value,
) -> Result<(), String> {
    use super::super::super::coordinator_bot::{check_worker, Context, SpaceKey};
    let settings = agent_settings(app);
    let state = app.state::<Mutex<Workers>>();
    let asked = state
        .lock()
        .map_err(|_| "unavailable")?
        .asked_model(&settings, space, op, args);
    let Some((provider, model, inherited)) = asked else {
        return Ok(());
    };
    let context = app.state::<WorkspaceService>().with_session(|s| {
        let (meta, root) = super::super::super::usage::local_root(&s.model, space)?;
        Ok(Context {
            workspace: s.path.clone(),
            space: SpaceKey {
                id: space.to_owned(),
                root,
            },
            activation: meta
                .orchestration
                .unwrap_or_default()
                .activation_epoch
                .into(),
            caller: Caller::host(meta),
        })
    })?;
    check_worker(&context, &provider, &model, inherited)
}

impl Workers {
    /// The agent and model this request would start, and whether the model comes
    /// from an earlier run of the worker it names.
    pub(in super::super) fn asked_model(
        &self,
        settings: &Settings,
        space: &str,
        op: &str,
        args: &Value,
    ) -> Option<(String, String, bool)> {
        let spawn = op == "agent_spawn";
        if let (true, Some(model)) = (spawn, args["model"].as_str()) {
            let name = args["provider"].as_str()?;
            let id = settings.agent_id(name).unwrap_or_else(|| name.to_owned());
            return Some((id, model.to_owned(), false));
        }
        if !spawn && !matches!(op, "agent_assign" | "task_create") {
            return None;
        }
        let name = args["name"].as_str()?;
        let mut live = self.live.values();
        let (provider, model) = if let Some(run) = live.find(|r| r.space == space && r.name == name)
        {
            (&run.provider, &run.model)
        } else if spawn {
            return None;
        } else if let Some(past) = self
            .exited
            .iter()
            .find(|p| p.space == space && p.name == name)
        {
            (&past.provider, &past.model)
        } else {
            let mut ended = self.tasks.finished(space).iter();
            let last = ended.find(|t| t.tab_name == name)?;
            (&last.provider, &last.model)
        };
        Some((provider.clone(), model.clone()?, true))
    }
}

pub(in super::super::super) fn finish_call(
    app: &AppHandle,
    op: &str,
    mut result: Value,
    pending: Option<PendingStart>,
) -> Result<Value, String> {
    if let Some(start) = pending {
        let (space, task) = (start.space_id.clone(), start.member.task);
        match super::super::auto_start(app, &start) {
            super::super::AutoResult::Started => {
                result["status"] = json!("starting");
                if result.get("delivery").is_some() {
                    result["delivery"] = json!("starting");
                }
                // Nothing reaches this worker before the owner pastes it.
                let workers = app.state::<Mutex<Workers>>();
                let waits = workers
                    .lock()
                    .ok()
                    .and_then(|host| host.waits_for_paste(&space, task?));
                if let (Some(result), Some(Value::Object(waits))) = (result.as_object_mut(), waits)
                {
                    result.extend(waits);
                }
            }
            super::super::AutoResult::LimitReached(mut value) => {
                // The turn stays bound to the task it made for this worker.
                if let Some(task) = task {
                    value["task"] = json!(task);
                }
                return Ok(value);
            }
            super::super::AutoResult::Failed(reason) => {
                let workers = app.state::<Mutex<Workers>>();
                tasks::flush_tasks(workers.inner());
                panel_topic::sync(app, None);
                return Ok(super::super::AutoResult::failed_reply(&reason, task));
            }
            super::super::AutoResult::Asked => {}
        }
    }
    let workers = app.state::<Mutex<Workers>>();
    tasks::flush_tasks(workers.inner());
    if !op.is_empty() {
        panel_topic::sync(app, None);
    }
    Ok(result)
}

/// Marks what the Coordinator only has to know: a worker acts on it.
pub(in super::super) fn of_part(led: bool) -> &'static str {
    if led {
        "part "
    } else {
        ""
    }
}

/// Answers a call from a worker's own terminal.
pub(in super::super) fn worker_call(
    op: &str,
    args: &Value,
    meta: &SpaceMeta,
    (run_id, run): (String, &mut Live),
    (tasks, tasklists): (&mut tasks::Tasks, &mut tasks::TaskLists),
    (report_seq, bot): (&mut u32, Option<&mut Board>),
    (coordinator_live, led): (bool, bool),
) -> Result<Value, String> {
    match op {
        "" => Ok(json!(["task_report", "task_inbox", "task_list"])),
        // Its own task only, so it finds it again after it lost its context.
        "task_list" => {
            let task = tasklists
                .run_task(&meta.id, &run_id)
                .and_then(|id| tasklists.task(&meta.id, id));
            Ok(json!({
                "task": task.map(|t| t.id), "title": run.title, "worker": run.name,
                "doneMeans": task.and_then(|t| t.done_means.as_deref()),
                "status": run_status(run), "lastReport": run.report, "brief": run.brief,
            }))
        }
        "task_inbox" => {
            let messages = run.inbox.list(&run_id).map_err(|e| e.code())?;
            let mut page = Vec::new();
            let mut size = 0;
            for m in messages.into_iter().rev().filter(|m| !m.withdrawn) {
                let mut value = json!({"requestId":m.request_id,"message":m.text,"artifact":m.result.and_then(|r|r.path)});
                if let Some(rev) = m.question_revision {
                    value["questionRevision"] = json!(rev);
                }
                size += value.to_string().len();
                if size > 24000 {
                    break;
                }
                page.push(value);
            }
            page.reverse();
            Ok(json!(page))
        }
        "task_report" => {
            let message = args["message"].as_str().ok_or("invalid_params")?;
            let root = placement::file_root(run, meta.root.as_deref().ok_or("no_context")?)?;
            let file = args["artifact"]
                .as_str()
                .map(|f| result_file(root, f))
                .transpose()
                .map_err(file_refused)?;
            let state = args["state"].as_str().unwrap_or("progress");
            if !matches!(state, "progress" | "question" | "failed" | "done") {
                return Err("invalid_params".into());
            }
            if run.inbox.pending.is_some() {
                return Err("question_pending".into());
            }
            // A lost reply may cause the same final report to be sent again.
            // Keep its revision, history and wake tied to the original delivery.
            if state == "done"
                && run.report_state.as_deref() == Some("done")
                && run.report.as_deref() == Some(message)
                && run.artifact == file
                && tasklists
                    .run_task(&meta.id, &run_id)
                    .and_then(|id| tasklists.task(&meta.id, id))
                    .is_some_and(|task| task.reported_run.as_ref() == Some(&run_id))
            {
                return Ok(json!({"status":run_status(run), "final":true}));
            }
            // A name can move to another tab after a report. The approval
            // revision must not match a different worker's report.
            let revision = (*report_seq)
                .max(run.task_revision)
                .checked_add(1)
                .ok_or("revision_overflow")?;
            tasklists.edit(&meta.id, |list| {
                task_list::flow::record_report(list, &run_id, state, args)
            })?;
            *report_seq = revision;
            run.set_report_state(message, file, (state != "progress").then_some(state));
            run.task_revision = *report_seq;
            if let Some(Owner::Bot(space, activation)) = &run.coordinator {
                // The worker that split this part off reads it first.
                if coordinator_live && !led && *activation == run.epoch {
                    crate::modules::workspace_state::coordinator_bot::wake_report(
                        space,
                        *activation,
                        &run_id,
                        run.task_revision,
                        state == "progress",
                    );
                }
            }
            if state == "question" {
                run.ask(args, coordinator_live);
            }
            tasks.touch(&meta.id);
            let now = clock();
            let title = run.title.clone();
            tasklists.link_run(&meta.id, &run_id, &title, now);
            let told = (state != "progress").then_some((state, message));
            tasklists.reported(&meta.id, &run_id, &run.name, told, now);
            let event = match state {
                "done" => Some(super::super::super::task_list::WorkerEvent::ReportedDone {
                    run: run_id.clone(),
                }),
                "failed" => Some(super::super::super::task_list::WorkerEvent::Failed {
                    run: run_id.clone(),
                    reason: Some(message.to_owned()),
                }),
                "progress" => Some(super::super::super::task_list::WorkerEvent::Progress {
                    run: run_id.clone(),
                }),
                _ => None,
            };
            if let Some(event) = event {
                // The chat's Coordinator judges its own work, also when it comes back later.
                let owned = coordinator_live || matches!(run.coordinator, Some(Owner::Bot(..)));
                tasklists.run_event(&meta.id, &run_id, &title, event, owned, now);
            }
            // Only the owning bot gets a journal event. Terminal coordinators
            // read their own runs directly and are never sent terminal input.
            if let Some(board) =
                bot.filter(|b| coordinator_live && run.coordinator.as_ref() == Some(&b.owner))
            {
                board.events.push(
                    &run_id,
                    tasklists.run_task(&meta.id, &run_id),
                    format!("{} · {}{state} · {message}", run.name, of_part(led)),
                );
            }
            let mut reply = json!({"status":run_status(run)});
            if matches!(state, "done" | "failed") {
                reply["final"] = json!(true);
            }
            run.show_question(&mut reply, coordinator_live);
            Ok(reply)
        }
        _ => Err("permission_denied".into()),
    }
}

/// The coordinator's call, and what `next_task` reads to answer it.
pub(super) struct NextTask<'a> {
    pub(super) s: &'a super::super::super::Session,
    pub(super) app: &'a AppHandle,
    pub(super) meta: &'a SpaceMeta,
    pub(super) team: &'a Team,
    pub(super) settings: &'a Settings,
    pub(super) cli: Option<&'a str>,
    pub(super) state: &'a PtyState,
    pub(super) owner: Owner,
    pub(super) op: &'a str,
    pub(super) args: &'a Value,
    pub(super) live: &'a HashMap<String, Live>,
    pub(super) exited: &'a [continuation::Past],
    /// The exact worker of a review. Without it the name decides.
    pub(super) prior: Option<&'a continuation::Prior>,
}

/// Gives a named worker its next task: in its own tab, or in a new one.
pub(super) fn next_task(
    call: NextTask<'_>,
    current: impl Fn(&Live) -> bool,
    c: &mut Board,
    tasklists: &mut tasks::TaskLists,
    auto_seq: &mut u64,
    pending: &mut Option<PendingStart>,
) -> Result<Value, String> {
    let NextTask {
        s,
        app,
        meta,
        team,
        settings,
        cli,
        state,
        owner,
        op,
        args,
        live,
        exited,
        prior,
    } = call;
    let model = &s.model;
    let pref = meta.orchestration.unwrap_or_default();
    let named = |p: &continuation::Past| {
        p.space == meta.id
            && p.epoch == u64::from(pref.activation_epoch)
            && p.coordinator.as_ref() == Some(&owner)
            && (!matches!(&owner, Owner::Bot(..)) || !p.taken_over)
            && p.picked(prior, &args["name"])
    };
    // A process that has just exited may not be recorded yet.
    let gone = |r: &Live| state.pane_target(r.pane, Some(r.pty)).is_none();
    let mut found: Vec<_> = live
        .iter()
        .filter(|(_, r)| current(r) || gone(r))
        .filter_map(|(id, r)| continuation::Past::of(id, r))
        .filter(|p| named(p))
        .collect();
    if found.is_empty() {
        found.extend(exited.iter().filter(|p| named(p)).cloned());
    }
    let past = found
        .pop()
        .ok_or_else(|| format!("not_found:{}", no_worker(args, c, team, settings, cli)))?;
    if !found.is_empty() {
        return Err("ambiguous_name".into());
    }
    let root = meta.root.as_deref().unwrap_or_default();
    let epoch = u64::from(pref.activation_epoch);
    let mut args_with_task = args.clone();
    if let Some(fields) = args_with_task.as_object_mut() {
        fields.remove("reviewedRun");
        fields.remove("newTask");
    }
    let mut created = None;
    if let Some((id, new_task)) =
        resolve_proposal_task(tasklists, &*c, &meta.id, op, args, Some(&past.run), clock())?
    {
        args_with_task["task"] = json!(id);
        let stored = tasklists.task(&meta.id, id).filter(|_| !new_task);
        by_hand::criteria_saved(c, args, stored)?;
        let stored = stored.and_then(|t| t.done_means.as_deref());
        by_hand::add_done_means(&mut args_with_task, stored);
        let start = by_hand::check_brief(args, stored).and_then(|()| {
            flow::may_start(&owner, tasklists, (&meta.id, id), &past.name, args, team)
        });
        if let Err(error) = start {
            if new_task {
                tasklists.discard(&meta.id, id);
            }
            return Err(error);
        }
        if new_task {
            created = Some(id);
        }
    }
    // Two next tasks for one worker: the second gets its own tab.
    let own_id = c.proposal_id(args)?;
    let now = clock();
    let same_tab = past.gives_tab(model)
        && !c
            .waiting(now, &own_id)
            .any(|m| m.origin.as_deref() == Some(&past.run));
    let open = live.contains_key(&past.run);
    let name = continuation::free_name(&past.name, |name| {
        !same_tab && live.values().any(|r| r.space == meta.id && r.name == name)
            || c.waiting(now, &own_id).any(|m| m.tab_name == name)
    });
    let why_new = prior
        .and_then(|p| p.why)
        .or_else(|| match &past.talk.checkout {
            Some(previous) if previous.task.map(u64::from) != args_with_task["task"].as_u64() => {
                Some("A different task starts a fresh session.")
            }
            Some(previous) => past.why_new(settings, model, &previous.path),
            None => past.why_new(settings, model, root),
        });
    let continues = why_new.is_none();
    if let Some((prior, brief)) = prior
        .filter(|_| !continues)
        .zip(args_with_task["brief"].as_str())
    {
        args_with_task["brief"] = json!(prior.brief(brief));
    }
    let request = follow_up(&past, op, &args_with_task, &name);
    let capacity = || {
        if team.approval_mode() != Approval::Always
            || same_tab && open
            || !allow::at_capacity(live, &meta.id, epoch)
        {
            return None;
        }
        let finished = allow::finished_own(live, &owner, &meta.id, epoch);
        Some(allow::worker_limit(&owner, finished, cli))
    };
    let (mut result, fresh) = submit_agent_task(
        c, tasklists, &meta.id, &request, created, team, settings, capacity,
    )?;
    if result["status"] == "limit_reached" {
        return Ok(result);
    }
    // A repeated request meets the run it started, not the old one.
    if result["status"] != "pending_review" {
        return Ok(result);
    }
    if prior.is_some() {
        result["outcome"] = json!(if continues { "resume" } else { "fresh" });
    }
    result["delivery"] = json!("new_run_requires_review");
    result["conversation"] = json!(conversation(continues));
    if let Some(reason) = why_new {
        result["conversationReason"] = json!(reason);
    }
    result["name"] = json!(name);
    result["sameTab"] = json!(same_tab);
    if fresh {
        if let Some(id) = result["proposalId"].as_str() {
            let live_process = live
                .get(&past.run)
                .is_some_and(|r| state.pane_target(r.pane, Some(r.pty)).is_some());
            let verify =
                |proof: &allow::CallerProof, meta: &SpaceMeta| proof.caller().context(app, meta);
            *pending = admit_auto(
                c,
                id,
                AdmitCtx {
                    op,
                    meta,
                    team,
                    settings,
                    root,
                    space_id: &meta.id,
                    boot_id: s.stamp.boot_id.as_str(),
                    epoch,
                    followup_ends_live: live_process && (continues || same_tab),
                    verify: &verify,
                    seq: auto_seq,
                },
                clock(),
            );
        }
    }
    Ok(result)
}

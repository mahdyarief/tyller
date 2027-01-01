use super::*;

pub(super) fn decide_stop(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    id: &str,
    allow: bool,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        session,
        permissions,
        view,
        team_path,
        ..
    } = admission;
    if !permissions.allows(Permission::Stop) {
        return Err("permission denied".into());
    }
    let team = super::super::super::team_store::load(&team_path)?;
    let (run_id, pty, pane) = {
        let c = host
            .coordinators
            .get(&req.space_id)
            .filter(|c| c.valid(app, &s.model, meta, &team))
            .ok_or("stale_context")?;
        let stop = c
            .stops
            .get(id)
            .filter(|p| p.until > clock())
            .ok_or("expired")?;
        let run = host
            .live
            .get(&stop.run)
            .filter(|r| stop.matches(r, &session, c.pty))
            .ok_or("stale_context")?;
        (stop.run.clone(), run.pty, run.pane)
    };
    let target = app.state::<PtyState>();
    if target.pane_target(pane, Some(pty)).is_none() {
        return Err("stale_context".into());
    }
    if allow {
        crate::modules::pty::worker::stop(app, &target, pty)?;
        let _ = host.registry.record_exit(&view, &run_id, &pty.to_string());
        host.leave(&run_id, Some("stopped"));
    }
    host.coordinators
        .get_mut(&req.space_id)
        .ok_or("stale_context")?
        .stops
        .remove(id);

    Ok(host.snapshot(&view))
}

pub(super) fn claim_proposals(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    ids: &[String],
    mut response: Value,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        permissions,
        root,
        session,
        team_path,
        ..
    } = admission;
    if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
        return Err("permission denied".into());
    }
    let team = super::super::super::team_store::load(&team_path)?;
    let c = if let Some(bot) = host.bots.get_mut(&req.space_id).filter(|b| {
        team.mcp
            && b.current(&req.space_id, root, req.activation_epoch)
            && ids.iter().any(|id| b.proposals.contains_key(id))
    }) {
        bot
    } else {
        &mut host
            .coordinators
            .get_mut(&req.space_id)
            .filter(|c| c.valid(app, &s.model, meta, &team))
            .ok_or("stale_context")?
            .board
    };
    let settings = agent_settings(app);
    let members = c.claim(ids, &team, clock())?;
    if matches!(c.owner, Owner::Bot(..)) {
        c.bind(&session, &members, clock())?
    }
    response["members"] = json!(members
        .iter()
        .map(|m| delegation::with_command(m, &settings))
        .collect::<Vec<_>>());
    Ok(response)
}

pub(super) fn decline_proposals(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    ids: &[String],
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        permissions,
        root,
        team_path,
        view,
        ..
    } = admission;
    if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
        return Err("permission denied".into());
    }
    let team = super::super::super::team_store::load(&team_path)?;
    let c = if let Some(bot) = host.bots.get_mut(&req.space_id).filter(|b| {
        team.mcp
            && b.current(&req.space_id, root, req.activation_epoch)
            && ids.iter().any(|id| b.proposals.contains_key(id))
    }) {
        bot
    } else {
        &mut host
            .coordinators
            .get_mut(&req.space_id)
            .filter(|c| c.valid(app, &s.model, meta, &team))
            .ok_or("stale_context")?
            .board
    };
    let declined = c.decline(ids, &team, clock(), permissions)?;
    let now = clock();
    host.tasklists.mark_declined(&req.space_id, &declined, now);
    host.tell_declined(&req.space_id, &declined);

    Ok(host.snapshot(&view))
}

pub(super) fn stop_run(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    run_id: &str,
    revision: u64,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        permissions,
        view,
        ..
    } = admission;
    if !permissions.allows(Permission::Stop) {
        return Err("permission denied".into());
    }
    let (pty, pane, tab) = {
        let live = host
            .live
            .get(run_id)
            .filter(|r| stoppable(r, &req.space_id, req.activation_epoch, revision))
            .ok_or("stale_context")?;
        (live.pty, live.pane, live.tab)
    };
    let (terminal, meta) = terminal_leaf(&s.model, tab, pane).ok_or("stale_context")?;
    if terminal.private || meta.id != req.space_id {
        return Err("stale_context".into());
    }
    let target = app.state::<PtyState>();
    if target.pane_target(pane, Some(pty)).is_none() {
        return Err("stale_context".into());
    }
    crate::modules::pty::worker::stop(app, &target, pty)?;
    let _ = host.registry.record_exit(&view, run_id, &pty.to_string());
    let task = host.tasklists.run_task(&req.space_id, run_id);
    host.leave(run_id, Some(tasks::STOPPED_BY_PERSON));
    if let Some(task) = task {
        host.stop_parts(&view, task, tasks::STOPPED_BY_PERSON, |run| {
            crate::modules::pty::worker::stop(app, &target, run.pty)
        });
    }

    Ok(host.snapshot(&view))
}

pub(super) fn change_task(
    admission: Admission<'_>,
    host: &mut Workers,
    change: &Action,
) -> Result<Value, String> {
    match change {
        Action::SetTaskStatus {
            task,
            revision,
            status,
            stop_worker,
        } => set_task_status(admission, host, (*task, *revision, status, *stop_worker)),
        Action::SnoozeTask {
            task,
            revision,
            until,
        } => {
            host.snooze_task(&admission.view, (*task, *revision), *until, clock())?;
            Ok(host.snapshot(&admission.view))
        }
        _ => Err("invalid_params".into()),
    }
}

/// `change`: the task, its revision, the new status, and whether to stop its worker.
fn set_task_status(
    admission: Admission<'_>,
    host: &mut Workers,
    (task, revision, status, stop_worker): (u32, u64, &str, bool),
) -> Result<Value, String> {
    let Admission { app, view, .. } = admission;
    let parsed = super::super::super::task_list::Status::parse(status).ok_or("invalid_params")?;
    let stop = |run: &Live| -> Result<(), String> {
        let target = app.state::<PtyState>();
        if target.pane_target(run.pane, Some(run.pty)).is_none() {
            return Err("stale_context".into());
        }
        crate::modules::pty::worker::stop(app, &target, run.pty)
    };
    host.set_task_status(&view, task, revision, parsed, stop_worker, clock(), stop)?;
    Ok(host.snapshot(&view))
}

pub(super) fn waiting(host: &Workers, admission: Admission<'_>) -> Value {
    let Admission {
        req,
        session,
        permissions,
        manage,
        ..
    } = admission;
    let mut waiting = host.waiting(&req.space_id, Some((&session, permissions)));
    if manage && permissions.allows(Permission::Assign) && permissions.allows(Permission::Approve) {
        waiting += coordinator_bot::pending_actions(&req.space_id, req.activation_epoch);
    }
    json!({"waiting":waiting})
}

/// The levels of workers below the Coordinator's own and who approves plans, with
/// the rights of the approval mode: each says what may start without the owner.
pub(super) fn choose(
    host: &Workers,
    admission: Admission<'_>,
    req: &Request,
) -> Result<Value, String> {
    use super::super::super::team_store;
    if !allow::may_set_approval(admission.manage, admission.permissions) {
        return Err("permission denied".into());
    }
    let team = match &req.action {
        Action::SetSubLevels { levels } => {
            team_store::set_sub_levels(&admission.team_path, *levels)
        }
        Action::SetPlanFirst { on } => team_store::set_plan_first(&admission.team_path, *on),
        _ => Err("invalid_params".into()),
    }?;
    let mut response = host.snapshot(&admission.view);
    response["subWorkerLevels"] = json!(team.sub_levels());
    response["planFirst"] = json!(team.plan_first);
    Ok(response)
}

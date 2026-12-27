//! One request, under the workspace and the registry lock.

use super::*;
mod review;
mod step;
pub(super) use step::ApproveStep;

pub(super) fn execute_inner(
    app: &AppHandle,
    caller: &Caller,
    req: &Request,
    auto: Option<&delegation::PendingStart>,
) -> Result<Value, String> {
    let service = app.state::<WorkspaceService>();
    let state = app.state::<Mutex<Workers>>();
    let members = match &req.action {
        Action::Reserve { members, .. } | Action::Approve { members, .. } => Some(members),
        _ => None,
    };
    // Release the workspace lock between admissions so OFF can cancel pending work.
    let count = if matches!(&req.action, Action::Approve { .. }) {
        members.map_or(1, |items| items.len().max(1))
    } else {
        1
    };
    let mut result = Value::Null;
    let mut replay = false;
    // Only the invocation that won approval may release the rest of the batch.
    // A concurrent retry must not cancel another caller's in-flight work.
    let mut admitted = None;
    // The old process of the current member while it ends.
    let mut claimed: Option<Claimed> = None;
    let mut i = 0;
    while i < count {
        let mut pending_writes = Vec::new();
        let flush = tasks::lock_flush();
        let admission = service.with_session(|s| {
            if s.stamp.boot_id.as_str() != req.boot_id {
                return Err("stale_context".into());
            }
            let meta = s
                .model
                .spaces()
                .iter()
                .find(|sp| sp.meta.id == req.space_id)
                .ok_or("unknown space")?
                .meta
                .clone();
            let meta = &meta;
            let (session, permissions) = caller.context(app, meta)?;
            let on = check_enabled(meta, req.activation_epoch);
            if matches!(req.action, Action::List) && on == Err("orchestration_disabled".into()) {
                let manage = match caller {
                    Caller::Desktop(_) => true,
                    Caller::Browser(scope) => browser_manage(
                        &app.state::<WebRemoteState>().devices(),
                        scope,
                        &req.space_id,
                    ),
                };
                return Ok(coordinator::list_off(
                    &agent_settings(app),
                    meta,
                    manage,
                    permissions,
                ));
            }
            on?;
            if let Some(start) = auto.filter(|start| matches!(start.owner, Owner::Bot(..))) {
                start.permit.as_ref().ok_or("stale_context")?.check(
                    app,
                    s,
                    &start.owner,
                    start.team_revision,
                )?;
            }
            let cli = app
                .try_state::<crate::modules::control::ControlState>()
                .and_then(|state| state.cli_path());
            let cli = cli.as_deref();
            let scope = SpaceScope::new(&req.boot_id, &req.space_id, &session).map_err(failure)?;
            let view = HostView {
                scope: &scope,
                enabled: true,
                activation_epoch: req.activation_epoch,
                permissions,
                now_ms: clock(),
            };
            let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
            let outcome = (|| -> Result<Value, String> {
                let root = meta.root.as_deref().unwrap_or_default();
                let scope = || super::super::coordinator_bot::SpaceKey {
                    id: req.space_id.clone(),
                    root: root.into(),
                };
                let team_path = super::super::team_store::path(&s.path, &req.space_id, root)?;
                let tasks_path =
                    super::super::team_store::tasks_path(&s.path, &req.space_id, root)?;
                host.tasks.ensure(&req.space_id, tasks_path);
                host.ensure_tasklist(
                    &req.space_id,
                    super::super::task_list::tasklist_path(&s.path, &req.space_id, root)?,
                );
                host.registry.observe_control(&view).map_err(failure)?;
                host.refresh(app, &view, &s.model);
                let mut response = host.snapshot(&view);
                let manage = match caller {
                    Caller::Desktop(_) => true,
                    Caller::Browser(scope) => browser_manage(
                        &app.state::<WebRemoteState>().devices(),
                        scope,
                        &req.space_id,
                    ),
                };
                // Repeat under the workspace lock for every admission. A space
                // may change location while a human reviews the assignment.
                if !matches!(
                    &req.action,
                    Action::List
                        | Action::Waiting
                        | Action::Takeover { .. }
                        | Action::StopRun { .. }
                        | Action::Cancel { .. }
                ) && (!meta.env.is_local()
                    || s.model.is_remote_preserved(&meta.id)
                    || !Path::new(root).is_absolute())
                {
                    return Err("local workspace root required".into());
                }
                let admission = Admission {
                    app,
                    caller,
                    req,
                    meta,
                    root,
                    session,
                    permissions,
                    manage,
                    view,
                    team_path,
                    cli,
                };
                let key = |id: &str| {
                    fingerprint((&admission.session, &req.space_id, req.activation_epoch, id))
                };
                match &req.action {
                    Action::DecideStop { id, allow } => {
                        response = review::decide_stop(admission, s, &mut host, id, *allow)?;
                    }
                    Action::BindCoordinator { pane, enable } => {
                        response = bind_coordinator(admission, s, &mut host, *pane, *enable)?;
                    }
                    Action::StartCoordinator {
                        request_id,
                        provider,
                        command,
                        resume,
                    } => {
                        response = start_coordinator(
                            admission,
                            s,
                            &mut host,
                            request_id,
                            (provider, command),
                            *resume,
                        )?;
                    }
                    Action::StopCoordinator { tab_id } => {
                        let ptys = app.state::<PtyState>();
                        let pane_present =
                            |pane: u32, pty: u32| ptys.pane_target(pane, Some(pty)).is_some();
                        let stop_pty =
                            |pty: u32| crate::modules::pty::worker::stop(app, &ptys, pty);
                        coordinator::stop(coordinator::Stops {
                            state: s,
                            space_id: &req.space_id,
                            host: &mut host,
                            tab_id: *tab_id,
                            manage,
                            permissions,
                            pane_present: &pane_present,
                            stop_pty: &stop_pty,
                        })?;
                        host.coordinator_ended(&req.space_id, clock());
                        response = host.snapshot(&view);
                    }
                    Action::ClaimProposals { ids } => {
                        response = review::claim_proposals(admission, s, &mut host, ids, response)?;
                    }
                    Action::DeclineProposals { ids } => {
                        response = review::decline_proposals(admission, s, &mut host, ids)?;
                    }
                    Action::PinWorktree { id, run_id, pinned } => {
                        if !manage
                            || !permissions.allows(Permission::Assign)
                            || !permissions.allows(Permission::Approve)
                            || !app
                                .state::<workspace::WorkspaceRegistry>()
                                .is_authorized(Path::new(root))
                        {
                            return Err("permission denied".into());
                        }
                        crate::modules::git::task_worktree::cleanup::set_pin(
                            &dirs::home_dir().ok_or("missing home")?,
                            root,
                            &req.space_id,
                            id,
                            run_id,
                            *pinned,
                        )
                        .map_err(String::from)?;
                        cleanup::schedule(app);
                    }
                    Action::ClearTasks => {
                        host.clear_tasks(&req.space_id, permissions)?;
                        response = host.snapshot(&view);
                    }
                    Action::SetTaskStatus {
                        task,
                        revision,
                        status,
                        stop_worker,
                    } => {
                        let parsed = super::super::task_list::Status::parse(status)
                            .ok_or("invalid_params")?;
                        let stop = |run: &Live| -> Result<(), String> {
                            let target = app.state::<PtyState>();
                            if target.pane_target(run.pane, Some(run.pty)).is_none() {
                                return Err("stale_context".into());
                            }
                            crate::modules::pty::worker::stop(app, &target, run.pty)
                        };
                        host.set_task_status(
                            &view,
                            *task,
                            *revision,
                            parsed,
                            *stop_worker,
                            clock(),
                            stop,
                        )?;
                        response = host.snapshot(&view);
                    }
                    Action::AllowSession {
                        ids,
                        commands,
                        at_once,
                        total,
                    } => {
                        response = allow_session(
                            admission,
                            s,
                            &mut host,
                            (ids, commands),
                            (*at_once, *total),
                        )?;
                    }
                    Action::EndAllow => {
                        host.end_allow(&req.space_id, permissions)?;
                        response = host.snapshot(&view);
                    }
                    Action::SetApproval { mode } => {
                        if !allow::may_set_approval(manage, permissions) {
                            return Err("permission denied".into());
                        }
                        let approval = Approval::parse(mode).ok_or("invalid_params")?;
                        if let Some(c) = host.coordinators.get_mut(&req.space_id) {
                            if let Some(allow) = c.allow.take() {
                                allow::log_allow_end(&req.space_id, allow.id, "approval_changed");
                            }
                        }
                        use super::super::coordinator_bot::delegation;
                        delegation::setting(&s.path, scope(), req.activation_epoch, None)?;
                        super::super::team_store::set_approval(&admission.team_path, approval)?;
                        if approval == Approval::Always {
                            delegation::setting(
                                &s.path,
                                scope(),
                                req.activation_epoch,
                                Some(caller),
                            )?;
                        }
                        response = host.snapshot(&view);
                        response["approval"] = json!(approval.as_str());
                        if allow::may_set_approval(manage, permissions) {
                            response["canSetApproval"] = json!(true);
                        }
                    }
                    Action::Waiting => {
                        let viewer = Some((admission.session.as_str(), permissions));
                        response = json!({"waiting":host.waiting(&req.space_id, viewer)});
                    }
                    Action::List => {
                        response = list_response(admission, s, &mut host, response)?;
                    }
                    Action::DiscoverSkills => {
                        if !manage {
                            return Err("permission denied".into());
                        }
                        response["discovered"] = json!(super::super::skill_import::discover(
                            std::path::Path::new(root)
                        )?);
                    }
                    Action::Settings | Action::SaveSettings { .. } => {
                        if !manage {
                            return Err("manage permission required".into());
                        }
                        let team = if let Action::SaveSettings { team } = &req.action {
                            // Only setApproval writes the approval mode.
                            let saved = super::super::team_store::save_settings(
                                &admission.team_path,
                                team.clone(),
                            )?;
                            host.settings_saved(&req.space_id, saved.mcp);
                            saved
                        } else {
                            super::super::team_store::load(&admission.team_path)?
                        };
                        response["team"] = json!(team);
                    }
                    Action::StopRun { run_id, revision } => {
                        let space = scope();
                        response = review::stop_run(admission, s, &mut host, run_id, *revision)?;
                        super::super::coordinator_bot::delegation::stopped(
                            &s.path,
                            space,
                            req.activation_epoch,
                            run_id,
                        )?;
                    }
                    Action::DismissBrief { run_id, revision } => {
                        if !permissions.allows(Permission::Assign) {
                            return Err("permission denied".into());
                        }
                        host.dismiss_brief(&view, run_id, *revision)?;
                        response = host.snapshot(&view);
                    }
                    Action::SendMessage {
                        question_revision,
                        run_id,
                        revision,
                        request_id,
                        message,
                        artifact,
                    } => {
                        let run = (run_id.as_str(), *revision, *question_revision);
                        response = send_message(
                            admission,
                            s,
                            &mut host,
                            run,
                            request_id,
                            message,
                            artifact.as_deref(),
                        )?;
                    }
                    Action::ResolveArtifact {
                        run_id,
                        revision,
                        artifact,
                    } => {
                        // An ended run has no terminal left to compare.
                        if let Some(run) = host.live.get(run_id) {
                            if !stoppable(run, &req.space_id, req.activation_epoch, *revision) {
                                return Err("stale_context".into());
                            }
                            visible_leaf(app, &s.model, &req.space_id, run.tab, run.pane, run.pty)?;
                        }
                        let file = host.reported_file(&req.space_id, root, run_id, artifact)?;
                        if !app
                            .state::<workspace::WorkspaceRegistry>()
                            .is_authorized(Path::new(&file))
                        {
                            return Err("permission_denied".into());
                        }
                        response["path"] = json!(file);
                    }
                    Action::Takeover { run_id, revision } => {
                        host.take_over(&view, run_id, *revision)?;
                        response = host.snapshot(&view);
                    }
                    Action::ReturnRun { run_id, revision } => {
                        host.return_run(&view, run_id, *revision)?;
                        response = host.snapshot(&view);
                    }
                    Action::Reserve {
                        request_id,
                        members,
                    } => {
                        if !permissions.allows(Permission::Approve)
                            || !permissions.allows(Permission::Assign)
                        {
                            return Err("assign and approve required".into());
                        }
                        let settings = agent_settings(app);
                        let ptys = app.state::<PtyState>();
                        let reply = reserve_action(ReserveCall {
                            registry: Some(&app.state::<workspace::WorkspaceRegistry>()),
                            host: &mut host,
                            view: &view,
                            space_id: &req.space_id,
                            activation_epoch: req.activation_epoch,
                            request_id,
                            members,
                            caller,
                            session: &admission.session,
                            root,
                            team_path: &admission.team_path,
                            settings: &settings,
                            model: &s.model,
                            valid_coordinator: &|c, team| c.valid(app, &s.model, meta, team),
                            live_process: &|run| {
                                ptys.pane_target(run.pane, Some(run.pty)).is_some()
                            },
                            auto_start: auto,
                            cli,
                        })?;
                        response["members"] = json!(reply.members);
                        response["approvalId"] = json!(reply.approval_id);
                        response["briefs"] = json!(reply.briefs);
                    }
                    Action::Cancel {
                        request_id,
                        approval_id,
                    } => {
                        let key = key(request_id)?;
                        if !host.tickets.contains_key(approval_id) {
                            return Err(host.missing_review(approval_id));
                        }
                        if !host
                            .tickets
                            .get(approval_id)
                            .is_some_and(|t| t.key == key && t.is_pending())
                        {
                            return Err("stale_context".into());
                        }
                        host.registry
                            .decide_approval(&view, approval_id, ApprovalDecision::Deny)
                            .map_err(failure)?;
                        host.tickets.remove(approval_id);
                    }
                    Action::Approve {
                        request_id,
                        approval_id,
                        members,
                    } => {
                        let step = ApproveStep {
                            request_id,
                            approval_id,
                            members,
                            auto,
                            i,
                            count,
                            replay: &mut replay,
                            admitted: &mut admitted,
                            claimed: &mut claimed,
                        };
                        response = approve_member(admission, s, &mut host, response, step)?;
                    }
                }
                Ok(response)
            })();
            pending_writes = host.take_task_writes();
            drop(host);
            outcome
        });
        tasks::flush_after_lock(state.inner(), pending_writes);
        drop(flush);
        // Wait without any lock, then admit the same member again.
        let admission = admission.and_then(|value| match &claimed {
            Some(c) if !c.ended.wait(continuation::END_TIMEOUT) => {
                Err(continuation::STILL_RUNNING.to_owned())
            }
            _ => Ok(value),
        });
        result = match admission {
            Ok(value) => value,
            Err(error) => {
                if let Some((ticket, batch)) = admitted {
                    let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
                    host.registry.abandon_batch(&batch);
                    if let Some(t) = host.tickets.get_mut(&ticket) {
                        t.fail_approval(i);
                    }
                }
                return Err(error);
            }
        };
        if replay {
            break;
        }
        if claimed.is_none() {
            i += 1;
        }
    }
    Ok(result)
}

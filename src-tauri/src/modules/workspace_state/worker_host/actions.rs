//! The longer actions of one request.

use super::*;

/// Puts a person's message in the inbox of a running worker.
pub(super) fn send_message(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    (run_id, revision, question_revision): (&str, u64, Option<u32>),
    request_id: &str,
    message: &str,
    artifact: Option<&str>,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        permissions,
        view,
        ..
    } = admission;
    if !permissions.allows(Permission::Assign) {
        return Err("permission denied".into());
    }
    let (artifact_root, (tab, pane, pty)) = {
        let live = host
            .live
            .get(run_id)
            .filter(|r| stoppable(r, &req.space_id, req.activation_epoch, revision))
            .ok_or("stale_context")?;
        let root = match artifact {
            Some(path) => {
                let root = placement::file_root(live, meta.root.as_deref().unwrap_or_default())?;
                if !app
                    .state::<workspace::WorkspaceRegistry>()
                    .is_authorized(Path::new(root))
                {
                    return Err("permission_denied".into());
                }
                Some(confine_to_root(root, path)?)
            }
            None => None,
        };
        (root, (live.tab, live.pane, live.pty))
    };
    visible_leaf(app, &s.model, &req.space_id, tab, pane, pty)?;
    let run = host.live.get_mut(run_id).ok_or("stale_context")?;
    if run.complete {
        return Err("stale_context".into());
    }
    let (root, relative) = match &artifact_root {
        Some((base, rel)) => (Some(base.as_str()), Some(rel.as_str())),
        None => (None, None),
    };
    if run.to_coordinator(
        host.coordinators
            .get(&req.space_id)
            .is_some_and(|c| c.live && Some(Owner::Terminal(c.pty)) == run.coordinator),
    ) {
        return Err("stale_context".into());
    }
    if host.tell(
        run_id,
        request_id,
        message,
        (root, relative),
        question_revision,
    )? {
        let run = host.live.get(run_id).ok_or("stale_context")?;
        if question_revision.is_some() {
            host.tasklists.run_event(
                &req.space_id,
                run_id,
                &run.title,
                super::super::task_list::WorkerEvent::Progress { run: run_id.into() },
                false,
                clock(),
            );
        }
        host.tasks.touch(&req.space_id);
    }
    Ok(host.snapshot(&view))
}

/// What the panel shows of the team, the coordinator and what waits for a person.
pub(super) fn list_response(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    mut response: Value,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        root,
        session,
        permissions,
        manage,
        team_path,
        cli,
        ..
    } = admission;
    let team = super::super::team_store::load(&team_path)?;
    let settings = agent_settings(app);
    host.prune_allow(app, meta, &team, &settings, root, &req.space_id);
    let ptys = app.state::<PtyState>();
    let pane_present = |pane: u32, pty: u32| ptys.pane_target(pane, Some(pty)).is_some();
    let extra = coordinator::list_extra(&coordinator::ListCtx {
        host,
        space_id: &req.space_id,
        team: &team,
        settings: &settings,
        model: &s.model,
        meta,
        root,
        manage,
        permissions,
        pane_present: &pane_present,
    });
    if let Some(object) = extra.as_object() {
        for (key, value) in object {
            response[key] = value.clone();
        }
    }
    response["canManage"] = json!(manage);
    response["closedMore"] = json!(host.tasklists.has_older(&req.space_id));
    host.put_cleanup(&mut response, &req.space_id);
    host.show_lost_tabs(&s.model, &req.space_id, &mut response);
    let terminal = host.coordinators.get(&req.space_id);
    let at = continuation::Place {
        model: &s.model,
        space: &req.space_id,
        root,
        epoch: req.activation_epoch,
        coordinator: terminal
            .filter(|c| c.valid(app, &s.model, meta, &team))
            .map(|c| Owner::Terminal(c.pty)),
    };
    host.show_reuse(&at, team.mcp, &mut response);
    if let Some(c) = host.coordinators.get(&req.space_id).filter(|c| c.live) {
        response["coordinatorName"] = json!(c.name);
    }
    if permissions.allows(Permission::Stop) {
        if let Some(c) = host
            .coordinators
            .get(&req.space_id)
            .filter(|c| c.valid(app, &s.model, meta, &team))
        {
            response["stops"] = json!(c
                .stops
                .iter()
                .filter_map(|(id, p)| {
                    let run = host.live.get(&p.run)?;
                    (team.approval_mode() == Approval::Ask
                        && p.until > clock()
                        && p.matches(run, &session, c.pty))
                    .then(|| {
                        json!({"id":id,"tabName":run.name,"provider":run.provider,"runId":p.run,
                            "why":delegation::Asks::AskFirst.line()})
                    })
                })
                .collect::<Vec<_>>());
        }
    }
    if manage || permissions.allows(Permission::Assign) {
        response["mcp"] = json!(team.mcp);
        if team.mcp
            && permissions.allows(Permission::Assign)
            && permissions.allows(Permission::Approve)
        {
            if let Some(board) = host
                .bots
                .get_mut(&req.space_id)
                .filter(|b| b.current(&req.space_id, root, req.activation_epoch))
            {
                board.prepare_shared_review(&app.state::<workspace::WorkspaceRegistry>(), root);
            }
        }
        let terminal = host
            .coordinators
            .get(&req.space_id)
            .filter(|c| c.valid(app, &s.model, meta, &team));
        if let Some(c) = terminal {
            response["coordinator"] = json!(c.pane);
        }
        // A group always belongs to one owner. List the next group after its decision.
        let bot = host.bots.get(&req.space_id).filter(|b| {
            team.mcp
                && b.current(&req.space_id, root, req.activation_epoch)
                && b.proposals
                    .values()
                    .any(|p| p.current(&team, clock()) && p.member.is_some())
        });
        if let Some(c) = bot.or_else(|| terminal.map(|c| &c.board)) {
            if bot.is_some() {
                response["coordinatorName"] = json!("Coordinator chat");
                response["canAllow"] = json!(false);
            }
            if permissions.allows(Permission::Assign) && permissions.allows(Permission::Approve) {
                let place = continuation::Place {
                    model: &s.model,
                    space: &req.space_id,
                    root,
                    epoch: req.activation_epoch,
                    coordinator: Some(c.owner.clone()),
                };
                let mut proposals = host.pending_view(&place, c, &team, &settings, clock(), cli);
                let open: Vec<_> = proposals
                    .iter()
                    .take(MAX_BATCH_MEMBERS)
                    .filter_map(|row| c.proposals.get(row["id"].as_str()?))
                    .collect();
                if open.iter().any(|p| p.preview.get().is_none()) {
                    let members: Vec<_> = open.iter().filter_map(|p| p.member.clone()).collect();
                    match placement::review(
                        Some(&app.state::<workspace::WorkspaceRegistry>()),
                        root,
                        &req.space_id,
                        &session,
                        &members,
                        &host.tasklists,
                    ) {
                        Ok(plans) => {
                            for (proposal, plan) in open.iter().zip(plans) {
                                let _ = proposal.preview.set(plan.summary("review"));
                            }
                        }
                        Err(error) => proposals[0]["member"]["placementError"] = json!(error),
                    }
                }
                for (row, proposal) in proposals.iter_mut().zip(open) {
                    if let Some(summary) = proposal.preview.get() {
                        row["member"]["checkout"] = json!(summary);
                    }
                }
                response["proposals"] = json!(proposals);
            }
        }
    }
    Ok(response)
}

/// Lets the coordinator start the named agents without a click for this session.
pub(super) fn allow_session(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    (ids, commands): (&[String], &[String]),
    (at_once, total): (u32, u32),
) -> Result<Value, String> {
    let Admission {
        app,
        caller,
        req,
        meta,
        root,
        session,
        permissions,
        view,
        team_path,
        ..
    } = admission;
    if !allow::may_allow(permissions) {
        return Err("permission denied".into());
    }
    let team = super::super::team_store::load(&team_path)?;
    let settings = agent_settings(app);
    if team.approval_mode() != Approval::Ask {
        return Err("invalid_params".into());
    }
    if !(1..=allow::MAX_AT_ONCE).contains(&at_once) || !(1..=allow::MAX_TOTAL).contains(&total) {
        return Err("invalid_params".into());
    }
    let distinct: std::collections::HashSet<_> = ids.iter().collect();
    if !(1..=MAX_BATCH_MEMBERS).contains(&ids.len()) || distinct.len() != ids.len() {
        return Err("invalid_params".into());
    }
    if ids.len() != commands.len() {
        return Err("stale_context".into());
    }
    let (providers, replaced) = {
        let c = host
            .coordinators
            .get_mut(&req.space_id)
            .filter(|c| c.valid(app, &s.model, meta, &team))
            .ok_or("stale_context")?;
        let members = ids
            .iter()
            .map(|id| {
                c.proposals
                    .get(id)
                    .filter(|p| p.current(&team, clock()))
                    .and_then(|p| p.member.as_ref())
                    .ok_or("expired")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let providers = allow::allow_providers(ids, commands, &members, &settings)?;
        (providers, c.allow.take())
    };
    if let Some(old) = replaced {
        allow::log_allow_end(&req.space_id, old.id, "replaced");
    }
    host.allow_seq = host.allow_seq.saturating_add(1);
    let allowance = allow::Allowance {
        id: host.allow_seq,
        providers,
        team_revision: team.revision,
        root: root.to_owned(),
        at_once,
        total,
        used: 0,
        active: 0,
        caller: allow::CallerProof::of(caller),
        session: session.clone(),
        rights: permissions,
    };
    if let Some(c) = host.coordinators.get_mut(&req.space_id) {
        c.allow = Some(allowance.clone());
    }
    allow::log_allow_start(&req.space_id, &allowance);
    let mut response = host.snapshot(&view);
    response["allowed"] = allowance.json();
    Ok(response)
}

/// Starts a coordinator in a new tab of the Space.
pub(super) fn start_coordinator(
    admission: Admission<'_>,
    s: &mut Session,
    host: &mut Workers,
    request_id: &str,
    (provider, command): (&str, &str),
    resume: bool,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        root,
        session,
        permissions,
        manage,
        view,
        team_path,
        cli,
        ..
    } = admission;
    let service = app.state::<WorkspaceService>();
    let settings = agent_settings(app);
    let registry = app.state::<workspace::WorkspaceRegistry>();
    let ptys = app.state::<PtyState>();
    let stream = app.state::<StateStream>();
    let workspace_path = s.path.clone();
    let space_root = root.to_owned();
    let spawn = |window: &str,
                 tab: u32,
                 leaf: u32,
                 root: &std::path::Path,
                 launch: &crate::modules::agent_adapters::Launch| {
        let snapshot = if crate::modules::agent_adapters::worker(provider).snapshot {
            use super::super::coordinator_bot::{freebuff_snapshot, SpaceKey};
            let space = SpaceKey {
                id: req.space_id.clone(),
                root: space_root.clone(),
            };
            Some(freebuff_snapshot(&workspace_path, &space)?)
        } else {
            None
        };
        let login = super::super::usage::next_login(&workspace_path, provider, launch)?;
        crate::modules::pty::worker::spawn_worker(
            app,
            window,
            tab,
            leaf,
            root,
            launch,
            login.as_ref(),
            snapshot.as_deref(),
        )
    };
    let record_target = |target: &Target| ptys.record_workspace_target(target.clone());
    let rollback = |pty: u32, target: Option<&Target>| {
        crate::modules::pty::worker::rollback(&ptys, pty, target);
    };
    let pane_present = |pane: u32, pty: u32| ptys.pane_target(pane, Some(pty)).is_some();
    let authorized = |path: &std::path::Path| registry.is_authorized(path);
    coordinator::start_run(coordinator::Start {
        state: s,
        service: &service,
        stream: &stream,
        meta,
        space_id: &req.space_id,
        root,
        team_path: &team_path,
        host,
        view: &view,
        caller_session: &session,
        settings: &settings,
        manage,
        permissions,
        request_id,
        provider,
        command,
        resume,
        cli,
        brief: &|pty, text| type_coordinator_brief(app, &req.space_id, pty, text.to_owned()),
        deps: coordinator::Deps {
            spawn: &spawn,
            record_target: &record_target,
            rollback: &rollback,
            pane_present: &pane_present,
            authorized: &authorized,
        },
    })
}

/// Makes the agent in a terminal the coordinator, or ends that.
pub(super) fn bind_coordinator(
    admission: Admission<'_>,
    s: &Session,
    host: &mut Workers,
    pane: Option<u32>,
    enable: bool,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        manage,
        view,
        team_path,
        cli,
        ..
    } = admission;
    if !manage {
        return Err("permission denied".into());
    }
    let team = super::super::team_store::load(&team_path)?;
    match pane {
        Some(pane) => {
            if !team.mcp && !enable {
                return Err("MCP disabled".into());
            }
            let target = app
                .state::<PtyState>()
                .pane_target(pane, None)
                .ok_or("no_context")?;
            let settings = agent_settings(app);
            let text = coordinator::adopt(coordinator::Adopt {
                state: s,
                space_id: &req.space_id,
                team_path: &team_path,
                host,
                meta,
                pane,
                target: &target,
                enable,
                freebuff: app.state::<PtyState>().runs_freebuff(target.pty_id),
                settings: &settings,
                cli,
            })?;
            let tab_id = host.coordinators.get(&req.space_id).map(|c| c.tab);
            let mut response = host.snapshot(&view);
            if let Some(text) = text {
                response["startText"] = json!(text);
                if let Some(tab) = tab_id {
                    response["tabId"] = json!(tab);
                }
            }
            Ok(response)
        }
        None => {
            host.unbind(&req.space_id, manage, team.mcp)?;
            Ok(host.snapshot(&view))
        }
    }
}

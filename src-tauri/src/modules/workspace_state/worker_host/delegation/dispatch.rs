//! A call from an agent, by the terminal it comes from.

use super::*;

pub(super) fn dispatch_scoped(
    s: &super::super::super::Session,
    app: &AppHandle,
    pane: u32,
    pty: u32,
    op: &str,
    args: &Value,
    pending: &mut Option<PendingStart>,
) -> Result<Value, String> {
    let model = &s.model;
    let cli = app
        .try_state::<crate::modules::control::ControlState>()
        .and_then(|state| state.cli_path());
    let cli = cli.as_deref();
    let ctx = resolve_control_context(model, Some(pane))
        .filter(|c| c.source == "caller")
        .ok_or("no_context")?;
    let (t, meta) =
        terminal_leaf(model, ctx.tab_id.ok_or("no_context")?, pane).ok_or("no_context")?;
    let pref = meta.orchestration.unwrap_or_default();
    let state = app.state::<PtyState>();
    if !pref.enabled
        || t.private
        || !meta.env.is_local()
        || model.is_remote_preserved(&meta.id)
        || state
            .pane_target(pane, Some(pty))
            .is_none_or(|p| p.owner.as_ref() != meta.terminal_window())
    {
        return Err("no_context".into());
    }
    let team = team_store::load(&team_store::path(
        &s.path,
        &meta.id,
        meta.root.as_deref().ok_or("no_context")?,
    )?)?;
    if !team.mcp {
        return Err("permission_denied".into());
    }
    let registry = app.state::<Mutex<Workers>>();
    let mut host = registry.lock().map_err(|_| "unavailable")?;
    let root = meta.root.as_deref().ok_or("no_context")?;
    let tasks_path = super::super::super::team_store::tasks_path(&s.path, &meta.id, root)?;
    host.tasks.ensure(&meta.id, tasks_path);
    host.ensure_tasklist(
        &meta.id,
        super::super::super::task_list::tasklist_path(&s.path, &meta.id, root)?,
    );
    let Workers {
        registry,
        live,
        tasks,
        tasklists,
        exited,
        coordinators,
        report_seq,
        auto_seq,
        ..
    } = &mut *host;
    live.values_mut().for_each(|run| run.look(&state));
    let current = |r: &Live| {
        r.space == meta.id
            && !r.manual
            && !r.hidden
            && r.epoch == u64::from(pref.activation_epoch)
            && state.pane_target(r.pane, Some(r.pty)).is_some()
            && terminal_leaf(model, r.tab, r.pane)
                .is_some_and(|(t, m)| !t.private && m.id == meta.id)
    };
    let coordinator_live = coordinators
        .get(&meta.id)
        .is_some_and(|c| c.live && c.valid(app, model, meta, &team));
    if let Some((run_id, run)) = matching_worker(live, pane, pty, current) {
        if args["artifact"].is_string()
            && !app
                .state::<workspace::WorkspaceRegistry>()
                .is_authorized(Path::new(placement::file_root(run, root)?))
        {
            return Err("permission_denied".into());
        }
        if run.complete {
            return Err("stale_context".into());
        }
        if !worker_op_supported(op) {
            return Err("permission_denied".into());
        }
        // Any call but the tool listing proves the agent has its task.
        if !op.is_empty() {
            run.called();
        }
        let bound = coordinator_live
            && !matches!(run.coordinator, Some(Owner::Bot(..)))
            && (args["state"] != "question"
                || coordinators
                    .get(&meta.id)
                    .is_some_and(|c| run.coordinator == Some(Owner::Terminal(c.pty))));
        return worker_call(
            op,
            args,
            meta,
            (run_id, run),
            (tasks, tasklists),
            report_seq,
            bound,
        );
    }
    let owner = Owner::Terminal(pty);
    let c = coordinator_for_caller(coordinators, &meta.id, pane, pty)?;
    if !c.valid(app, model, meta, &team) {
        let was_live = c.live;
        if let Some(allow) = c.deactivate() {
            allow::log_allow_end(&meta.id, allow.id, "coordinator_not_live");
        }
        if was_live {
            c.cancel_proposals();
            let live_runs: Vec<String> = live
                .iter()
                .filter(|(_, run)| run.space == meta.id && !run.hidden)
                .map(|(id, _)| id.clone())
                .collect();
            tasklists.coordinator_ended(&meta.id, &live_runs, clock());
        }
        return Err("permission_denied".into());
    }
    if !op.is_empty() && c.paste_state.is_none() {
        c.paste = None;
    }
    // Work on an allowance is valid only while the bound coordinator is live.
    let settings = agent_settings(app);
    let mut runs = Vec::new();
    for (id, run) in live
        .iter_mut()
        .filter(|(_, r)| current(r) && r.coordinator.as_ref() == Some(&owner))
    {
        if let Some(tab) = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == meta.id)
            .and_then(|s| s.tabs.iter().find(|t| t.id == run.tab))
        {
            run.name.clone_from(&tab.title);
        }
        let mut row = public_run(id, run, &settings);
        if let Some(target) = state.pane_target(run.pane, Some(run.pty)) {
            add_output(
                &mut row,
                target.link.last_output(),
                target.link.quiet_since().is_some(),
            );
        }
        runs.push(row);
    }
    match op {
        "" => Ok(json!([
            "agent_list",
            "agent_status",
            "agent_spawn",
            "agent_stop",
            "task_create",
            "task_update",
            "task_list",
            "task_send",
            "task_artifact",
            "agent_assign",
            "task_complete"
        ])),
        "task_create" if args.get("name").is_none() => {
            let title = args["title"].as_str().ok_or("invalid_params")?;
            let note = args["note"].as_str().unwrap_or("");
            let request_id = args["requestId"].as_str().ok_or("invalid_params")?;
            let task = tasklists.agent_create(
                &meta.id,
                pane,
                u64::from(pref.activation_epoch),
                request_id,
                title,
                note,
                args["doneMeans"].as_str().unwrap_or(""),
                clock(),
            )?;
            Ok(json!({
                "task":task.id,
                "revision":task.revision,
                "status":task.status.as_str(),
            }))
        }
        "task_update" => {
            let task_id = args["task"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or("invalid_params")?;
            let revision = args["revision"].as_u64().ok_or("invalid_params")?;
            let status = match args["status"].as_str() {
                Some(value) => Some(
                    super::super::super::task_list::Status::parse(value).ok_or("invalid_params")?,
                ),
                None => None,
            };
            let change = super::super::super::task_list::Change {
                title: args["title"].as_str().map(str::to_owned),
                note: args["note"].as_str().map(str::to_owned),
                done_means: args["doneMeans"].as_str().map(str::to_owned),
                status,
            };
            if change == Default::default() {
                return Err("invalid_params".into());
            }
            let worker = tasklists.worker(&meta.id, task_id, live);
            let task = tasklists
                .agent_update_detail(&meta.id, pane, task_id, revision, change, worker, clock())
                .map_err(task_update_error)?;
            if status == Some(super::super::super::task_list::Status::NeedsYou) {
                for id in &task.runs {
                    if let Some(run) = live
                        .get_mut(id)
                        .filter(|r| current(r) && r.coordinator.as_ref() == Some(&owner))
                    {
                        run.escalate_question();
                    }
                }
            }
            if task.status.is_closed() {
                c.proposals.retain(|_, proposal| {
                    proposal.member.as_ref().and_then(|member| member.task) != Some(task_id)
                });
            }
            Ok(json!({
                "task":task.id,
                "revision":task.revision,
                "status":task.status.as_str(),
            }))
        }
        "task_list" => {
            let mut list = tasks::agent_list_json(&meta.id, tasklists, live, Some(c), clock());
            for row in list["tasks"].as_array_mut().into_iter().flatten() {
                if let Some(t) = row["id"]
                    .as_u64()
                    .and_then(|id| tasklists.task(&meta.id, id as u32))
                {
                    placement::task(row, &t.runs, live, tasks.finished(&meta.id));
                }
            }
            Ok(list)
        }
        "agent_list" if runs.is_empty() => Ok(json!({
            "workers": [],
            "next": no_worker(args, c, &team, &settings, cli),
        })),
        "agent_list" => Ok(json!(runs)),
        "task_send" | "task_artifact" => {
            let key = args["id"].as_str().ok_or("invalid_params")?;
            let run = live
                .get_mut(key)
                .filter(|r| current(r) && !r.complete && r.coordinator.as_ref() == Some(&owner))
                .ok_or("not_found")?;
            let root = placement::file_root(run, root)?;
            if !app
                .state::<workspace::WorkspaceRegistry>()
                .is_authorized(Path::new(root))
            {
                return Err("permission_denied".into());
            }
            let file = args["artifact"]
                .as_str()
                .map(|path| confine_to_root(root, path));
            let file = file.transpose().map_err(file_refused)?;
            let revision = args["questionRevision"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok());
            if run.deliver_message(
                "coordinator",
                key,
                args["requestId"].as_str().ok_or("invalid_params")?,
                args["message"].as_str().ok_or("invalid_params")?,
                (
                    file.as_ref().map(|(root, _)| root.as_str()),
                    file.as_ref().map(|(_, path)| path.as_str()),
                ),
                revision,
            )? {
                tasks.touch(&meta.id);
            }
            Ok(json!({"status":"delivered","runId":key}))
        }
        "agent_spawn" => {
            let epoch = u64::from(pref.activation_epoch);
            let mut request = args.clone();
            let wants_new = request
                .as_object_mut()
                .and_then(|r| r.remove("newWorker"))
                .is_some_and(|v| v == true);
            let proposal_id = c.proposal_id(args)?;
            let known = c.declined.contains_key(&proposal_id)
                || c.proposals
                    .get(&proposal_id)
                    .is_some_and(|proposal| proposal.until > clock());
            if let Some(name) = args["provider"].as_str().filter(|_| !wants_new && !known) {
                let id = settings.agent_id(name).unwrap_or_else(|| name.to_owned());
                let host = match team.approval_mode() {
                    Approval::Always => Some(Caller::host_session(meta)?),
                    Approval::Ask => None,
                };
                let agent = (id.as_str(), args["model"].as_str());
                if let Some(run) =
                    free_worker(live, c, &meta.id, epoch, root, agent, host.as_deref())
                {
                    return Ok(worker_free(run, cli));
                }
            }
            let at_limit = !known
                && team.approval_mode() == Approval::Always
                && allow::at_capacity(live, &meta.id, epoch);
            let mut created = None;
            if !at_limit {
                if let Some((id, new_task)) = resolve_proposal_task(
                    tasklists,
                    c,
                    &meta.id,
                    "agent_spawn",
                    args,
                    None,
                    clock(),
                )? {
                    request["task"] = json!(id);
                    if new_task {
                        created = Some(id);
                    }
                }
            }
            let capacity = || {
                if team.approval_mode() != Approval::Always
                    || !allow::at_capacity(live, &meta.id, epoch)
                {
                    return None;
                }
                let finished = Caller::host_session(meta)
                    .is_ok_and(|host| allow::finished_own(live, &owner, &meta.id, epoch, &host));
                Some(allow::limit_reached(finished, cli))
            };
            let (result, fresh) = submit_agent_task(
                c, tasklists, &meta.id, &request, created, &team, &settings, capacity,
            )?;
            if fresh {
                if let Some(id) = result["proposalId"].as_str() {
                    let verify = |proof: &allow::CallerProof, meta: &SpaceMeta| {
                        proof.caller().context(app, meta)
                    };
                    *pending = admit_auto(
                        c,
                        id,
                        AdmitCtx {
                            op,
                            meta,
                            team: &team,
                            settings: &settings,
                            root: meta.root.as_deref().unwrap_or_default(),
                            space_id: &meta.id,
                            boot_id: s.stamp.boot_id.as_str(),
                            epoch,
                            followup_ends_live: false,
                            followup_own: false,
                            verify: &verify,
                            seq: auto_seq,
                        },
                        clock(),
                    );
                }
            }
            Ok(result)
        }
        "task_create" | "agent_assign" => next_task(
            NextTask {
                s,
                app,
                meta,
                team: &team,
                settings: &settings,
                cli,
                state: &state,
                owner,
                op,
                args,
                live,
                exited,
            },
            current,
            c,
            tasklists,
            auto_seq,
            pending,
        ),
        "agent_status" | "task_complete" | "agent_stop" => {
            let mut matching = runs.iter().filter(|r| r["name"] == args["name"]);
            let item = matching.next().ok_or("not_found")?;
            if matching.next().is_some() {
                return Err("ambiguous_name".into());
            }
            if op == "agent_status" {
                return Ok(item.clone());
            }
            let run_id = item["runId"].as_str().ok_or("not_found")?.to_owned();
            if op == "agent_stop" {
                let epoch = u64::from(pref.activation_epoch);
                let host_session = Caller::host_session(meta)?;
                let own = live.get(&run_id).is_some_and(|r| {
                    allow::auto_stop(
                        team.approval_mode(),
                        r,
                        &owner,
                        &meta.id,
                        epoch,
                        &host_session,
                    ) && current(r)
                        && state.pane_target(r.pane, Some(r.pty)).is_some()
                });
                if own {
                    let (pty_id, provider) = {
                        let r = live.get(&run_id).ok_or("not_found")?;
                        (r.pty, r.provider.clone())
                    };
                    crate::modules::pty::worker::stop(app, &state, pty_id)?;
                    let scope = SpaceScope::new(s.stamp.boot_id.as_str(), &meta.id, "worker")
                        .map_err(failure)?;
                    let view = HostView {
                        scope: &scope,
                        enabled: true,
                        activation_epoch: epoch,
                        permissions: Permissions::none(),
                        now_ms: clock(),
                    };
                    let _ = registry.record_exit(&view, &run_id, &pty_id.to_string());
                    continuation::leave_run_bare(
                        live,
                        tasks,
                        exited,
                        tasklists,
                        &run_id,
                        Some("stopped"),
                        true,
                    );
                    allow::log_auto_stop(&meta.id, &provider);
                    return Ok(json!({"status":"stopped","runId":run_id}));
                }
                let r = live.get_mut(&run_id).ok_or("not_found")?;
                let key = fingerprint((&args["requestId"], &owner, c.epoch, &run_id, r.revision))?;
                let now = clock();
                c.stops.retain(|_, v| v.until > now);
                if let Some(old) = c.stops.get(&key) {
                    if old.run != run_id || old.name != r.name {
                        return Err("request_conflict".into());
                    }
                } else {
                    if c.stops.len() >= 16 {
                        return Err("queue_full".into());
                    }
                    c.stops.insert(
                        key.clone(),
                        Stop {
                            run: run_id.clone(),
                            name: r.name.clone(),
                            revision: r.revision,
                            until: now + 60000,
                        },
                    );
                }
                return Ok(json!({"status":"pending_confirmation","id":key}));
            }
            {
                let r = live.get_mut(&run_id).ok_or("not_found")?;
                if item["revision"] != args["revision"]
                    || r.report.is_none()
                    || r.complete
                    || r.inbox.pending.is_some()
                {
                    return Err("stale_context".into());
                }
                r.complete = true;
                r.updated_at = clock();
            }
            tasks.touch(&meta.id);
            tasklists.complete_run(&meta.id, &run_id, live, clock());

            Ok(json!({"status":"complete"}))
        }
        _ => Err("unsupported".into()),
    }
}

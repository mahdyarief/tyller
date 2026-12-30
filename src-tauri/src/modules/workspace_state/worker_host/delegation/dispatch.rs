//! A call from an agent, by the terminal it comes from.

use super::*;

const WORKER_ONLY: &str = "worker_only:A worker cannot start or assign workers. Ask the \
    Coordinator with task_report, state question, and name the parts: it starts the workers.";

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
        bots,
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
        if matches!(op, "agent_spawn" | "agent_assign") {
            return Err(WORKER_ONLY.into());
        }
        if !worker_op_supported(op) {
            return Err("permission_denied".into());
        }
        // Any call but the tool listing proves the agent has its task.
        if !op.is_empty() {
            run.called();
        }
        if op == "task_inbox" && std::mem::take(&mut run.inbox.unread) {
            if let Some(Owner::Bot(key, epoch)) = &run.coordinator {
                use super::super::super::coordinator_bot;
                coordinator_bot::delegation::read(&s.path, key, *epoch, &run_id, clock());
                coordinator_bot::wake_signal(&key.id);
            }
        }
        let bound = matches!(&run.coordinator, Some(Owner::Bot(key,epoch)) if key.id==meta.id && key.root==root && *epoch==run.epoch && !run.taken_over)
            || coordinator_live
                && !matches!(run.coordinator, Some(Owner::Bot(..)))
                && (args["state"] != "question"
                    || coordinators
                        .get(&meta.id)
                        .is_some_and(|c| run.coordinator == Some(Owner::Terminal(c.pty))));
        return worker_call(
            op,
            &report::whole(op, args)?,
            meta,
            (run_id, run),
            (tasks, tasklists),
            (report_seq, bots.get_mut(&meta.id)),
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
        "task_create" | "task_update" | "task_send" | "task_artifact" | "agent_spawn"
        | "agent_assign" => write::apply(
            s,
            app,
            meta,
            &team,
            Some(pane),
            op,
            args,
            pending,
            &mut c.board,
            live,
            tasks,
            tasklists,
            exited,
            None,
            auto_seq,
        ),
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
            tasks::page(list, args)
        }
        "agent_list" if runs.is_empty() => Ok(json!({
            "workers": [],
            "next": no_worker(args, c, &team, &settings, cli),
        })),
        "agent_list" => Ok(json!(runs)),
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
                tasklists.check_complete(&meta.id, &run_id)?;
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

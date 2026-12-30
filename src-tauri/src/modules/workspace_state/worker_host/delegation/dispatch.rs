//! A call from an agent, by the terminal it comes from.

use super::*;

/// The workers a caller may see, as rows. `by`: a worker sees those of its own
/// parts, and the Coordinator reads which ones a worker leads.
fn rows(
    (s, app, meta): (&Session, &AppHandle, &SpaceMeta),
    live: &mut HashMap<String, Live>,
    list: &[super::super::super::task_list::Task],
    mine: impl Fn(&Live) -> bool,
    by: Option<&str>,
) -> Vec<Value> {
    let settings = agent_settings(app);
    let state = app.state::<PtyState>();
    let space = s.model.spaces().iter().find(|s| s.meta.id == meta.id);
    let own = by.and_then(|run| task_of(list, run));
    if by.is_some() && own.is_none() {
        return Vec::new();
    }
    let ids: Vec<String> = live
        .iter()
        .filter(|(id, r)| {
            let part = || task_of(list, id).and_then(|t| t.split_from());
            mine(r) && own.is_none_or(|own| part() == Some(own.id))
        })
        .map(|(id, _)| id.clone())
        .collect();
    let mut rows = Vec::new();
    for id in ids {
        let leader = parts::leader(live, list, &id);
        let leads = leader.and_then(|l| live.get(&l)).map(|l| l.name.clone());
        let Some(run) = live.get_mut(&id) else {
            continue;
        };
        if let Some(tab) = space.and_then(|s| s.tabs.iter().find(|t| t.id == run.tab)) {
            run.name.clone_from(&tab.title);
        }
        let mut row = public_run(&id, run, &settings);
        if let Some(target) = state.pane_target(run.pane, Some(run.pty)) {
            add_output(
                &mut row,
                target.link.last_output(),
                target.link.quiet_since().is_some(),
            );
        }
        if by.is_some() {
            row["part"] = json!(true);
        } else if let Some(name) = leads {
            row["reportsTo"] = json!(name);
        }
        rows.push(row);
    }
    rows
}

fn task_of<'a>(
    list: &'a [super::super::super::task_list::Task],
    run: &str,
) -> Option<&'a super::super::super::task_list::Task> {
    list.iter().find(|t| t.runs.iter().any(|r| r == run))
}

fn named<'a>(rows: &'a [Value], name: &Value) -> Result<&'a Value, String> {
    let mut matching = rows.iter().filter(|r| r["name"] == *name);
    let item = matching.next().ok_or("not_found")?;
    if matching.next().is_some() {
        return Err("ambiguous_name".into());
    }
    Ok(item)
}

/// Accepts a reported result and closes its task.
pub(super) fn complete(
    by: Option<&str>,
    item: &Value,
    args: &Value,
    (at, gate): (&evidence::pulls::At, &mut evidence::pulls::Gate),
    live: &mut HashMap<String, Live>,
    tasks: &mut tasks::Tasks,
    tasklists: &mut tasks::TaskLists,
) -> Result<Value, String> {
    let space = at.space();
    let run_id = item["runId"].as_str().ok_or("not_found")?;
    let run = live.get(run_id).ok_or("not_found")?;
    if args["revision"].as_u64() != Some(u64::from(run.task_revision)) {
        return Err("stale_context".into());
    }
    if by.is_some() && parts::leader(live, tasklists.tasks(space), run_id).as_deref() != by {
        return Err("not_your_part".into());
    }
    if run.report_state.as_deref() != Some("done") || run.inbox.pending.is_some() || run.complete {
        return Err("stale_context".into());
    }
    at.complete(gate, tasklists, run_id)?;
    tasklists.complete_run(space, run_id, live, clock())?;
    tasks.touch(space);
    Ok(json!({"status":"complete"}))
}

/// Ends a worker that Tyller started by itself, with the workers of its parts.
fn stop(
    (s, app, meta): (&Session, &AppHandle, &SpaceMeta),
    host: &mut Workers,
    run_id: &str,
) -> Result<Value, String> {
    let state = app.state::<PtyState>();
    let end = |run: &Live| crate::modules::pty::worker::stop(app, &state, run.pty);
    let run = host.live.get(run_id).ok_or("not_found")?;
    let (pty, provider, epoch) = (run.pty, run.provider.clone(), run.epoch);
    end(run)?;
    let scope = SpaceScope::new(s.stamp.boot_id.as_str(), &meta.id, "worker").map_err(failure)?;
    let view = HostView {
        scope: &scope,
        enabled: true,
        activation_epoch: epoch,
        permissions: Permissions::none(),
        now_ms: clock(),
    };
    let task = host.tasklists.run_task(&meta.id, run_id);
    let _ = host.registry.record_exit(&view, run_id, &pty.to_string());
    continuation::leave_run_bare(
        &mut host.live,
        &mut host.tasks,
        &mut host.exited,
        &mut host.tasklists,
        run_id,
        Some("stopped"),
        true,
    );
    if let Some(task) = task {
        host.stop_parts(&view, task, "stopped", end);
    }
    allow::log_auto_stop(&meta.id, &provider);
    Ok(json!({"status":"stopped","runId":run_id}))
}

pub(super) fn dispatch_scoped(
    s: &super::super::super::Session,
    app: &AppHandle,
    (pane, pty): (u32, u32),
    op: &str,
    args: &Value,
    pending: &mut Option<PendingStart>,
    (prepared, gate): (&mut evidence::PreparedReport, &mut evidence::pulls::Gate),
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
    let at = evidence::pulls::At::new(s, meta, &team);
    let Workers {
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
        let own_part = parts::OPS.contains(&op);
        if !own_part && !worker_op_supported(op) {
            return Err("permission_denied".into());
        }
        // Any call but the tool listing proves the agent has its task.
        if !op.is_empty() {
            run.called();
        }
        if own_part {
            let owner = run.coordinator.clone();
            let mine = |r: &Live| current(r) && r.coordinator == owner;
            let list = tasklists.tasks(&meta.id);
            let found = match op {
                "agent_list" | "agent_status" | "agent_stop" | "task_complete" => {
                    rows((s, app, meta), live, list, mine, Some(&run_id))
                }
                _ => Vec::new(),
            };
            match op {
                "agent_list" => return Ok(json!(found)),
                "agent_status" => return named(&found, &args["name"]).cloned(),
                "task_complete" => {
                    let item = named(&found, &args["name"])?;
                    return complete(
                        Some(&run_id),
                        item,
                        args,
                        (&at, gate),
                        live,
                        tasks,
                        tasklists,
                    );
                }
                "agent_stop" => {
                    let id = named(&found, &args["name"])?["runId"].as_str();
                    let id = id.ok_or("not_found")?;
                    let session = Caller::host_session(meta)?;
                    let own = live.get(id).zip(owner.as_ref()).is_some_and(|(r, owner)| {
                        let epoch = u64::from(pref.activation_epoch);
                        allow::own_worker(r, owner, &meta.id, epoch, &session)
                    });
                    if !own {
                        return Err(parts::OWNER_KEEPS.into());
                    }
                    return stop((s, app, meta), &mut host, id);
                }
                _ => (),
            }
            let board = match &owner {
                Some(Owner::Bot(key, _)) => bots.get_mut(&key.id),
                Some(Owner::Terminal(_)) if coordinator_live => {
                    coordinators.get_mut(&meta.id).map(|c| &mut c.board)
                }
                _ => None,
            };
            let board = board.filter(|b| Some(&b.owner) == owner.as_ref());
            let lead = parts::Lead {
                s,
                app,
                meta,
                team: &team,
                pane,
                run: &run_id,
            };
            let mut hold = parts::Hold {
                live,
                tasks,
                tasklists,
                exited,
                auto_seq,
            };
            return match op {
                "agent_spawn" | "agent_assign" => {
                    parts::start(&lead, &mut hold, board, op, args, pending)
                }
                _ => parts::change(&lead, gate, &mut hold, board, op, args),
            };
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
        let args = report::whole(op, args)?;
        let task = tasklists.run_task(&meta.id, &run_id);
        if op == "task_report" && args["state"] == "done" {
            parts::check_done(tasklists.tasks(&meta.id), task)?;
        }
        let list = tasklists.tasks(&meta.id);
        let leader = parts::leader(live, list, &run_id);
        let split = parts::offered(&team, list, task);
        let own = parts::rows(live, list, task);
        let run = live.get_mut(&run_id).ok_or("stale_context")?;
        let checked = if op == "task_report" && args["state"] == "done" {
            if !bound
                && leader.is_none()
                && !matches!(run.coordinator, Some(Owner::Bot(..)))
                && task.is_some()
            {
                at.complete(gate, tasklists, &run_id)?;
            }
            let now = evidence::Report::read(tasklists, meta, &team, &run_id, run)?;
            evidence::Report::confirm(now, prepared.take(), tasklists)?
        } else {
            None
        };
        let previous = run.task_revision;
        let mut answer = worker_call(
            op,
            &args,
            meta,
            (run_id.clone(), run),
            (tasks, tasklists),
            (report_seq, bots.get_mut(&meta.id)),
            (bound || leader.is_some(), leader.is_some()),
        )?;
        if let Some((saved, next)) = checked {
            saved.save(tasklists, next);
        }
        match op {
            "" if split => {
                let all = answer.as_array_mut().into_iter();
                all.for_each(|ops| ops.extend(parts::OPS.map(|op| json!(op))));
            }
            "task_list" if !own.is_empty() => answer["tasks"] = json!(own),
            "task_report" if run.task_revision != previous => {
                parts::pass_on(live, leader, &run_id, task)
            }
            _ => (),
        }
        return Ok(answer);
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
    let runs = rows(
        (s, app, meta),
        live,
        tasklists.tasks(&meta.id),
        |r| current(r) && r.coordinator.as_ref() == Some(&owner),
        None,
    );
    if op == "task_update" {
        at.update(gate, tasklists, args)?;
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
            None,
            None,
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
            let item = named(&runs, &args["name"])?;
            if op == "agent_status" {
                return Ok(item.clone());
            }
            let run_id = item["runId"].as_str().ok_or("not_found")?.to_owned();
            if op == "agent_stop" {
                let epoch = u64::from(pref.activation_epoch);
                let own = live.get(&run_id).is_some_and(|r| {
                    allow::auto_stop(team.approval_mode(), r, &owner, &meta.id, epoch)
                        && current(r)
                        && state.pane_target(r.pane, Some(r.pty)).is_some()
                });
                if own {
                    return stop((s, app, meta), &mut host, &run_id);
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
                    Asks::AskFirst.log(&meta.id, &r.provider, op);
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
            complete(None, item, args, (&at, gate), live, tasks, tasklists)
        }
        _ => Err("unsupported".into()),
    }
}

use super::super::super::task_list as list;
use super::*;

const WORKER_IDLE: &str = "worker_idle: this worker has reported and reads no messages now. Use agent_assign with its name and the same task";

#[cfg(unix)]
pub(in super::super::super) fn bot_write(
    s: &Session,
    app: &AppHandle,
    owner: Owner,
    op: &str,
    args: &Value,
    (about, probe, gate): evidence::pulls::Admission<'_>,
    pending: &mut Option<PendingStart>,
) -> Result<Value, String> {
    let Owner::Bot(key, epoch) = &owner else {
        return Err("permission_denied".into());
    };
    let (meta, root) = super::super::super::usage::local_root(&s.model, &key.id)?;
    let pref = meta.orchestration.unwrap_or_default();
    if !pref.enabled || root != key.root || u64::from(pref.activation_epoch) != *epoch {
        return Err("stale_context".into());
    }
    let team = team_store::load(&team_store::path(&s.path, &key.id, &root)?)?;
    let team = starts_all(&owner, team);
    if !team.mcp
        || !matches!(
            op,
            "task_create"
                | "task_update"
                | "ask_owner"
                | "agent_spawn"
                | "agent_assign"
                | "task_send"
        )
    {
        return Err("permission_denied".into());
    }
    let registry = app.state::<Mutex<Workers>>();
    let mut host = registry.lock().map_err(|_| "unavailable")?;
    host.tasks
        .ensure(&key.id, team_store::tasks_path(&s.path, &key.id, &root)?);
    host.ensure_tasklist(&key.id, list::tasklist_path(&s.path, &key.id, &root)?);
    let roots = app.state::<workspace::WorkspaceRegistry>();
    if op == "task_update" {
        evidence::pulls::At::new(s, meta, &team).update(gate, &mut host.tasklists, args)?;
    }
    let candidate = probe
        .take()
        .map(|p| p.confirm(&mut host.tasklists, meta, &team, &roots))
        .transpose()?;
    let lost = host.lost_run(&key.id, args);
    let reviewed = flow::meant(&host.tasklists, &key.id, args);
    let prior = match reviewed.or(lost).as_deref() {
        Some(run) if op == "agent_assign" => {
            let ptys = app.state::<PtyState>();
            let open = |pane| ptys.pane_has_agent(pane);
            match host.reviewed(&s.path, &owner, (run, args), open)? {
                continuation::Reviewed::Go(prior) => Some(prior),
                continuation::Reviewed::Answer(answer) => return Ok(answer),
            }
        }
        _ => None,
    };
    let Workers {
        bots,
        live,
        tasks,
        tasklists,
        exited,
        auto_seq,
        ..
    } = &mut *host;
    let c = bots
        .entry(key.id.clone())
        .or_insert_with(|| Board::new(owner.clone(), pref.activation_epoch));
    if c.owner != owner {
        *c = Board::new(owner, pref.activation_epoch)
    }
    live.values_mut()
        .for_each(|r| r.look(&app.state::<PtyState>()));
    let mut result = c.once(op, args, |c| {
        let named::Bound { args, after } = named::bind(tasklists, &meta.id, op, args, about)?;
        let args = &args;
        let made = apply(
            s,
            app,
            meta,
            &team,
            None,
            op,
            args,
            pending,
            c,
            live,
            tasks,
            tasklists,
            exited,
            prior.as_ref(),
            auto_seq,
            None,
            candidate,
        )?;
        if let Some((parent, task)) = after.zip(made["task"].as_u64()) {
            tasklists.set_parent(&meta.id, task as u32, parent)?;
        }
        Ok(made)
    })?;
    if let Some(id) = result["task"]
        .as_u64()
        .map(|n| n as u32)
        .or_else(|| {
            c.proposals
                .get(result["proposalId"].as_str()?)?
                .member
                .as_ref()?
                .task
        })
        .or_else(|| pending.as_ref()?.member.task)
    {
        c.events.track(id);
        // The chat receipt keeps this, so a turn stays bound to its task.
        if result["proposalId"].is_string() {
            result["task"] = json!(id);
        }
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply(
    s: &Session,
    app: &AppHandle,
    meta: &SpaceMeta,
    team: &Team,
    pane: Option<u32>,
    op: &str,
    args: &Value,
    pending: &mut Option<PendingStart>,
    c: &mut Board,
    live: &mut HashMap<String, Live>,
    tasks: &mut tasks::Tasks,
    tasklists: &mut tasks::TaskLists,
    exited: &[continuation::Past],
    prior: Option<&continuation::Prior>,
    auto_seq: &mut u64,
    by: Option<&str>,
    candidate: Option<evidence::Verified>,
) -> Result<Value, String> {
    let owner = c.owner.clone();
    let model = &s.model;
    let settings = agent_settings(app);
    let state = app.state::<PtyState>();
    let cli = app
        .try_state::<crate::modules::control::ControlState>()
        .and_then(|state| state.cli_path());
    let cli = cli.as_deref();
    let pref = meta.orchestration.unwrap_or_default();
    let root = meta.root.as_deref().ok_or("no_context")?;
    let current = |r: &Live| {
        r.space == meta.id
            && !r.manual
            && !r.hidden
            && r.epoch == u64::from(pref.activation_epoch)
            && state.pane_target(r.pane, Some(r.pty)).is_some_and(|p| {
                pane.is_some() || !r.taken_over && p.owner.as_ref() == meta.terminal_window()
            })
            && terminal_leaf(model, r.tab, r.pane)
                .is_some_and(|(t, m)| !t.private && m.id == meta.id)
    };
    if let Some(id) = args["task"].as_u64() {
        tasklists.recall(&meta.id, id as u32)?;
    }
    let again = (op == "agent_assign")
        .then(|| start_again(args, &meta.id, live, exited, tasks, tasklists))
        .flatten();
    let (op, args) = match &again {
        Some(args) => ("agent_spawn", args),
        None => (op, args),
    };
    if op == "agent_spawn" && args.get("switch").and_then(Value::as_bool).unwrap_or(false) {
        return tasks.switch_receipt(&meta.id, tasklists, live, args, clock());
    }
    if matches!(op, "agent_spawn" | "agent_assign") {
        let at = by_hand::Again {
            space: &meta.id,
            space_name: &meta.name,
            root,
            epoch: u64::from(pref.activation_epoch),
            owner: &owner,
            team,
            settings: &settings,
            cli,
        };
        if let Some(reply) = by_hand::again(&at, op, args, live, tasklists, current)? {
            return Ok(reply);
        }
    }
    let mut taken = parts::taken(live, tasklists.tasks(&meta.id), by);
    taken.extend(flow::authors(live, tasklists, &meta.id, args));
    // A repeated request meets the worker it started itself.
    let reuse = op == "agent_spawn" && !c.known(args)? && {
        let open = |r: &Live| state.pane_target(r.pane, Some(r.pty)).is_some();
        let at = (meta.id.as_str(), &owner);
        let mine = |r: &Live| current(r) && !taken.contains(&r.pty);
        named_worker(args, at, &settings, live, tasklists, mine, open)?
    };
    match op {
        "task_create" if args.get("name").is_none() => {
            let title = args["title"].as_str().ok_or("invalid_params")?;
            let note = args["note"].as_str().unwrap_or("");
            let request_id = args["requestId"].as_str().ok_or("invalid_params")?;
            let parent = args["parentTask"].as_u64().map(|n| n as u32);
            if parent.is_some_and(|id| {
                pane.is_some()
                    || tasklists
                        .task(&meta.id, id)
                        .is_none_or(|t| t.status.is_closed())
            }) {
                return Err("invalid_parent".into());
            }
            let task = tasklists.agent_create(
                &meta.id,
                pane,
                u64::from(pref.activation_epoch),
                request_id,
                title,
                note,
                &done_means(args, if note.trim().is_empty() { title } else { note }),
                clock(),
            )?;
            if let Some(id) = parent {
                tasklists.set_parent(&meta.id, task.id, id)?;
            }
            let task = flow::created(tasklists, &meta.id, task, args, team)?;
            let mut reply =
                json!({"task":task.id,"revision":task.revision,"status":task.status.as_str()});
            flow::verification(&task, &mut reply);
            Ok(reply)
        }
        "task_update" | "ask_owner" => {
            let task = if op == "ask_owner" {
                if pane.is_some() {
                    return Err("permission_denied".into());
                }
                let worker = args["task"]
                    .as_u64()
                    .map(|id| tasklists.worker(&meta.id, id as u32, live))
                    .unwrap_or_default();
                tasklists.ask_owner(&meta.id, args, worker, clock())?
            } else {
                let task_id = args["task"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or("invalid_params")?;
                let revision = args["revision"].as_u64().ok_or("invalid_params")?;
                let status = match args["status"].as_str() {
                    Some(value) => Some(list::Status::parse(value).ok_or("invalid_params")?),
                    None => None,
                };
                let mut change = list::Change {
                    candidate,
                    title: args["title"].as_str().map(str::to_owned),
                    note: args["note"].as_str().map(str::to_owned),
                    done_means: args["doneMeans"].as_str().map(str::to_owned),
                    status,
                    links: args
                        .get("links")
                        .map(|links| serde_json::from_value(links.clone()))
                        .transpose()
                        .map_err(|_| "invalid_params")?
                        .unwrap_or_default(),
                    ..Default::default()
                };
                if pane.is_none() {
                    let old = tasklists.task(&meta.id, task_id).ok_or("not_found")?;
                    if old.status.is_closed() && !args["nextSteps"].is_null() {
                        // A repeat after a lost receipt must not ask a second time.
                        if let Some(next) = list::next_after(tasklists.tasks(&meta.id), task_id) {
                            return Err(format!(
                                "task_closed: its next step is already task #{next}, ask nothing new"
                            ));
                        }
                    }
                    if change.status == Some(list::Status::Done) {
                        evidence::pulls::promises(meta, task_id, args)?;
                    }
                    flow::merge(&mut change, old, args, team, &mut c.late)?;
                    change.names_wait(old)?;
                    change.coordinator(old, args)?;
                    flow::ask(&mut change, old, args, team);
                }
                if pane.is_some() {
                    change.names_result(tasklists.task(&meta.id, task_id).ok_or("not_found")?)?;
                }
                if change == Default::default() {
                    return Err("invalid_params".into());
                }
                let worker = tasklists.worker(&meta.id, task_id, live);
                tasklists
                    .agent_update_detail(&meta.id, pane, task_id, revision, change, worker, clock())
                    .map_err(task_update_error)?
            };
            let task_id = task.id;
            if task.status == list::Status::NeedsYou {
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
            let mut reply = json!({
                "task":task.id,
                "question":task.decision.as_ref().filter(|d|d.revision==task.revision).map(|d|&d.question),
                "revision":task.revision,
                "status":task.status.as_str(),
            });
            if pane.is_none() {
                flow::verification(&task, &mut reply);
            }
            if !args["nextSteps"].is_null() {
                reply["nextTask"] = json!(list::next_after(tasklists.tasks(&meta.id), task_id));
            }
            if let Some(next) = flow::next_after(&owner, tasklists.tasks(&meta.id), task_id) {
                reply["then"] = json!(next);
            }
            // The model has no clock, so it gives minutes. The receipt sets the time.
            if let Some(minutes) = args["remindIn"].as_u64() {
                let due = clock() / 1000 + minutes * 60;
                reply["remindAt"] = json!(if minutes == 0 { 0 } else { due });
                reply["remindWhy"] = args["remindWhy"].clone();
            }
            Ok(reply)
        }
        "task_send" | "task_artifact" => {
            let key = args["id"].as_str().ok_or("invalid_params")?;
            let run = live
                .get_mut(key)
                .filter(|r| current(r) && !r.complete && r.coordinator.as_ref() == Some(&owner))
                .ok_or("not_found")?;
            let root = placement::file_root(run, root)?;
            let roots = app.state::<workspace::WorkspaceRegistry>();
            if !roots.is_authorized(Path::new(root)) {
                return Err("permission_denied".into());
            }
            let file = args["artifact"]
                .as_str()
                .map(|path| confine_to_root(root, path));
            let file = file.transpose().map_err(file_refused)?;
            let revision = args["questionRevision"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok());
            // A worker that has reported reads no inbox, so the chat would wait forever.
            if pane.is_none() && run.has_reported() {
                return Err(WORKER_IDLE.into());
            }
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
            let mut reply = json!({"status":"delivered","runId":key});
            // The chat receipt keeps this, so a turn stays bound to its task.
            if let Some(task) = tasklists.told(key, run, clock()) {
                reply["task"] = json!(task);
            }
            Ok(reply)
        }
        "agent_spawn" if !reuse => {
            let epoch = u64::from(pref.activation_epoch);
            let mut request = args.clone();
            let wants_new = request
                .as_object_mut()
                .and_then(|r| r.remove("newWorker"))
                .is_some_and(|v| v == true);
            let known = c.known(args)?;
            if let Some(name) = args["provider"].as_str().filter(|_| !wants_new && !known) {
                let id = settings.agent_id(name).unwrap_or_else(|| name.to_owned());
                let agent = (id.as_str(), args["model"].as_str());
                let at = (meta.id.as_str(), epoch, root);
                if let Some(run) = free_worker(live, c, at, agent, &taken) {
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
                    let stored = tasklists.task(&meta.id, id).filter(|_| !new_task);
                    by_hand::criteria_saved(c, args, stored)?;
                    let stored = stored.and_then(|t| t.done_means.as_deref());
                    by_hand::add_done_means(&mut request, stored);
                    let start = by_hand::check_brief(args, stored).and_then(|()| {
                        let name = args["name"].as_str().unwrap_or_default();
                        flow::may_start(&owner, tasklists, (&meta.id, id), name, args, team)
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
            }
            let capacity = || {
                if team.approval_mode() != Approval::Always
                    || !allow::at_capacity(live, &meta.id, epoch)
                {
                    return None;
                }
                let finished = allow::finished_own(live, &owner, &meta.id, epoch);
                Some(allow::worker_limit(&owner, finished, cli))
            };
            let (result, fresh) = submit_agent_task(
                c, tasklists, &meta.id, &request, created, team, &settings, capacity,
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
                            team,
                            settings: &settings,
                            root: meta.root.as_deref().unwrap_or_default(),
                            space_id: &meta.id,
                            boot_id: s.stamp.boot_id.as_str(),
                            epoch,
                            followup_ends_live: false,
                            verify: &verify,
                            seq: auto_seq,
                        },
                        clock(),
                    );
                }
            }
            Ok(result)
        }
        "task_create" | "agent_assign" | "agent_spawn" => next_task(
            NextTask {
                s,
                app,
                meta,
                team,
                settings: &settings,
                cli,
                state: &state,
                owner,
                op,
                args,
                live,
                exited,
                prior,
            },
            current,
            c,
            tasklists,
            auto_seq,
            pending,
        ),

        _ => Err("permission_denied".into()),
    }
}

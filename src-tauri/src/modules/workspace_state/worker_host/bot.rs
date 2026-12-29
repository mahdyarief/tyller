use super::super::coordinator_bot::grant::ReadTool;
use super::*;

pub(super) fn visible(run: &Live, owner: &Owner) -> bool {
    matches!(owner,Owner::Bot(key,activation) if key.id==run.space && *activation==run.epoch)
        && run.coordinator.as_ref() == Some(owner)
        && !run.hidden
        && !run.manual
        && !run.taken_over
}

fn agents<'a>(
    runs: impl Iterator<Item = (&'a String, &'a Live)>,
    owner: &Owner,
    name: Option<&str>,
) -> Result<Value, String> {
    let mut rows=runs.filter(|(_,r)|visible(r,owner) && name.is_none_or(|n|n==r.name))
        .map(|(id,r)|{let mut row=json!({"runId":id,"name":r.name,"title":r.title,"status":run_status(r),
            "revision":r.task_revision,"report":r.report,"complete":r.complete,"reportState":r.report_state,"provider":r.provider,"model":r.model,"free":r.is_free()}); r.show_question(&mut row,true); r.add_wait(&mut row); r.add_by_hand(&mut row,name.is_some()); row});
    if name.is_some() {
        let row = rows.next().ok_or("not_found")?;
        if rows.next().is_some() {
            return Err("ambiguous_name".into());
        }
        return Ok(row);
    }
    Ok(Value::Array(rows.collect()))
}

// The journal outlives the proposal board. A pending receipt cannot recreate a review.
#[cfg(unix)]
pub(in super::super) fn refresh_proposal(
    app: &AppHandle,
    owner: &Owner,
    result: &Value,
) -> Result<Value, String> {
    let Owner::Bot(key, _) = owner else {
        return Err("permission_denied".into());
    };
    let registry = app.state::<Mutex<Workers>>();
    let host = registry.lock().map_err(|_| "unavailable")?;
    Ok(match host.bots.get(&key.id).filter(|b| &b.owner == owner) {
        Some(board) => board.refresh_receipt(result),
        None => json!({"proposalId":result["proposalId"],"status":"expired"}),
    })
}

pub(in super::super) fn bot_read(
    app: &AppHandle,
    session: &Session,
    owner: Owner,
    tool: ReadTool,
    args: &Value,
) -> Result<Value, String> {
    let Owner::Bot(key, _) = &owner else {
        return Err("not granted".into());
    };
    let registry = app.state::<Mutex<Workers>>();
    let host = registry.lock().map_err(|_| "unavailable")?;
    let state = app.state::<PtyState>();
    let runs = host.live.iter().filter(|(_, r)| {
        visible(r, &owner)
            && terminal_leaf(&session.model, r.tab, r.pane).is_some_and(|(t, m)| {
                !t.private
                    && m.id == key.id
                    && m.root.as_ref() == Some(&key.root)
                    && state
                        .pane_target(r.pane, Some(r.pty))
                        .is_some_and(|p| p.owner.as_ref() == m.terminal_window())
            })
    });
    if tool == ReadTool::AgentList {
        return agents(runs, &owner, None);
    }
    let path = super::super::task_list::tasklist_path(&session.path, &key.id, &key.root)?;
    let saved;
    let finished = if host.tasks.is_loaded(&key.id) {
        host.tasks.finished(&key.id)
    } else {
        // After a restart nothing may have opened this Space yet.
        saved = tasks::saved(&super::super::team_store::tasks_path(
            &session.path,
            &key.id,
            &key.root,
        )?);
        &saved
    };
    let attempts = tasks::Attempts {
        seen: runs.map(|(id, run)| (id.as_str(), run)).collect(),
        live: &host.live,
        finished,
    };
    if tool == ReadTool::TaskList {
        return host.tasklists.bot_tasks(&key.id, &path, &attempts);
    }
    let name = args["name"].as_str().ok_or("invalid_params")?;
    let tasks = host.tasklists.peek(&key.id, &path)?;
    worker(&attempts, &tasks, &owner, name)
}

/// One worker by name with its whole report, also after it ended.
fn worker(
    attempts: &tasks::Attempts,
    tasks: &[super::super::task_list::Task],
    owner: &Owner,
    name: &str,
) -> Result<Value, String> {
    let ids: Vec<_> = attempts.seen.keys().map(|id| (*id).to_owned()).collect();
    let runs = ids.iter().map(|id| (id, attempts.seen[id.as_str()]));
    match agents(runs, owner, Some(name)) {
        Ok(mut row) => {
            let of =
                |t: &&super::super::task_list::Task| t.runs.iter().any(|r| row["runId"] == **r);
            let task = tasks.iter().find(of).map(|t| t.id);
            row["task"] = json!(task);
            Ok(row)
        }
        Err(error) if error == "not_found" => attempts.ended(tasks, name).ok_or(error),
        Err(error) => Err(error),
    }
}

impl Workers {
    pub(super) fn bot_events(
        &mut self,
        s: &Session,
    ) -> Vec<super::super::coordinator_bot::events::Batch> {
        self.keep_workers(&s.path);
        let mut batches = vec![];
        for (id, b) in &mut self.bots {
            let Ok((meta, root)) = super::super::usage::local_root(&s.model, id) else {
                continue;
            };
            let pref = meta.orchestration.unwrap_or_default();
            if !pref.enabled || !b.current(id, &root, u64::from(pref.activation_epoch)) {
                continue;
            }
            for t in self.tasklists.tasks(id) {
                b.events
                    .changed(t.id, t.revision, t.status.as_str(), &t.title);
            }
            b.events.closed(id, self.tasklists.tasks(id));
            if let Some(batch) = b.events.take(&s.path, &b.owner) {
                batches.push(batch)
            }
        }
        batches
    }
}

#[cfg(all(test, target_os = "linux"))]
impl Workers {
    pub(crate) fn install_test_worker(&mut self, owner: Owner) {
        let mut run = super::tests::live("s");
        run.epoch = 1;
        run.coordinator = Some(owner.clone());
        self.live.insert("worker-1".into(), run);
        self.bots
            .insert("s".into(), delegation::Board::new(owner, 1));
    }
    pub(crate) fn test_agents(&self, owner: &Owner) -> Value {
        agents(self.live.iter(), owner, None).unwrap()
    }
    pub(crate) fn test_report(
        &mut self,
        path: &std::path::Path,
        message: &str,
    ) -> super::super::coordinator_bot::events::Batch {
        let board = self.bots.get_mut("s").unwrap();
        assert!(visible(&self.live["worker-1"], &board.owner));
        board.events.push("worker-1", Some(5), message.into());
        board.events.take(path, &board.owner).unwrap()
    }
}

/// Saves what follows from the change before the change itself is saved.
pub(in super::super) type Prepare<'a> =
    &'a mut dyn FnMut(&super::super::task_list::Task) -> Result<(), String>;

pub(in super::super) fn answer_task(
    app: &AppHandle,
    c: &super::super::coordinator_bot::Context,
    ask: &super::super::coordinator_bot::TaskAnswer,
    prepare: Prepare,
) -> Result<(), String> {
    change_list(app, c, true, "Could not save your answer.", |list, now| {
        let (id, close) = (ask.task, ask.close);
        let task = super::super::task_list::answer(list, id, ask.revision, &ask.text, close, now)?;
        prepare(&task)?;
        Ok((task.status.is_closed().then_some(id), ()))
    })
}

/// Asks the owner about lost work that no review will go on with.
pub(in super::super) fn ask_lost(
    app: &AppHandle,
    c: &super::super::coordinator_bot::Context,
    id: u32,
) -> Result<(), String> {
    use super::super::task_list::LOST_NOTE;
    change_list(app, c, false, "unavailable", |list, now| {
        let mut tasks = list.tasks.iter_mut();
        let waits = tasks.find(|t| t.id == id && t.note == LOST_NOTE && !t.proposed);
        waits.ok_or("stale_context")?.ask_lost(now);
        Ok((None, ()))
    })
}

/// Whether the task of this Space names this commit or pull request.
pub(in super::super) fn has_link(app: &AppHandle, space: &str, task: u32, link: &str) -> bool {
    app.state::<Mutex<Workers>>().lock().is_ok_and(|host| {
        host.tasklists
            .task(space, task)
            .is_some_and(|t| t.links.iter().any(|known| known == link))
    })
}

/// The task of a chat request that ended without one.
pub(in super::super) fn track_request(
    app: &AppHandle,
    c: &super::super::coordinator_bot::Context,
    request: &str,
    since: u64,
    named: Option<u64>,
) -> Result<u32, String> {
    change_list(app, c, true, "unavailable", |list, now| {
        Ok((None, record_request(list, request, since, now, named)?))
    })
}

/// One request makes one task. The list itself remembers it, so a restart or a
/// second try finds the task by its title and time.
///
/// The host cannot tell finished work from a claim, so the task waits for a look.
pub(in super::super) fn record_request(
    list: &mut super::super::task_list::TaskList,
    request: &str,
    since: u64,
    now: u64,
    named: Option<u64>,
) -> Result<u32, String> {
    use super::super::task_list::{self, Change, Status};
    // "Go on" is about the open task its turn named, not new work.
    let open = |t: &&task_list::Task| Some(u64::from(t.id)) == named && !t.status.is_closed();
    if let Some(task) = list.tasks.iter().find(open) {
        return Ok(task.id);
    }
    let first = request.trim().lines().next().unwrap_or_default();
    let title = task_list::one_line(first, task_list::MAX_TITLE);
    let note = task_list::one_line(request, task_list::MAX_NOTE);
    let known = |t: &&task_list::Task| t.title == title && t.created_at >= since;
    if let Some(task) = list.tasks.iter().find(known) {
        return Ok(task.id);
    }
    let note = if note == title { "" } else { &note };
    let task = task_list::create(list, &title, note, now).map_err(tasks::error_code)?;
    let change = Change {
        status: Some(Status::Waiting),
        ..Default::default()
    };
    task_list::agent_update(
        list,
        task.id,
        task.revision,
        change,
        Default::default(),
        now,
    )
    .map_err(tasks::error_code)?;
    Ok(task.id)
}

/// Changes the list of the chat's Space for its sender and saves it at once.
/// `change` also names a task it closed. Only what a person asks for needs the
/// rights of that person.
pub(super) fn change_list<T>(
    app: &AppHandle,
    c: &super::super::coordinator_bot::Context,
    asked: bool,
    unsaved: &str,
    change: impl FnOnce(&mut super::super::task_list::TaskList, u64) -> Result<(Option<u32>, T), String>,
) -> Result<T, String> {
    use super::super::task_list;
    let order = tasks::lock_flush();
    let result = app.state::<WorkspaceService>().with_session(|s| {
        let (meta, root) = super::super::usage::local_root(&s.model, &c.space.id)?;
        let pref = meta.orchestration.unwrap_or_default();
        if s.path != c.workspace
            || !pref.enabled
            || root != c.space.root
            || u64::from(pref.activation_epoch) != c.activation
        {
            return Err("stale_context".into());
        }
        if asked && !c.caller.context(app, meta)?.1.allows(Permission::Assign) {
            return Err("not granted".into());
        }
        let path = task_list::tasklist_path(&s.path, &meta.id, &root)?;
        let registry = app.state::<Mutex<Workers>>();
        let mut host = registry.lock().map_err(|_| "unavailable")?;
        host.ensure_tasklist(&meta.id, path.clone());
        host.follow_proposals(&meta.id, clock());
        let (mut list, _) = host
            .tasklists
            .list_and_dirty(&meta.id)
            .ok_or("unavailable")?;
        let now = clock();
        let (closed, result) = change(&mut list, now)?;
        let bytes = task_list::encode_list(&list).map_err(|e| e.to_string())?;
        if !tasks::flush(vec![(path, bytes)]).is_empty() {
            return Err(unsaved.into());
        }
        host.tasklists.restore(&meta.id, list, false);
        if let Some(id) = closed {
            host.close_task_side_effects(&meta.id, id, now)
        }
        Ok(result)
    })?;
    drop(order);
    panel_topic::sync(app, None);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_request_is_one_waiting_task_until_the_list_is_full() {
        use super::super::super::task_list::{SetBy, Status, TaskList, MAX_OPEN};
        let mut list = TaskList::new();
        let text = format!("  Fix\u{202e} it\n{}", "x".repeat(300));
        let id = record_request(&mut list, &text, 100, 110, None).unwrap();
        let task = list.task(id).unwrap();
        assert_eq!(
            (task.title.as_str(), task.status),
            ("Fix it", Status::Waiting)
        );
        assert_eq!(
            (task.set_by, task.note.chars().count()),
            (SetBy::Agent, 240)
        );
        // Found again also when closed. The same words sent later are new work.
        list.tasks[0].status = Status::Done;
        assert_eq!(record_request(&mut list, &text, 100, 120, None), Ok(id));
        assert_ne!(record_request(&mut list, &text, 115, 120, None), Ok(id));
        // The turn was about an open task, so its words make no second one.
        let open = record_request(&mut list, "Fix P2", 200, 210, None).unwrap();
        let before = list.tasks.len();
        let near = |list: &mut TaskList, named| {
            record_request(list, "lanjut P2", 220, 230, Some(u64::from(named)))
        };
        assert_eq!(near(&mut list, open), Ok(open));
        assert_eq!(list.tasks.len(), before);
        list.tasks[before - 1].status = Status::Done;
        assert_ne!(near(&mut list, open), Ok(open), "a closed task is not it");
        for i in list.open_count()..MAX_OPEN {
            record_request(&mut list, &format!("Task {i}"), 0, 1, None).unwrap();
        }
        assert_eq!(list.open_count(), MAX_OPEN);
        let error = record_request(&mut list, "More", 0, 1, None).unwrap_err();
        assert_eq!(error, "queue_full");
    }
    use crate::modules::workspace_state::coordinator_bot::SpaceKey;
    #[test]
    fn status_never_adopts_terminal_or_other_space() {
        let key = SpaceKey {
            id: "s".into(),
            root: "/root".into(),
        };
        let owner = Owner::Bot(key.clone(), 5);
        let mut runs = HashMap::new();
        for (id, scope) in [
            ("terminal", Owner::Terminal(5)),
            (
                "other",
                Owner::Bot(
                    SpaceKey {
                        id: "x".into(),
                        ..key.clone()
                    },
                    5,
                ),
            ),
            ("old", Owner::Bot(key.clone(), 4)),
            (
                "root",
                Owner::Bot(
                    SpaceKey {
                        root: "/other".into(),
                        ..key
                    },
                    5,
                ),
            ),
            ("ours", owner.clone()),
        ] {
            let mut run = super::super::tests::live("s");
            run.coordinator = Some(scope);
            runs.insert(id.to_string(), run);
        }
        assert_eq!(
            agents(runs.iter(), &owner, Some("tab")).unwrap()["runId"],
            "ours"
        );
        assert_eq!(
            agents(runs.iter(), &owner, None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        runs.get_mut("ours").unwrap().taken_over = true;
        assert!(agents(runs.iter(), &owner, Some("tab")).is_err());
    }

    #[test]
    fn task_reads_never_quarantine_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.json");
        let lists = tasks::TaskLists::default();
        let live = HashMap::new();
        let attempts = tasks::Attempts {
            seen: HashMap::new(),
            live: &live,
            finished: &[],
        };
        let read = || lists.bot_tasks("s", &path, &attempts);
        assert_eq!(read().unwrap(), json!({"tasks":[]}));
        std::fs::write(&path, b"bad").unwrap();
        assert!(read().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"bad");
    }
}

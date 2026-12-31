//! The saved leaf owns reconnection and CLI resume. Never submit the old brief.
use super::*;
use std::path::Path;

/// Check the saved run at fresh spawn, before applying worker permissions.
pub(crate) fn worker_pane(service: &WorkspaceService, tab: u32, leaf: u32, agent: &str) -> bool {
    service
        .with_session(|s| {
            let Some((term, space)) = terminal_leaf(&s.model, tab, leaf) else {
                return Ok(false);
            };
            if term.private {
                return Ok(false);
            }
            let (_, root) = usage::local_root(&s.model, &space.id)?;
            let path = team_store::tasks_path(&s.path, &space.id, &root)?;
            Ok(tasks::read(&path).iter().any(|r| {
                r.state == "running"
                    && r.provider == agent
                    && r.pane.is_some_and(|(t, l, _)| t == tab && l == leaf)
            }))
        })
        .unwrap_or(false)
}

impl Workers {
    /// Names the tab of a worker lost in a restart while it is still open, so
    /// that its task can lead there.
    pub(super) fn show_lost_tabs(&self, model: &Workspace, space: &str, response: &mut Value) {
        for row in response["finished"].as_array_mut().into_iter().flatten() {
            let lost = self
                .tasks
                .finished(space)
                .iter()
                .find(|t| t.state == "unknown" && row["taskId"] == t.task_id.as_str());
            if let Some((tab, leaf, _)) = lost.and_then(|t| t.pane) {
                if terminal_leaf(model, tab, leaf)
                    .is_some_and(|(term, owner)| !term.private && owner.id == space)
                {
                    row["tabId"] = json!(tab);
                }
            }
        }
    }
}

/// What the Coordinator reads about a worker that a restart ended: what it last
/// reported, or what an earlier worker of the task did.
fn event(task: &task_list::Task, runs: &[tasks::Task], attached: &HashSet<u32>) -> String {
    let find = |id: &String| runs.iter().find(|r| r.task_id == *id);
    let newest = task.current_run().and_then(find);
    let name = newest.map_or("Worker", |r| r.tab_name.as_str());
    let mut text = format!("{name} · exited · {}", task_list::LOST_EVENT);
    if newest.is_some_and(|r| r.pane.is_some_and(|(_, _, pty)| attached.contains(&pty))) {
        text.push_str(" Its terminal is still open and it may still work there.");
    }
    let told = task.runs.iter().rev().filter_map(find);
    match told.into_iter().find(|r| r.report.is_some()) {
        Some(r) if task.reported() => {
            text.push_str(" It had reported done. Check that result: ");
            text.push_str(r.report.as_deref().unwrap_or_default());
        }
        Some(r) => text.push_str(&format!(
            " It reported no result. The last report on this task, by {}: {}",
            r.tab_name,
            r.report.as_deref().unwrap_or_default()
        )),
        None => text.push_str(" No report is known."),
    }
    text
}

/// Gives the lost work of a chat's workers back to its Coordinator, also work that
/// an earlier version left with the owner. The rest gets a question on first use.
fn hand_over(
    workspace: &Path,
    key: &coordinator_bot::SpaceKey,
    epoch: u64,
    attached: &HashSet<u32>,
) -> Result<(), String> {
    let list_path = task_list::tasklist_path(workspace, &key.id, &key.root)?;
    let journal = coordinator_bot::journal::directory(workspace, key)?;
    if !list_path.is_file() || !journal.is_dir() {
        return Ok(());
    }
    let mut list = task_list::load(&list_path).map_err(|_| "unreadable")?;
    let runs = tasks::saved(&team_store::tasks_path(workspace, &key.id, &key.root)?);
    let mut inbox = coordinator_bot::events::Inbox::default();
    let mut changed = false;
    for task in list.tasks.iter_mut().filter(|t| t.lost(&[])) {
        let Some(run) = task.current_run().cloned() else {
            continue;
        };
        if !coordinator_bot::delegation::reviews(workspace, key, epoch, &run, task.id) {
            continue;
        }
        inbox.push(&run, Some(task.id), event(task, &runs, attached));
        task.hand_over(clock());
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    let bytes = task_list::encode_list(&list).map_err(|e| e.to_string())?;
    crate::modules::fs::file::write_atomic(&list_path, &bytes).map_err(|e| e.to_string())?;
    // Without its event the Coordinator gets no review, and then the owner is asked.
    if let Some(batch) = inbox.take(workspace, &Owner::Bot(key.clone(), epoch)) {
        batch.append(&mut *coordinator_bot::journal::open(workspace, key)?)?;
    }
    Ok(())
}

pub(in super::super) fn recover_terminals(app: &AppHandle, attached: &HashSet<u32>) {
    let _ = app.state::<WorkspaceService>().with_session(|s| {
        for space in s.model.spaces() {
            let Ok((meta, root)) = usage::local_root(&s.model, &space.meta.id) else {
                continue;
            };
            let key = coordinator_bot::SpaceKey {
                id: meta.id.clone(),
                root,
            };
            let pref = meta.orchestration.unwrap_or_default();
            if pref.enabled
                && hand_over(&s.path, &key, pref.activation_epoch.into(), attached).is_err()
            {
                log::warn!("Could not hand lost work to the Coordinator");
            }
        }
        Ok(())
    });
}

#[test]
fn only_a_lost_worker_whose_tab_is_still_open_names_it() {
    use tyller_state::workspace::{TabKind, WorkspaceCommand};
    let mut model = Workspace::new();
    let (name, root, env) = ("A".into(), None, Default::default());
    model
        .apply(WorkspaceCommand::CreateSpace { name, root, env }, 1.)
        .unwrap();
    let space = model.active_id().unwrap().to_owned();
    let open = model.spaces().iter().find(|s| s.meta.id == space).unwrap();
    let (tab, leaf) = open
        .tabs
        .iter()
        .find_map(|t| match &t.kind {
            TabKind::Terminal(term) => Some((t.id, term.tree.leaf_ids()[0])),
            _ => None,
        })
        .unwrap();
    let entry = |id: &str, state: &str, tab: u32| {
        json!({"pane": [tab, leaf, 9], "taskId": id, "title": id, "tabName": id,
            "provider": "test-agent", "state": state, "startedAt": 1, "endedAt": 2})
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.json");
    let saved = json!({"tasks": [entry("lost", "running", tab),
        entry("closed", "running", tab + 100), entry("done", "done", tab)]});
    std::fs::write(&path, saved.to_string()).unwrap();
    let mut host = Workers::default();
    host.tasks.ensure(&space, path);
    let rows = |space: &str| {
        let ids = ["lost", "closed", "done"].map(|id| json!({"taskId": id}));
        let mut response = json!({ "finished": ids });
        host.show_lost_tabs(&model, space, &mut response);
        [0, 1, 2].map(|i| response["finished"][i]["tabId"].as_u64())
    };
    assert_eq!(rows(&space), [Some(u64::from(tab)), None, None]);
    assert_eq!(rows("other"), [None, None, None]);
}

/// Three tasks as a stopped app leaves them: one that an older version left with
/// the owner, one whose worker had reported, and one without a chat Coordinator.
#[test]
fn lost_work_goes_to_the_coordinator_and_only_the_rest_asks_the_owner() {
    use coordinator_bot::{delegation, journal, SpaceKey};
    use task_list::{Status, WorkerEvent};
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace.json");
    let key = SpaceKey {
        id: "s".into(),
        root: "/root".into(),
    };
    drop(journal::open(&workspace, &key).unwrap());
    let list_path = task_list::tasklist_path(&workspace, "s", "/root").unwrap();
    let runs_path = team_store::tasks_path(&workspace, "s", "/root").unwrap();
    let mut list = task_list::TaskList::new();
    let mut start = |title: &str, runs: &[&str]| {
        let id = task_list::create(&mut list, title, "", 1).unwrap().id;
        for run in runs {
            let run = (*run).to_owned();
            task_list::worker_event(&mut list, id, WorkerEvent::Started { run }, true, 2).unwrap();
        }
        id
    };
    let (sync, build, own) = (
        start("Sync", &["first", "second"]),
        start("Build", &["built"]),
        start("Own", &["mine"]),
    );
    let run = "built".to_owned();
    task_list::worker_event(&mut list, build, WorkerEvent::ReportedDone { run }, true, 3).unwrap();
    list.tasks[1].status = Status::InProgress;
    // The owner once picked this work as a next step, and an old version gave up on it.
    let old = "Worker disconnected. Check the terminal before restarting the task.";
    let mut saved = serde_json::to_value(&list).unwrap();
    saved["tasks"][0]["status"] = json!("needs_you");
    saved["tasks"][0]["note"] = json!(old);
    saved["tasks"][0]["decision"] = json!({"revision":1,"question":"What should happen next?",
        "choices":["Sync"],"recommended":null,"confirm":false,"answer":"Sync","next":9});
    std::fs::write(&list_path, saved.to_string()).unwrap();
    let record = |id: &str, state: &str, report: Value| {
        json!({"taskId":id,"title":id,"tabName":format!("w-{id}"),"provider":"test-agent",
            "state":state,"report":report,"startedAt":1,"endedAt":2})
    };
    let dead = "Check the worker terminal before restarting this task.";
    let runs = json!({"tasks":[record("second","unknown",json!(dead)),
        record("built","running",json!("Built and pushed 2ed720b")),
        record("first","done",json!("Pushed 1a2b3c4")), record("mine","running",Value::Null)]});
    std::fs::write(&runs_path, runs.to_string()).unwrap();
    let owner = Owner::Bot(key.clone(), 1);
    for (task, run) in [(sync, "second"), (build, "built")] {
        delegation::approved(&workspace, Some(&owner), task, run, None, false);
    }

    for _ in 0..2 {
        hand_over(&workspace, &key, 1, &HashSet::new()).unwrap();
    }
    let mut host = Workers::default();
    host.tasks.ensure("s", runs_path);
    host.ensure_tasklist("s", list_path);
    let shown = |id| host.tasklists.task("s", id).unwrap();
    assert_eq!(shown(sync).note, task_list::LOST_NOTE);
    assert_eq!(shown(build).note, task_list::REVIEW_NOTE);
    for id in [sync, build] {
        assert_eq!(shown(id).status, Status::Waiting);
    }
    assert!(shown(own).pending(), "nobody else can go on with it");
    assert!(host
        .tasks
        .finished("s")
        .iter()
        .all(|t| t.report.as_deref() != Some(dead)));

    let page = journal::open(&workspace, &key).unwrap().page(None).unwrap();
    let told: Vec<_> = page
        .records
        .iter()
        .map(|r| serde_json::to_value(&r.item).unwrap()["summary"].to_string())
        .collect();
    assert_eq!(told.len(), 2, "once, however often it starts: {told:?}");
    assert!(told[0].contains("w-second · exited · ") && told[0].contains("Pushed 1a2b3c4"));
    assert!(told[1].contains("had reported done") && told[1].contains("2ed720b"));
}

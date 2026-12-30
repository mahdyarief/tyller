use super::*;
use crate::modules::github::{
    checks::tests::{read, request, Fake},
    GithubState,
};
use crate::modules::workspace_state::{
    task_list::{self, Change, TaskList, WorkerEvent},
    worker_host::tests::live,
    worker_roles::CoordinatorAccess,
};
use std::sync::atomic::Ordering::SeqCst;

fn meta() -> SpaceMeta {
    let mut model = Workspace::new();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Synthetic".into(),
                root: Some("/work".into()),
                env: WorkspaceEnv::Local,
            },
            1.0,
        )
        .unwrap();
    model.spaces()[0].meta.clone()
}

fn list(space: &str) -> tasks::TaskLists {
    let mut lists = tasks::TaskLists::default();
    lists.create(space, "Review", "", 1).unwrap();
    lists.edit(space, |l| {
        l.tasks[0].links = vec!["#13".into(), "#12".into()]
    });
    lists
}

fn done() -> Change {
    Change {
        status: Some(Status::Done),
        note: Some("Reviewed".into()),
        ..Default::default()
    }
}

#[test]
fn open_or_offline_stays_open_then_fresh_merge_allows_done_in_both_modes() {
    for access in [CoordinatorAccess::Limited, CoordinatorAccess::Full] {
        let team = Team {
            access: Some(access),
            ..Default::default()
        };
        let meta = meta();
        let at = At {
            workspace: Path::new("test"),
            meta: &meta,
            team: &team,
        };
        let space = &meta.id;
        let host = Mutex::new(list(space));
        let fake = Fake::default();
        let args = json!({"task":1,"revision":1,"status":"done"});
        let attempt = |gate: &mut Gate| {
            let mut lists = host.lock().unwrap();
            at.update(gate, &mut lists, &args)?;
            lists.agent_update(space, None, 1, 1, done(), Default::default(), 2)
        };
        let close = || {
            checked(
                (),
                |gate, _| attempt(gate),
                |r| {
                    assert!(host.try_lock().is_ok(), "released worker lock");
                    read(&fake, r, None)
                },
                |_| Ok(()),
                |batch| assert_eq!(batch.rows.len(), 2),
            )
        };
        for state in [Some(GithubState::Open), None, Some(GithubState::Closed)] {
            fake.states.lock().unwrap().remove(&12);
            if let Some(state) = state {
                fake.states.lock().unwrap().insert(12, state);
            }
            assert!(close().unwrap_err().starts_with("task_held:"));
            let lists = host.lock().unwrap();
            let task = lists.task(space, 1).unwrap();
            assert_eq!(task.revision, 1);
            assert_eq!(task.status, Status::Planned);
        }
        fake.states.lock().unwrap().insert(12, GithubState::Merged);
        assert_eq!(close().unwrap().status, Status::Done);
        assert_eq!(
            host.lock().unwrap().task(space, 1).unwrap().status,
            Status::Done
        );
        assert_eq!(fake.reads.load(SeqCst), 8);
    }
}

#[test]
fn an_unmerged_child_keeps_its_run_until_task_complete_can_retry() {
    let meta = meta();
    let space = &meta.id;
    let team = Team::default();
    let at = At {
        workspace: Path::new("test"),
        meta: &meta,
        team: &team,
    };
    let mut lists = list(space);
    let mut run = live(space);
    run.set_report_state("finished", None, Some("done"));
    let mut runs = HashMap::from([("run".to_owned(), run)]);
    lists
        .start_run(space, Some(1), "run", "Review", false, 2)
        .unwrap();
    let event = WorkerEvent::ReportedDone { run: "run".into() };
    lists.run_event(space, "run", "Review", event, true, 3);
    let fake = Fake::default();
    for merged in [false, true] {
        if merged {
            fake.states.lock().unwrap().insert(12, GithubState::Merged);
        }
        let result: Result<(), String> = checked(
            (),
            |gate, _| {
                at.complete(gate, &lists, "run")?;
                lists.complete_run(space, "run", &mut runs, 4)
            },
            |r| read(&fake, r, None),
            |_| Ok(()),
            |_| {},
        );
        assert_eq!(result.is_ok(), merged, "{result:?}");
        assert_eq!(runs["run"].complete, merged);
        assert_eq!(lists.task(space, 1).unwrap().status == Status::Done, merged);
    }
}

#[test]
fn changed_scope_links_revision_settings_and_revocation_leave_no_effect() {
    for mutation in 0..6 {
        let fake = Fake::default();
        fake.states.lock().unwrap().insert(12, GithubState::Merged);
        let mut task = list("s").task("s", 1).unwrap().clone();
        let mut scope = request(&format!("race-{mutation}")).scope;
        let mut rights = (1, true);
        let mut calls = 0;
        let result: Result<(), String> = checked(
            (),
            |gate, _| {
                calls += 1;
                if calls == 2 {
                    match mutation {
                        0 => scope.activation += 1,
                        1 => task.links.clear(),
                        2 => task.revision += 1,
                        3 => rights.1 = false,
                        4 => scope.root.push_str("-other"),
                        _ => return Err("permission_denied".into()),
                    }
                }
                gate.require(scope.clone(), &task, rights)?;
                panic!("stale write")
            },
            |r| read(&fake, r, None),
            |_| Ok(()),
            |_| panic!("stale observation"),
        );
        assert!(matches!(
            result.err().as_deref(),
            Some("stale_context" | "permission_denied")
        ));
        assert_eq!(calls, 2);
    }
}

#[test]
fn a_manual_close_is_preserved_and_new_links_must_be_attached_before_done() {
    let meta = meta();
    let space = &meta.id;
    let mut lists = list(space);
    let team = Team::default();
    let at = At {
        workspace: Path::new("test"),
        meta: &meta,
        team: &team,
    };
    let args = json!({"task":1,"revision":1,"status":"done","links":["#14"]});
    let result = checked(
        (),
        |gate, _| at.update(gate, &mut lists, &args),
        |_| panic!("no read"),
        |_| panic!("no recheck"),
        |_| panic!(),
    );
    assert!(result.unwrap_err().starts_with("task_held:"));
    lists
        .edit(space, |l| task_list::person_update(l, 1, 1, done(), 2))
        .unwrap();
    assert!(lists.task(space, 1).unwrap().closed_by_person());
}

#[test]
fn timer_can_read_before_board_load_and_never_resurrects_a_removed_task() {
    let root = tempfile::tempdir().unwrap();
    let mut scope = request("startup").scope;
    scope.workspace = root.path().join("workspace.json");
    let path = task_list::tasklist_path(&scope.workspace, &scope.space, &scope.root).unwrap();
    let mut list = TaskList::new();
    task_list::create(&mut list, "Review", "", 1).unwrap();
    list.tasks[0].links.push("#12".into());
    let bytes = serde_json::to_vec(&list).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let host = Mutex::new(Workers::default());
    assert_eq!(
        Workers::pull_task(&host, &scope, 1).unwrap(),
        (1, vec!["#12".to_owned()])
    );
    host.lock()
        .unwrap()
        .ensure_tasklist(&scope.space, path.clone());
    host.lock()
        .unwrap()
        .tasklists
        .edit(&scope.space, |list| list.tasks.clear());
    assert!(Workers::pull_task(&host, &scope, 1).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

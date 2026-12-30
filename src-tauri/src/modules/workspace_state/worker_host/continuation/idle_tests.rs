//! An idle worker outlives its task: only what has ended is released.
use super::super::super::coordinator_bot::SpaceKey;
use super::super::super::{task_list, worker_tabs};
use super::super::delegation::{free_worker, Board};
use super::super::tests::two_live_workers;
use super::*;

const ROOT: &str = "/root";
const YEAR: u64 = 365 * 24 * 60 * 60 * 1000;

#[test]
fn a_closed_task_leaves_its_idle_worker_for_the_next_assignment() {
    let dir = tempfile::tempdir().unwrap();
    let (mut workers, mut model, scope, [a, b]) = two_live_workers();
    let space = scope.space_id.clone();
    let key = SpaceKey {
        id: space.clone(),
        root: ROOT.into(),
    };
    let owner = Owner::Bot(key, 5);
    workers.live.remove(&b);
    let run = workers.live.get_mut(&a).unwrap();
    run.coordinator = Some(owner.clone());
    run.talk = Talk::new(ROOT, Ended::fake(true));
    run.talk.seen("s-0");
    run.set_report_state("done", None, Some("done"));
    let (tab, pane, pty) = (run.tab, run.pane, run.pty);
    let agent = (run.provider.clone(), run.model.clone());
    let mut bound = worker_tabs::again(&model, &space, tab, pane).unwrap();
    worker_tabs::bind(&mut bound, &space, pty).unwrap();
    model = bound.model;
    let tabs = |model: &Workspace| model.spaces()[0].tabs.len();
    let open = tabs(&model);

    let live = std::mem::take(&mut workers.live);
    workers.ensure_tasklist(&space, dir.path().join("tasks.json"));
    workers.live = live;
    let later = clock() + YEAR;
    let lists = &mut workers.tasklists;
    let task = lists
        .start_run(&space, None, &a, "Export", true, 1)
        .unwrap();
    // The Coordinator closes the verified task itself and offers a next step.
    let old = lists.task(&space, task).unwrap().clone();
    let mut change = task_list::Change {
        status: Some(task_list::Status::Done),
        note: Some("4 files".into()),
        ..Default::default()
    };
    let steps = serde_json::json!({"nextSteps":["Export CSV"],"why":"Asked before"});
    change.coordinator(&old, &steps).unwrap();
    let worker = lists.worker(&space, task, &workers.live);
    lists
        .agent_update_detail(&space, None, task, old.revision, change, worker, 2)
        .unwrap();
    let asked = lists.tasks(&space).iter().find(|t| t.pending()).unwrap();
    let asked = (asked.id, asked.revision);
    assert_eq!(workers.clean_up(&space, clock()), Ok(0));
    assert!(workers.live[&a].is_free(), "it waits for the picked step");
    // The person reopens it and closes it by hand.
    let lists = &mut workers.tasklists;
    let revision = lists.task(&space, task).unwrap().revision;
    let reopen = task_list::Change {
        status: Some(task_list::Status::Waiting),
        ..Default::default()
    };
    lists
        .update_person(&space, task, revision, reopen, 2)
        .unwrap();
    let revision = lists.task(&space, task).unwrap().revision;
    let done = task_list::Change {
        status: Some(task_list::Status::Done),
        ..Default::default()
    };
    lists
        .update_person(&space, task, revision, done, 2)
        .unwrap();
    workers.close_task_side_effects(&space, task, 3);
    // Nor does canceling it end the worker, even when asked to stop it.
    let view = HostView {
        scope: &scope,
        enabled: true,
        activation_epoch: 5,
        permissions: Permissions::none().allow(Permission::Assign),
        now_ms: 0,
    };
    for (status, stop) in [("planned", false), ("canceled", true)] {
        let revision = workers.tasklists.task(&space, task).unwrap().revision;
        let status = task_list::Status::parse(status).unwrap();
        workers
            .set_task_status(&view, task, revision, status, stop, 3, |_| {
                panic!("a free worker is not stopped")
            })
            .unwrap();
    }
    assert_eq!(workers.clean_up(&space, clock()), Ok(0));
    assert_eq!(
        workers.clean_up(&space, later),
        Ok(0),
        "its worker is there"
    );
    assert!(
        workers.tasks.sweep_ended(&model).is_empty(),
        "no tab closes"
    );

    // The owner picks that step, which the closed task does not hold back.
    let lists = &mut workers.tasklists;
    let (mut list, dirty) = lists.list_and_dirty(&space).unwrap();
    let picked = task_list::answer(&mut list, asked.0, asked.1, "Export CSV", false, 4).unwrap();
    lists.restore(&space, list, dirty);
    assert_eq!(picked.status, task_list::Status::InProgress);

    // The next assignment finds it, with its tab and its conversation.
    let board = Board::new(owner.clone(), 5);
    let free = |workers: &Workers| {
        let agent = (agent.0.as_str(), agent.1.as_deref());
        let (at, taken) = ((space.as_str(), 5, ROOT), Default::default());
        free_worker(&workers.live, &board, at, agent, None, &taken).map(|r| r.name.clone())
    };
    let name = free(&workers).unwrap();
    let next = [Member {
        provider: agent.0.clone(),
        tab_name: name,
        brief: "Next".into(),
        origin: Some(a.clone()),
        task: Some(asked.0),
        ..Default::default()
    }];
    let at = Place {
        model: &model,
        space: &space,
        root: ROOT,
        epoch: 5,
        coordinator: Some(owner.clone()),
    };
    assert_eq!(workers.resumes(&at, &next), [Some("s-0".into())]);
    let seat = workers.seats(&at, &next).remove(0).unwrap();
    let again = worker_tabs::again(&model, &space, seat.tab, seat.pane).unwrap();
    assert_eq!((seat.tab, tabs(&again.model)), (tab, open), "no new tab");

    // Once it has really ended, its old task may go.
    workers.retire(&a);
    assert_eq!(free(&workers), None);
    assert_eq!(workers.clean_up(&space, later), Ok(1));
}

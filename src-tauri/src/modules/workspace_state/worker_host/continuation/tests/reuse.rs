use super::super::super::super::coordinator_bot::SpaceKey;
use super::super::super::delegation::tests::role_less_team;
use super::super::super::delegation::Board;
use super::super::super::task_list::{Change, Status, WorkerEvent, ENDED};
use super::*;

struct Rig {
    workers: Workers,
    model: Workspace,
    space: String,
    own: String,
    other: String,
}

/// Two idle codex workers with open tabs; the first one did task 1.
fn rig() -> Rig {
    let (mut workers, model, scope, [own, other]) = open_rig();
    let space = scope.space_id;
    for id in [&own, &other] {
        let run = workers.live.get_mut(id).unwrap();
        run.set_report_state("done", None, Some("done"));
        (run.space, run.epoch) = (space.clone(), 5);
    }
    let lists = &mut workers.tasklists;
    lists
        .start_run(&space, None, &own, "Page", false, 1)
        .unwrap();
    let event = WorkerEvent::ReportedDone { run: own.clone() };
    assert!(lists.run_event(&space, &own, "Page", event, true, 2));
    Rig {
        workers,
        model,
        space,
        own,
        other,
    }
}

impl Rig {
    fn row(&self, note: &str) -> Value {
        self.row_at(&self.model, note)
    }
    fn row_at(&self, model: &Workspace, note: &str) -> Value {
        let mut response = json!({"tasks":[{"id":1,"note":note}]});
        self.workers
            .show_reuse(&place(model, &self.space), true, &mut response);
        response["tasks"][0].take()
    }
    fn offered(&self) -> Option<String> {
        self.row("")["reuse"]["runId"].as_str().map(str::to_owned)
    }
    fn change(&mut self, own: bool, change: impl Fn(&mut Live)) {
        let id = if own { &self.own } else { &self.other };
        change(self.workers.live.get_mut(id).unwrap());
    }
}

#[test]
fn a_task_goes_on_with_its_own_idle_worker_first() {
    let mut rig = rig();
    // The other one was used last; its own worker still comes first.
    rig.change(false, |r| r.updated_at = u64::MAX);
    let row = rig.row("");
    assert_eq!(row["reuse"]["runId"], rig.own.as_str());
    assert_eq!(row["reuse"]["name"], "alpha");
    assert_eq!(row["reuse"]["provider"], "codex");
    // The seat a review gives is that same worker's tab.
    let member = Member {
        task: Some(1),
        ..next(&rig.own)
    };
    let seats = rig.workers.seats(&place(&rig.model, &rig.space), &[member]);
    assert_eq!(seats[0].as_ref().unwrap().run, rig.own);
}

#[test]
fn another_idle_worker_comes_next_and_the_same_agent_before_others() {
    let mut rig = rig();
    rig.change(true, |r| r.hands.typed_at = r.hands.reported_at + 1);
    assert_eq!(rig.offered(), Some(rig.other.clone()), "same agent");
    rig.change(false, |r| r.provider = "claude".into());
    let row = rig.row("");
    assert_eq!(row["reuse"]["provider"], "claude", "any idle agent");
    // A codex worker that is free too wins, although it was used earlier.
    let mut third = live(&rig.space);
    let own = &rig.workers.live[&rig.own];
    (third.tab, third.pane, third.pty) = (own.tab, own.pane, own.pty);
    (third.epoch, third.provider, third.name) = (5, "codex".into(), "gamma".into());
    third.coordinator = Some(Owner::Terminal(2));
    third.talk = talk("s-3", false);
    third.set_report_state("done", None, Some("done"));
    third.updated_at = 1;
    rig.workers.live.insert("third".into(), third);
    assert_eq!(rig.offered().as_deref(), Some("third"));
}

#[test]
fn no_worker_is_offered_when_none_can_take_the_task() {
    type Case<'a> = (&'a str, &'a dyn Fn(&mut Live));
    let cases: [Case; 6] = [
        ("working", &|r| {
            r.report_state = None;
            r.complete = false;
        }),
        ("asking", &|r| r.report_state = Some("question".into())),
        ("failed", &|r| r.report_state = Some("failed".into())),
        ("taken over", &|r| r.taken_over = true),
        ("by hand", &|r| r.manual = true),
        ("of an earlier activation", &|r| r.epoch = 4),
    ];
    for (name, change) in cases {
        let mut rig = rig();
        rig.change(true, change);
        rig.change(false, change);
        let row = rig.row(ENDED);
        assert!(row.get("reuse").is_none(), "{name}");
        assert_eq!(row["note"], ENDED, "{name}");
    }
    let rig = rig();
    let closed = Workspace::new();
    assert!(rig.row_at(&closed, "").get("reuse").is_none(), "tab closed");
}

#[test]
fn a_waiting_next_task_or_a_closed_task_offers_nothing() {
    let mut first = rig();
    first.workers.live.remove(&first.other);
    let request = json!({"name":"alpha-next","requestId":"n","provider":"codex","brief":"more","origin":first.own,"task":1});
    let board = first.workers.coordinators.get_mut(&first.space).unwrap();
    board
        .propose(&request, &role_less_team(), &settings("--safe"))
        .unwrap();
    assert_eq!(first.offered(), None);

    let mut closed = rig();
    let task = closed.workers.tasklists.tasks(&closed.space)[0].clone();
    let done = Change {
        status: Some(Status::Done),
        ..Change::default()
    };
    closed
        .workers
        .tasklists
        .update_person(&closed.space, task.id, task.revision, done, 3)
        .unwrap();
    assert_eq!(closed.offered(), None);
}

#[test]
fn the_advice_to_start_a_new_worker_goes_when_one_can_be_reused() {
    let rig = rig();
    let old = "Check the worker terminal and task history before trying again.";
    for note in [old, ENDED] {
        assert_eq!(rig.row(note)["note"], "", "{note}");
    }
    assert_eq!(rig.row("Two files left")["note"], "Two files left");
}

#[test]
fn work_in_the_shared_folder_goes_on_there() {
    let mut rig = rig();
    let checkout = |task| placement::Summary {
        approved_automatically: false,
        root: ROOT.into(),
        path: ROOT.into(),
        task: Some(task),
        branch: None,
        base: None,
        integration_ref: None,
        low_disk: false,
        exited: false,
        history: Vec::new(),
        pin: None,
        dirty: false,
        state: "bound".into(),
    };
    rig.change(true, |r| r.talk.checkout = Some(checkout(1)));
    assert_eq!(rig.row("")["reuse"]["placement"], "shared");
    rig.change(true, |r| r.talk.checkout = Some(checkout(2)));
    assert!(rig.row("")["reuse"]["placement"].is_null());
}

#[test]
fn a_worker_of_the_coordinator_chat_is_offered_and_stays_with_the_chat() {
    let mut rig = rig();
    let key = SpaceKey {
        id: rig.space.clone(),
        root: ROOT.into(),
    };
    let owner = Owner::Bot(key, 5);
    rig.workers.coordinators.clear();
    rig.workers
        .bots
        .insert(rig.space.clone(), Board::new(owner.clone(), 5));
    rig.change(true, |r| r.coordinator = Some(owner.clone()));
    assert_eq!(rig.offered(), Some(rig.own.clone()));

    // A person's Start is reviewed under the owner that this offer assumed.
    let (space, own, other) = (rig.space.clone(), rig.own.clone(), rig.other.clone());
    let team = role_less_team();
    assert!(team.mcp);
    let mut ask = |members: &[Member], team: &Team| {
        rig.workers
            .review_owner(&space, ROOT, 5, "sess", members, "req", team, None, None)
            .unwrap()
    };
    assert_eq!(ask(&[next(&own)], &team), Some(owner));
    assert_eq!(
        ask(&[next(&other)], &team),
        None,
        "not a worker of the chat"
    );
    assert_eq!(ask(&[Member::default()], &team), None);
    let mut off = team;
    off.mcp = false;
    assert_eq!(ask(&[next(&own)], &off), None);
}

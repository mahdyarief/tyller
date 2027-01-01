use super::super::super::tests::{host_view, live};
use super::*;
use crate::modules::workspace_state::task_list::{Change, Status};

mod completion;
mod wake;

const SPACE: &str = "s";
const OWNER: Owner = Owner::Terminal(9);

/// A Space with a worker "lead" on task 1, and its Coordinator in a terminal.
fn host() -> Workers {
    let mut host = Workers::default();
    let mut coordinator = delegation::tests::coordinator(5, true, 2);
    coordinator.board.owner = OWNER;
    host.coordinators.insert(SPACE.into(), coordinator);
    let id = add(&mut host, "Export", None);
    run(&mut host, id, "lead");
    host
}

fn add(host: &mut Workers, title: &str, parent: Option<u32>) -> u32 {
    let id = host.tasklists.create(SPACE, title, "", 1).unwrap().id;
    if let Some(parent) = parent {
        host.tasklists.make_part(SPACE, id, parent).unwrap();
    }
    id
}

/// Starts the worker `name` on a task. Its run has the same name.
fn run(host: &mut Workers, task: u32, name: &str) {
    let lists = &mut host.tasklists;
    lists
        .start_run(SPACE, Some(task), name, name, false, 2)
        .unwrap();
    let mut run = live(SPACE);
    run.name = name.into();
    run.pty = 100 + host.live.len() as u32;
    run.coordinator = Some(OWNER);
    host.live.insert(name.into(), run);
}

fn team(levels: u32) -> Team {
    Team {
        mcp: true,
        approval: Some(Approval::Ask),
        sub_worker_levels: Some(levels),
        ..Default::default()
    }
}

fn hold(host: &mut Workers) -> Hold<'_> {
    Hold {
        live: &mut host.live,
        tasks: &mut host.tasks,
        tasklists: &mut host.tasklists,
        exited: &host.exited,
        auto_seq: &mut host.auto_seq,
    }
}

fn may(host: &mut Workers, levels: u32, run: &str) -> Result<u32, String> {
    let team = &team(levels);
    let who = Who {
        space: SPACE,
        team,
        run,
    };
    may_start(who, &hold(host))
}

fn request(host: &mut Workers, op: &str, args: Value) -> Result<Value, String> {
    let team = &team(3);
    let who = Who {
        space: SPACE,
        team,
        run: "lead",
    };
    own_request(who, &hold(host), &OWNER, 1, op, &args)
}

fn meta() -> SpaceMeta {
    let mut model = Workspace::new();
    let space = WorkspaceCommand::CreateSpace {
        name: "Shop".into(),
        root: Some("/work".into()),
        env: WorkspaceEnv::Local,
    };
    model.apply(space, 1.0).unwrap();
    SpaceMeta {
        id: SPACE.into(),
        ..model.spaces()[0].meta.clone()
    }
}

/// What a worker finds in its inbox.
fn inbox(host: &Workers, run: &str) -> Vec<String> {
    let found = host.live[run].inbox.list(run).unwrap_or_default();
    found.iter().map(|m| m.text.clone()).collect()
}

fn report(host: &mut Workers, id: &str, state: &str, text: &str) {
    let meta = &meta();
    let leader = leader(&host.live, host.tasklists.tasks(SPACE), id);
    let task = host.tasklists.run_task(SPACE, id);
    let previous = host.live[id].task_revision;
    worker_call(
        "task_report",
        &json!({"message":text,"state":state,"recipient":"coordinator"}),
        meta,
        (id.into(), host.live.get_mut(id).unwrap()),
        (&mut host.tasks, &mut host.tasklists),
        (&mut host.report_seq, None),
        (true, leader.is_some()),
    )
    .unwrap();
    if host.live[id].task_revision != previous {
        pass_on(&mut host.live, leader, id, task);
    }
}

fn code(result: Result<impl std::fmt::Debug, String>) -> String {
    let error = result.unwrap_err();
    error.split(':').next().unwrap().to_owned()
}

#[test]
fn a_worker_may_split_only_above_the_last_level() {
    let mut host = host();
    let rows = add(&mut host, "Rows", Some(1));
    run(&mut host, rows, "rows");
    let header = add(&mut host, "Header", Some(rows));
    run(&mut host, header, "header");
    for (levels, allowed) in [
        (0, [false; 3]),
        (1, [true, false, false]),
        (2, [true, true, false]),
    ] {
        for (run, allowed) in ["lead", "rows", "header"].into_iter().zip(allowed) {
            let result = may(&mut host, levels, run);
            assert_eq!(result.is_ok(), allowed, "{levels} {run}: {result:?}");
        }
    }
    let off = may(&mut host, 0, "lead").unwrap_err();
    assert!(off.starts_with("worker_only:") && off.contains("Ask the Coordinator"));
    let deep = may(&mut host, 1, "rows").unwrap_err();
    assert!(deep.starts_with("level_limit:") && deep.contains("Do this part yourself"));
    assert!(
        deep.contains("2 levels deep") && deep.contains("level 2,"),
        "{deep}"
    );
    // A step that the Coordinator made below a task is on the first level.
    let step = host.tasklists.create(SPACE, "Step", "", 1).unwrap().id;
    host.tasklists.set_parent(SPACE, step, 1).unwrap();
    run(&mut host, step, "step");
    assert!(may(&mut host, 1, "step").is_ok());
    // Nobody reads what a part finds after the result.
    report(&mut host, "lead", "failed", "No access");
    assert_eq!(code(may(&mut host, 3, "lead")), "already_reported");
}

#[test]
fn a_start_belongs_to_the_task_of_the_caller_whatever_it_says() {
    let mut host = host();
    let part = add(&mut host, "Rows", Some(1));
    let other = add(&mut host, "Other", None);
    let spawn = |task: Option<u32>| {
        let mut args = json!({"name":"w","brief":"b","requestId":"1"});
        if let Some(task) = task {
            args["task"] = json!(task);
        }
        args
    };
    let mine = request(&mut host, "agent_spawn", spawn(Some(part))).unwrap();
    assert_eq!(mine["task"], part);
    assert_ne!(mine["requestId"], "1", "another worker may use the same id");
    for foreign in [1, other, 99] {
        let refused = request(&mut host, "agent_spawn", spawn(Some(foreign)));
        assert_eq!(code(refused), "not_your_part", "{foreign}");
    }
    assert!(request(&mut host, "agent_spawn", spawn(None)).is_ok());
}

#[test]
fn an_idle_worker_is_reused_for_a_part_unless_somebody_leads_it() {
    let mut host = host();
    let assign = |name: &str| json!({"name":name,"brief":"b","requestId":"1"});
    let old = add(&mut host, "Old", None);
    run(&mut host, old, "idle");
    assert_eq!(
        code(request(&mut host, "agent_assign", assign("idle"))),
        "not_your_part"
    );
    report(&mut host, "idle", "done", "Ready");
    let taken_by = |host: &Workers, by| taken(&host.live, host.tasklists.tasks(SPACE), by).len();
    assert_eq!(taken_by(&host, None), 0);
    let request_it = request(&mut host, "agent_assign", assign("idle")).unwrap();
    assert_eq!(request_it["newTask"], true, "its old task stays as it is");

    // The part of another worker is not free before that one settled it.
    let part = add(&mut host, "Part", Some(old));
    run(&mut host, old, "second");
    run(&mut host, part, "theirs");
    report(&mut host, "theirs", "done", "Ready");
    assert_eq!(
        code(request(&mut host, "agent_assign", assign("theirs"))),
        "not_your_part"
    );
    assert_eq!(
        (taken_by(&host, None), taken_by(&host, Some("second"))),
        (1, 0)
    );
    let closed = change(Status::Done);
    let live = &host.live;
    host.tasklists
        .update_person(SPACE, part, revision(&host.tasklists, part), closed, 9)
        .unwrap();
    assert_eq!(taken(live, host.tasklists.tasks(SPACE), None).len(), 0);
}

fn change(status: Status) -> Change {
    Change {
        status: Some(status),
        ..Default::default()
    }
}

fn revision(lists: &tasks::TaskLists, task: u32) -> u64 {
    lists.task(SPACE, task).unwrap().revision
}

#[test]
fn reports_and_questions_of_a_part_reach_its_leader_and_stay_visible() {
    let mut host = host();
    let part = add(&mut host, "Rows", Some(1));
    run(&mut host, part, "rows");
    report(&mut host, "rows", "question", "Which\nrows?");
    report_answer(&mut host);
    report(&mut host, "rows", "done", "Twelve rows");
    let mail = inbox(&host, "lead");
    assert_eq!(mail.len(), 2, "{mail:?}");
    assert!(
        mail[0].contains("Part #2 by worker rows · question: Which rows?"),
        "{}",
        mail[0]
    );
    assert!(
        mail[0].contains("task_send, id rows, questionRevision 1"),
        "{}",
        mail[0]
    );
    assert!(mail[1].contains("done: Twelve rows"), "{}", mail[1]);
    assert_eq!(
        host.tasklists.task(SPACE, part).unwrap().last_report(),
        Some("Twelve rows")
    );
}

fn report_answer(host: &mut Workers) {
    let run = host.live.get_mut("rows").unwrap();
    let revision = Some(run.task_revision);
    run.deliver_message("coordinator", "rows", "a", "All", (None, None), revision)
        .unwrap();
}

#[test]
fn done_is_refused_while_a_part_is_open_and_names_it() {
    let mut host = host();
    let first = add(&mut host, "Rows", Some(1));
    add(&mut host, "Header", Some(1));
    let check = |host: &Workers| check_done(host.tasklists.tasks(SPACE), Some(1));
    let refused = check(&host).unwrap_err();
    assert!(refused.starts_with("parts_open:"));
    assert!(refused.contains("#2 Rows; #3 Header"), "{refused}");
    assert!(host.tasklists.drop_part(SPACE, first, "Not needed", 5));
    assert!(!check(&host).unwrap_err().contains("Rows"));
    // The owner declined the other one, so it holds nobody up.
    host.tasklists.mark_declined(SPACE, &[3], 6);
    assert_eq!(check(&host), Ok(()));
    host.tell_declined(SPACE, &[3]);
    assert!(inbox(&host, "lead")[0].contains("The owner declined to start a worker for part #3"));
}

#[test]
fn a_part_whose_leader_is_gone_reports_to_the_coordinator_until_the_task_has_a_new_worker() {
    let leads = |host: &Workers| leader(&host.live, host.tasklists.tasks(SPACE), "rows");
    let start = || {
        let mut host = host();
        let part = add(&mut host, "Rows", Some(1));
        run(&mut host, part, "rows");
        assert_eq!(leads(&host).as_deref(), Some("lead"));
        host
    };
    // Finished with a failure, taken over by the owner, or gone.
    let mut host = start();
    report(&mut host, "lead", "failed", "No access");
    assert_eq!(leads(&host), None);
    let mut host = start();
    host.live.get_mut("lead").unwrap().manual = true;
    assert_eq!(leads(&host), None);
    for state in [None, Some("stopped")] {
        let mut host = start();
        host.leave("lead", state);
        assert_eq!(leads(&host), None);
        assert!(host.live.contains_key("rows"), "the part goes on");
        // Whoever goes on with the task leads its parts again.
        run(&mut host, 1, "again");
        assert_eq!(leads(&host).as_deref(), Some("again"));
    }
    // The same worker on another task does not lead the old parts.
    let mut host = start();
    let other = add(&mut host, "Other", None);
    let lead = host.live.remove("lead").unwrap();
    host.live.insert("next".into(), lead);
    let lists = &mut host.tasklists;
    lists
        .start_run(SPACE, Some(other), "next", "lead", false, 3)
        .unwrap();
    assert_eq!(leads(&host), None);
}

#[test]
fn a_part_that_ends_without_a_result_is_told_to_its_leader() {
    for (state, how) in [
        (None, "ended"),
        (Some("stopped"), "was stopped"),
        (Some(tasks::STOPPED_BY_PERSON), "was stopped by the owner"),
    ] {
        let mut host = host();
        let part = add(&mut host, "Rows", Some(1));
        run(&mut host, part, "rows");
        host.leave("rows", state);
        let mail = inbox(&host, "lead");
        assert!(
            mail[0].contains(&format!("of part #2 {how} without a result")),
            "{mail:?}"
        );
        let parts = rows(&host.live, host.tasklists.tasks(SPACE), Some(1));
        assert_eq!(parts[0]["part"], true);
        assert!(check_done(host.tasklists.tasks(SPACE), Some(1)).is_err());
    }
    // One that had reported is known already.
    let mut host = host();
    let part = add(&mut host, "Rows", Some(1));
    run(&mut host, part, "rows");
    report(&mut host, "rows", "done", "Ready");
    host.leave("rows", None);
    assert_eq!(inbox(&host, "lead").len(), 1);
}

#[test]
fn stopping_a_worker_stops_all_levels_and_keeps_what_was_reported() {
    let mut host = host();
    let rows = add(&mut host, "Rows", Some(1));
    run(&mut host, rows, "rows");
    let deep = add(&mut host, "Deep", Some(rows));
    run(&mut host, deep, "deep");
    let ready = add(&mut host, "Ready", Some(1));
    run(&mut host, ready, "ready");
    report(&mut host, "ready", "done", "Twelve");
    let waits = add(&mut host, "Not started", Some(1));
    let mine = add(&mut host, "Mine", Some(1));
    run(&mut host, mine, "mine");
    host.live.get_mut("mine").unwrap().taken_over = true;

    host.leave("lead", Some(tasks::STOPPED_BY_PERSON));
    let scope = SpaceScope::new("boot", SPACE, "sess").unwrap();
    let mut ended = Vec::new();
    host.stop_parts(&host_view(&scope), 1, tasks::STOPPED_BY_PERSON, |run| {
        ended.push(run.name.clone());
        Ok(())
    });
    assert_eq!(ended, ["deep", "rows"], "the deepest first");
    let status = |id| host.tasklists.task(SPACE, id).unwrap().status;
    for id in [rows, deep, waits] {
        assert_eq!(status(id), Status::Canceled, "{id}");
    }
    assert!(!status(ready).is_closed(), "its result waits for a check");
    assert!(!status(mine).is_closed() && host.live.contains_key("mine"));
    // The owner has the one question about the task itself.
    let asks = host.tasklists.tasks(SPACE).iter().filter(|t| t.pending());
    assert!(asks.count() <= 1);
}

#[test]
fn a_start_is_checked_again_when_it_begins() {
    let mut host = host();
    let start = |owner: Owner| PendingStart {
        permit: None,
        space_id: SPACE.into(),
        boot_id: "boot".into(),
        activation_epoch: 5,
        request_id: "r".into(),
        proposal_id: "p".into(),
        digest: String::new(),
        member: Member::default(),
        owner_key: String::new(),
        caller: Caller::host(&meta()),
        clean_only: false,
        allow_id: None,
        owner,
        team_revision: 1,
        by: Some("lead".into()),
        waited: false,
        switch: None,
    };
    let always = Team {
        approval: Some(Approval::Always),
        ..team(3)
    };
    assert!(host.may_begin(&start(OWNER), "lead", &always).is_ok());
    // Now the owner is asked first, or it works for somebody else.
    assert!(host.may_begin(&start(OWNER), "lead", &team(3)).is_err());
    let other = start(Owner::Terminal(8));
    assert!(host.may_begin(&other, "lead", &always).is_err());
    report(&mut host, "lead", "done", "Ready");
    assert!(host.may_begin(&start(OWNER), "lead", &always).is_err());
}

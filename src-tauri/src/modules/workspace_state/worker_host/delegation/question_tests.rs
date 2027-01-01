use super::super::super::task_list;
use super::super::tests::{host_view, live};
use super::*;

#[test]
fn routed_questions_are_pending_until_the_right_inbox_receives_one_answer() {
    let mut model = Workspace::new();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "A".into(),
                root: Some("/work".into()),
                env: WorkspaceEnv::Local,
            },
            1.0,
        )
        .unwrap();
    let meta = &model.spaces()[0].meta;
    let mut host = Workers::default();
    let space = &meta.id;
    let mut run = live(space);
    run.coordinator = Some(Owner::Terminal(2));
    host.live.insert("r".into(), run);
    host.coordinators
        .insert(space.clone(), tests::coordinator(5, true, 2));
    let task = host.tasklists.create(space, "test", "", 1).unwrap();
    host.tasklists
        .start_run(space, Some(task.id), "r", "test", false, 2)
        .unwrap();
    let scope = SpaceScope::new("boot", space, "s").unwrap();
    let view = host_view(&scope);
    let row = |h: &Workers| h.snapshot(&view)["runs"][0].clone();
    let call = |h: &mut Workers, op: &str, args: Value| {
        worker_call(
            op,
            &args,
            meta,
            ("r".into(), h.live.get_mut("r").unwrap()),
            (&mut h.tasks, &mut h.tasklists),
            (&mut h.report_seq, h.bots.get_mut(space)),
            (true, false),
        )
    };
    let ask = json!({"message":"Which?","state":"question","recipient":"coordinator","choices":["CSV","JSON"],"suggestedIndex":1});
    let reply = |h: &mut Workers, sender: &str, id: &str, revision| {
        h.live
            .get_mut("r")
            .unwrap()
            .deliver_message(sender, "r", id, "CSV", (None, None), revision)
    };
    let first = call(&mut host, "task_report", ask.clone()).unwrap();
    assert_eq!(first["questionRevision"], 1);
    assert_eq!(row(&host)["recipient"], "coordinator");
    assert_eq!(row(&host)["canSend"], false);
    assert_eq!(host.waiting(space, None), 0);
    host.coordinators.get_mut(space).unwrap().live = false;
    assert_eq!(row(&host)["recipient"], "person");
    assert_eq!(host.waiting(space, None), 1);
    host.coordinators.get_mut(space).unwrap().live = true;
    assert!(call(&mut host, "task_report", json!({"message":"progress"})).is_err());
    assert!(reply(&mut host, "coordinator", "a", None).is_err());
    assert!(reply(&mut host, "coordinator", "a", Some(1)).unwrap());
    assert!(reply(&mut host, "coordinator", "b", Some(1)).is_err());
    let inbox = call(&mut host, "task_inbox", json!({})).unwrap();
    assert_eq!(
        inbox,
        json!([{"message":"CSV","questionRevision":1,"requestId":"a","artifact":null}])
    );
    call(&mut host, "task_report", ask).unwrap();
    assert!(reply(&mut host, "coordinator", "a", Some(1)).is_err());
    let revision = host.tasklists.task(space, task.id).unwrap().revision;
    let worker = host.tasklists.worker(space, task.id, &host.live);
    let update = host
        .tasklists
        .agent_update_detail(
            space,
            2,
            task.id,
            revision,
            task_list::Change {
                status: Some(task_list::Status::NeedsYou),
                note: Some("Choose format".into()),
                ..Default::default()
            },
            worker,
            clock(),
        )
        .unwrap();
    assert_eq!(update.status, task_list::Status::NeedsYou);
    host.live.get_mut("r").unwrap().escalate_question();
    assert_eq!(row(&host)["recipient"], "person");
    assert_eq!(host.waiting(space, None), 1);
    assert_eq!(host.waiting(space, Some(("s", Permissions::none()))), 0);
    assert!(reply(&mut host, "coordinator", "b", Some(2)).is_err());
    assert!(reply(&mut host, "user", "c", Some(1)).is_err());
    assert!(reply(&mut host, "user", "c", Some(2)).unwrap());
    host.tasklists.run_event(
        space,
        "r",
        "test",
        task_list::WorkerEvent::Progress { run: "r".into() },
        false,
        clock(),
    );
    assert_eq!(host.waiting(space, None), 0);
    let mail = call(&mut host, "task_inbox", json!({})).unwrap();
    assert_eq!(mail[1]["questionRevision"], 2);
    assert_eq!(mail[1]["message"], "CSV");
}

#[test]
fn only_a_bound_coordinator_gets_directed_questions() {
    for (recipient, bound) in [("person", true), ("coordinator", false)] {
        let mut run = live("a");
        run.ask(&json!({"recipient":recipient}), bound);
        assert!(!run.to_coordinator(true));
        assert!(run
            .deliver_message("coordinator", "r", "one", "yes", (None, None), Some(0))
            .is_err());
    }
}

#[test]
fn takeover_invalidates_the_outstanding_question() {
    let (mut workers, _, scope, [id, _]) = super::super::tests::two_live_workers();
    let view = HostView {
        permissions: Permissions::none().allow(Permission::Takeover),
        ..host_view(&scope)
    };
    let run = workers.live.get_mut(&id).unwrap();
    run.set_report_state("Which?", None, Some("question"));
    run.revision = 1;
    run.task_revision = 7;
    run.ask(&json!({"recipient":"person"}), true);
    workers.take_over(&view, &id, 1).unwrap();
    let run = workers.live.get_mut(&id).unwrap();
    assert!(run.inbox.pending.is_none());
    assert!(run
        .deliver_message("user", &id, "late", "A", (None, None), Some(7))
        .is_err());
}

#[test]
#[cfg(target_os = "linux")]
fn terminal_and_bot_worker_reports_stay_with_their_owner_once() {
    use crate::modules::workspace_state::coordinator_bot::SpaceKey;
    let mut model = Workspace::new();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "A".into(),
                root: Some("/work".into()),
                env: WorkspaceEnv::Local,
            },
            1.0,
        )
        .unwrap();
    let meta = &model.spaces()[0].meta;
    let space = &meta.id;
    let mut host = Workers::default();
    let terminal = tests::coordinator(5, true, 2);
    host.coordinators.insert(space.clone(), terminal);
    let bot = Owner::Bot(
        SpaceKey {
            id: space.clone(),
            root: "/work".into(),
        },
        5,
    );
    host.bots.insert(space.clone(), Board::new(bot.clone(), 5));
    for (id, owner) in [("terminal", Owner::Terminal(2)), ("chat", bot.clone())] {
        let mut run = live(space);
        run.coordinator = Some(owner);
        worker_call(
            "task_report",
            &json!({"state":"done","message":id}),
            meta,
            (id.into(), &mut run),
            (&mut host.tasks, &mut host.tasklists),
            (&mut host.report_seq, host.bots.get_mut(space)),
            (true, false),
        )
        .unwrap();
        host.live.insert(id.into(), run);
        let events = &mut host.bots.get_mut(space).unwrap().events;
        let batch = events.take(Path::new("/work"), &bot);
        assert_eq!(batch.is_some(), id == "chat");
        if let Some(batch) = batch {
            use crate::modules::workspace_state::coordinator_bot::ChatItem;
            assert!(
                matches!(batch.test_items(), [ChatItem::Worker{run,summary,..}] if run=="chat" && summary=="tab · done · chat")
            );
        }
        assert!(events.take(Path::new("/work"), &bot).is_none());
    }
    let agents = host.test_agents(&bot);
    assert_eq!(agents.as_array().unwrap().len(), 1);
    assert_eq!(agents[0]["report"], "chat");
    let owned: Vec<_> = host
        .live
        .values()
        .filter(|r| r.coordinator.as_ref() == Some(&host.coordinators[space].owner))
        .collect();
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0].report.as_deref(), Some("terminal"));
}

#[test]
fn a_worker_reads_its_own_task_again_and_learns_that_it_may_stop() {
    let mut model = Workspace::new();
    let create = WorkspaceCommand::CreateSpace {
        name: "A".into(),
        root: Some("/work".into()),
        env: WorkspaceEnv::Local,
    };
    model.apply(create, 1.0).unwrap();
    let meta = &model.spaces()[0].meta;
    let mut host = Workers::default();
    let task = host
        .tasklists
        .create_with_criteria(&meta.id, "Fix", "", "Tests pass", 1)
        .unwrap();
    host.tasklists
        .start_run(&meta.id, Some(task.id), "r", "Fix", false, 2)
        .unwrap();
    host.tasklists.create(&meta.id, "Private", "", 1).unwrap();
    let mut run = live(&meta.id);
    run.brief = "The whole brief".into();
    let mut call = |op: &str, args: Value| {
        worker_call(
            op,
            &args,
            meta,
            ("r".into(), &mut run),
            (&mut host.tasks, &mut host.tasklists),
            (&mut host.report_seq, None),
            (true, false),
        )
        .unwrap()
    };
    let own = call("task_list", json!({}));
    assert_eq!(own["task"], task.id);
    assert_eq!(own["brief"], "The whole brief");
    assert_eq!(own["doneMeans"], "Tests pass");
    assert!(!own.to_string().contains("Private"));
    for (state, last) in [("progress", false), ("failed", true), ("done", true)] {
        let reply = call("task_report", json!({"message":"m","state":state}));
        assert_eq!(reply["final"] == true, last, "{state}");
    }
}

#[test]
fn new_work_always_gets_something_to_check() {
    let mut lists = tasks::TaskLists::default();
    let board = Board::terminal(1, 1);
    let brief = "Fix the parser\nand run\u{202e} its tests";
    let mut create = |id: &str, extra: Value| {
        let mut args = json!({"requestId":id,"provider":"claude","name":id,"brief":brief});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (task, new) =
            resolve_proposal_task(&mut lists, &board, "s", "agent_spawn", &args, None, 1)
                .unwrap()
                .unwrap();
        (
            new,
            lists.task("s", task).unwrap().done_means.clone().unwrap(),
        )
    };
    let derived = "Delivered and checked: Fix the parser and run its tests";
    assert_eq!(create("a", json!({})), (true, derived.into()));
    assert_eq!(create("a", json!({})), (false, derived.into()));
    assert_eq!(
        create("b", json!({"doneMeans":" "})),
        (true, derived.into())
    );
    assert_eq!(
        create("c", json!({"doneMeans":"cargo test passes"})),
        (true, "cargo test passes".into())
    );
    assert_eq!(
        done_means(&json!({}), &"界".repeat(900)).chars().count(),
        240
    );
}

#[test]
fn an_owner_message_reaches_the_chat_coordinator_until_the_worker_reports() {
    use super::super::super::coordinator_bot::{ChatItem, SpaceKey, OWNER};
    let owner = Owner::Bot(
        SpaceKey {
            id: "s".into(),
            root: "/work".into(),
        },
        1,
    );
    let mut host = Workers::default();
    let mut run = live("s");
    run.coordinator = Some(owner.clone());
    host.live.insert("r".into(), run);
    host.live.insert("own".into(), live("s"));
    host.bots.insert("s".into(), Board::new(owner.clone(), 1));
    let events = |host: &mut Workers| {
        let board = host.bots.get_mut("s").unwrap();
        let batch = board.events.take(std::path::Path::new("/w.json"), &owner);
        batch.map_or(vec![], |b| b.test_items().to_vec())
    };
    let tell = |host: &mut Workers, run: &str, id: &str| {
        host.tell(run, id, "commit and push", (None, None), None)
    };
    tell(&mut host, "r", "one").unwrap();
    tell(&mut host, "r", "one").unwrap();
    // A worker of the person has no Coordinator that reviews it.
    tell(&mut host, "own", "one").unwrap();
    let sent = events(&mut host);
    assert!(matches!(&sent[..], [ChatItem::Worker { run, summary, .. }]
        if run == "r" && *summary == format!("{OWNER}commit and push")));

    for (state, heard) in [("question", true), ("done", false), ("failed", false)] {
        let run = host.live.get_mut("r").unwrap();
        run.set_report_state("report", None, Some(state));
        let sent = tell(&mut host, "r", state);
        assert_eq!(sent.is_ok(), heard, "{state}");
        assert_eq!(events(&mut host).len(), usize::from(heard));
        let row = host_view_row(&host, "r");
        assert_eq!(
            row["settled"],
            if heard { Value::Null } else { json!(true) }
        );
    }
}

fn host_view_row(host: &Workers, id: &str) -> Value {
    let scope = SpaceScope::new("boot", "s", "host").unwrap();
    let reply = host.snapshot(&host_view(&scope));
    let runs = reply["runs"].as_array().unwrap();
    runs.iter().find(|r| r["runId"] == id).unwrap().clone()
}

/// The review saw a worker start before its new criteria were on the task.
#[test]
fn changed_criteria_are_saved_before_the_same_worker_goes_on() {
    use task_list::{Change, WorkerEvent};
    let mut lists = tasks::TaskLists::default();
    let key = crate::modules::workspace_state::coordinator_bot::SpaceKey {
        id: "s".into(),
        root: "/root".into(),
    };
    let board = Board::new(Owner::Bot(key, 5), 5);
    let id = lists
        .create_with_criteria("s", "Filter fix", "", "Desktop checked", 1)
        .unwrap()
        .id;
    lists
        .start_run("s", Some(id), "r1", "Filter fix", false, 2)
        .unwrap();
    let done = WorkerEvent::ReportedDone { run: "r1".into() };
    lists.run_event("s", "r1", "Filter fix", done, true, 3);
    let read = lists.task("s", id).unwrap().revision;
    // Meanwhile the owner changes the same criteria.
    let means = |text: &str| Change {
        done_means: Some(text.into()),
        ..Default::default()
    };
    let edit = means("Desktop checked at 1280 px");
    lists.update_person("s", id, read, edit, 4).unwrap();

    let mut args = json!({"requestId":"p","name":"ivy","task":id,"brief":"Verify the phone",
        "doneMeans":"Desktop and phone checked"});
    let refused = by_hand::criteria_saved(&board, &args, lists.task("s", id)).unwrap_err();
    assert!(refused.starts_with("criteria_not_saved:") && refused.contains("1280 px"));
    assert_eq!(lists.task("s", id).unwrap().runs, ["r1"], "nothing started");
    let save = |lists: &mut tasks::TaskLists, revision, text: &str| {
        let worker = Default::default();
        lists
            .agent_update_detail("s", None, id, revision, means(text), worker, 5)
            .map_err(task_update_error)
    };
    let stale = save(&mut lists, read, "Desktop and phone checked").unwrap_err();
    assert!(stale.starts_with("stale_context:") && stale.contains("1280 px"));
    let both = "Desktop checked at 1280 px, phone checked";
    save(&mut lists, read + 1, both).unwrap();
    args.as_object_mut().unwrap().remove("doneMeans");
    by_hand::criteria_saved(&board, &args, lists.task("s", id)).unwrap();
    let (same, new) = resolve_proposal_task(
        &mut lists,
        &board,
        "s",
        "agent_assign",
        &args,
        Some("r1"),
        6,
    )
    .unwrap()
    .unwrap();
    assert_eq!((same, new), (id, false));
    lists
        .start_run("s", Some(id), "r2", "Filter fix", false, 7)
        .unwrap();
    let task = lists.task("s", id).unwrap();
    assert_eq!(task.done_means.as_deref(), Some(both));
    assert_eq!((task.runs.len(), lists.tasks("s").len()), (2, 1));
    // A coordinator in a terminal keeps its own rules.
    args["doneMeans"] = json!("Other");
    by_hand::criteria_saved(&Board::terminal(1, 1), &args, Some(task)).unwrap();
}

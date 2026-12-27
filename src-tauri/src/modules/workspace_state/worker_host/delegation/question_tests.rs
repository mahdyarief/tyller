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
            &mut h.report_seq,
            true,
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

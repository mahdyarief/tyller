//! What makes the board a live view: why, who, how far, and how fresh.
use super::*;
use coordinator_bot::delegation::{show_chat_state, ChatState};
use tyller_state::settings::Settings;

fn started() -> (Workers, tempfile::TempDir) {
    let (mut host, dir) = two_spaces();
    host.tasklists.create("a", "Task", "", 1).unwrap();
    host.tasklists
        .start_run("a", Some(1), "run", "Task", true, 2)
        .unwrap();
    host.live.insert("run".into(), live("a"));
    (host, dir)
}

fn board(host: &Workers) -> Value {
    host.board(&host_view(&scope("a")), true).unwrap()
}

fn attention(host: &Workers) -> Option<String> {
    row(&board(host), 1)["attention"]
        .as_str()
        .map(str::to_owned)
}

fn propose(board: &mut delegation::Board) {
    let request =
        json!({"requestId":"r","provider":"claude","name":"oak","brief":"Do it","task":1});
    let team = Team {
        mcp: true,
        ..Default::default()
    };
    board
        .propose(&request, &team, &Settings::default())
        .unwrap();
}

#[test]
fn a_chat_proposal_asks_for_approval_like_one_of_a_terminal() {
    let viewer_scope = scope("a");
    let viewer = HostView {
        permissions: Permissions::none(),
        ..host_view(&viewer_scope)
    };
    let (mut host, _dir) = two_spaces();
    host.tasklists.create("a", "Task", "", 1).unwrap();
    assert_eq!(attention(&host), None);

    let mut chat = delegation::Board::new(bot("a", 5), 5);
    propose(&mut chat);
    host.bots.insert("a".into(), chat);
    assert_eq!(attention(&host).as_deref(), Some("approval"));
    assert_eq!(row(&board(&host), 1)["status"], "needs_you");
    assert_eq!(board(&host)["coordinator"]["state"], "waiting");
    let seen = host.board(&viewer, true).unwrap();
    assert_eq!(row(&seen, 1)["attention"], "approval", "View is enough");

    // Neither an earlier activation nor an expired or answered one asks.
    let later = HostView {
        activation_epoch: 6,
        ..host_view(&viewer_scope)
    };
    assert!(row(&host.board(&later, true).unwrap(), 1)["attention"].is_null());
    for proposal in host.bots.get_mut("a").unwrap().proposals.values_mut() {
        proposal.until = 1;
    }
    assert_eq!(attention(&host), None);
    assert_eq!(board(&host)["coordinator"]["state"], "idle");
    host.bots.clear();

    let mut terminal = delegation::tests::coordinator(5, true, 9);
    propose(&mut terminal.board);
    host.coordinators.insert("a".into(), terminal);
    assert_eq!(attention(&host).as_deref(), Some("approval"));
}

#[test]
fn a_worker_that_never_prints_turns_quiet_after_its_start() {
    let (mut host, _dir) = started();
    let mut at = |last, now| {
        let run = host.live.get_mut("run").unwrap();
        run.started_at = 1_000;
        run.observe_output(last, now);
        attention(&host)
    };
    assert_eq!(at(None, 120_999), None);
    assert_eq!(at(None, 121_000).as_deref(), Some("quiet"));
    // What the terminal printed for the task before does not count.
    assert_eq!(at(Some(900), 120_999), None);
    assert_eq!(at(Some(900), 121_000).as_deref(), Some("quiet"));
    assert_eq!(at(Some(120_000), 239_999), None);
    assert_eq!(at(Some(120_000), 240_000).as_deref(), Some("quiet"));

    let run = host.live.get_mut("run").unwrap();
    run.observe_output(None, 500_000);
    run.paste = Some("brief".into());
    assert!(!run.observe_output(None, 500_000), "it has no task yet");
    run.hand_over();
    let handed = run.updated_at;
    run.observe_output(None, handed + 119_999);
    assert_eq!(attention(&host), None, "counted from the hand-over");
}

#[test]
fn failed_stopped_exited_and_review_are_told_apart() {
    use super::super::super::super::task_list::WorkerEvent;
    let reported = || WorkerEvent::ReportedDone { run: "run".into() };
    // (coordinator live, report state, asked to leave with, what it says)
    for (live_coordinator, report, leave, says) in [
        (false, Some("failed"), None, "asked"),
        (true, Some("failed"), None, "failed"),
        (false, None, None, "asked"),
        (true, None, None, "exited"),
        (true, None, Some("stopped"), "stopped"),
        (false, None, Some(tasks::STOPPED_BY_PERSON), "stopped"),
        (true, Some("done"), None, "review"),
    ] {
        let (mut host, _dir) = started();
        let run = host.live.get_mut("run").unwrap();
        run.report_state = report.map(str::to_owned);
        run.report = report.map(|_| "text".to_owned());
        let event = match report {
            Some("failed") => Some(WorkerEvent::Failed {
                run: "run".into(),
                reason: None,
            }),
            Some(_) => Some(reported()),
            None => None,
        };
        if let Some(event) = event {
            host.tasklists
                .run_event("a", "run", "Task", event, live_coordinator, 3);
            assert_eq!(attention(&host).as_deref(), Some(says), "while it runs");
        }
        let Workers {
            live,
            tasks,
            exited,
            tasklists,
            ..
        } = &mut host;
        let exit = (live, tasks, exited, tasklists);
        continuation::leave_run_bare(
            exit.0,
            exit.1,
            exit.2,
            exit.3,
            "run",
            leave,
            live_coordinator,
        );
        assert_eq!(
            attention(&host).as_deref(),
            Some(says),
            "{report:?} {leave:?}"
        );
    }

    // Progress alone is no result, and a question on purpose stays one.
    let (mut host, _dir) = started();
    let mut run = host.live.remove("run").unwrap();
    run.report = Some("half way".into());
    host.tasks
        .finish("a", tasks::Task::finished("run", &run, "done", 5));
    set(&mut host, 1, Status::Waiting, "Next step");
    assert_eq!(attention(&host).as_deref(), Some("exited"));
    set(&mut host, 1, Status::NeedsYou, "Which one?");
    assert_eq!(attention(&host).as_deref(), Some("asked"));
}

#[test]
fn a_row_tells_how_far_its_worker_is() {
    let (mut host, _dir) = started();
    let reply = board(&host);
    assert_eq!(
        row(&reply, 1)["run"],
        json!({"active": true, "startedAt": 0})
    );
    assert!(row(&reply, 1).get("parentTask").is_none());
    assert!(row(&reply, 1).get("branch").is_none());

    host.tasklists.create("a", "Child", "", 3).unwrap();
    host.tasklists.set_parent("a", 2, 1).unwrap();
    let run = host.live.get_mut("run").unwrap();
    run.set_report(&format!("  one\n\ttwo\u{7} {}", "界".repeat(400)), None);
    run.talk.checkout = Some(placement::Summary {
        root: "/root".into(),
        task: Some(1),
        path: "/root/w".into(),
        branch: Some("task/one".into()),
        base: None,
        integration_ref: None,
        dirty: false,
        approved_automatically: false,
        low_disk: false,
        exited: false,
        history: Vec::new(),
        pin: None,
        state: "bound".into(),
    });
    let reply = board(&host);
    assert_eq!(row(&reply, 2)["parentTask"], 1);
    assert_eq!(row(&reply, 1)["branch"], "task/one");
    let told = &row(&reply, 1)["run"];
    assert!(told["reportedAt"].as_u64().unwrap() > 0);
    let progress = told["progress"].as_str().unwrap();
    assert!(progress.starts_with("one two 界") && progress.ends_with('…'));
    assert_eq!(progress.chars().count(), 160);

    let run = host.live.remove("run").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("run", &run, "done", 9));
    let told = row(&board(&host), 1)["run"].clone();
    assert_eq!(
        (&told["active"], &told["endedAt"]),
        (&json!(false), &json!(9))
    );
    assert_eq!(told["progress"], progress);
}

#[test]
fn a_late_add_reply_is_older_than_a_newer_read() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    let generation = |reply: &Value| reply["generation"].as_u64().unwrap();
    let added = host.add_task(&view, "r", "Task", "").unwrap();
    set(&mut host, 1, Status::Done, "");
    let read = host.board(&view, true).unwrap();
    assert!(generation(&added) < generation(&read));
    let again = host.add_task(&view, "r", "Task", "").unwrap();
    assert!(generation(&again) > generation(&read), "a retry is new");
    assert_eq!(row(&again, 1)["status"], "done");
}

#[test]
fn a_task_that_cannot_be_saved_is_refused_and_can_be_sent_again() {
    let (mut host, dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    let file = super::super::super::super::task_list::tasklist_path(
        &dir.path().join("workspace.json"),
        "a",
        "/root",
    )
    .unwrap();
    std::fs::create_dir(&file).unwrap();
    let error = host.add_task(&view, "r", "Task", "").unwrap_err();
    assert!(error.starts_with("Could not save"), "{error}");
    assert!(host.tasklists.tasks("a").is_empty());
    std::fs::remove_dir(&file).unwrap();
    assert_eq!(host.add_task(&view, "r", "Task", "").unwrap()["added"], 1);
    assert!(std::fs::read_to_string(&file).unwrap().contains("Task"));
}

#[test]
fn a_failed_write_is_told_until_it_succeeds() {
    let (mut host, dir) = two_spaces();
    let file = super::super::super::super::task_list::tasklist_path(
        &dir.path().join("workspace.json"),
        "a",
        "/root",
    )
    .unwrap();
    host.tasklists.create("a", "Task", "", 1).unwrap();
    let before = host.board_state("a", 5);
    let host = Mutex::new(host);
    let told = || {
        let mut reply = json!({});
        tasks::tell_unsaved(&host, "a", &mut reply);
        reply["unsaved"] == true
    };
    std::fs::create_dir(&file).unwrap();
    assert!(tasks::flush_tasks(&host), "it became unsaved");
    assert!(told());
    assert_ne!(host.lock().unwrap().board_state("a", 5), before);
    assert!(!tasks::flush_tasks(&host), "still unsaved, no new signal");
    std::fs::remove_dir(&file).unwrap();
    assert!(tasks::flush_tasks(&host), "saved again");
    assert!(!told());
    assert_eq!(host.lock().unwrap().board_state("a", 5), before);
}

#[test]
fn the_coordinator_of_a_space_without_tasks_is_shown_and_signals() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let (mut model, [id, _]) = model(["A", "B"]);
    let epoch = turn(&mut model, &id, true);
    let mut host = Workers::default();
    let mut read = || {
        let synced =
            panel_topic::sync_host(&mut host, &model, "boot", Some(&id), Some(&path), |_, _| {});
        let scope = scope(&id);
        let view = HostView {
            activation_epoch: epoch,
            permissions: Permissions::none(),
            ..host_view(&scope)
        };
        let reply = host.board(&view, true).unwrap();
        assert_eq!(reply["tasks"], json!([]));
        let revision = synced.updates[0].1.as_ref().map(|v| v["revision"].clone());
        (reply["coordinator"].clone(), revision)
    };
    let show = |epoch, activity, since, queued| {
        let state = ChatState {
            activity,
            since,
            queued,
        };
        show_chat_state(&id, epoch, state);
    };
    assert_eq!(read(), (json!({"state":"idle"}), None));
    show(epoch, Activity::Working, Some(7), 2);
    let working = json!({"state":"working","since":7,"queued":2});
    assert_eq!(read(), (working.clone(), Some(json!(1))));
    assert_eq!(read(), (working, Some(json!(1))));
    show(epoch, Activity::Failed, Some(9), 0);
    let failed = json!({"state":"failed","since":9});
    assert_eq!(read(), (failed, Some(json!(2))));
    show(epoch + 1, Activity::Working, Some(9), 0);
    assert_eq!(read().0, json!({"state":"idle"}), "another activation");
}

#[test]
fn another_window_reads_the_board_and_changes_nothing() {
    let (model, [id, _]) = model(["A", "B"]);
    let mut meta = model
        .spaces()
        .iter()
        .find(|s| s.meta.id == id)
        .unwrap()
        .meta
        .clone();
    meta.view = Some("space-2".into());
    let devices = || WebRemoteState::default().devices();
    let (own, other) = (
        Caller::Desktop("space-2".into()),
        Caller::Desktop("main".into()),
    );
    let (owner, rights) = own.rights(&devices, &meta, false).unwrap();
    assert!(rights.allows(Permission::Assign));
    let (session, rights) = other.rights(&devices, &meta, true).unwrap();
    assert_eq!(session, owner, "it sees what the owning window sees");
    assert_eq!(rights, Permissions::none());
    assert_eq!(
        other.rights(&devices, &meta, false).unwrap_err(),
        "wrong workspace window"
    );
    // Work the host does for a window never crosses over.
    let host = Caller::Desktop("host:main".into());
    assert!(host.rights(&devices, &meta, true).is_err());

    let mut reply = off(&meta);
    add_window(&mut reply, &own, &meta);
    assert!(reply.get("window").is_none());
    add_window(&mut reply, &other, &meta);
    assert_eq!(
        (&reply["window"], &reply["enabled"]),
        (&json!("space-2"), &json!(false))
    );

    let (mut host, _dir) = two_spaces();
    let scope = SpaceScope::new("boot", "a", &session).unwrap();
    let view = HostView {
        permissions: rights,
        ..host_view(&scope)
    };
    let reply = host.board(&view, true).unwrap();
    assert_eq!(
        (&reply["canAdd"], &reply["canSetStatus"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(
        host.add_task(&view, "r", "Task", ""),
        Err("permission denied".into())
    );
}

#[test]
fn a_device_without_view_reads_no_board_from_any_window() {
    let (model, [id, _]) = model(["A", "B"]);
    let meta = model
        .spaces()
        .iter()
        .find(|s| s.meta.id == id)
        .unwrap()
        .meta
        .clone();
    let web = WebRemoteState::default();
    let devices = web.devices();
    let spaces = [id.clone()];
    let (device, _) = devices.add_with_grant_and_spaces("phone", Grant::ALL, spaces.clone().into());
    let caller = |view: bool| {
        let epoch = devices.inventory()[0].grant_epoch;
        let grant = OrchestrationGrant {
            view,
            ..Default::default()
        };
        devices
            .set_orchestration_grant(&device.id, epoch, &id, grant)
            .unwrap();
        Caller::Browser(AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: "session".into(),
            document_id: "document".into(),
            grant_epoch: devices.inventory()[0].grant_epoch,
            space_ids: spaces.clone().into(),
        })
    };
    let state = || web.devices();
    let viewer = caller(true);
    let (_, rights) = viewer.rights(&state, &meta, true).unwrap();
    assert_eq!(rights, Permissions::none());
    let revoked = caller(false);
    for caller in [&viewer, &revoked] {
        assert!(caller.rights(&state, &meta, true).is_err());
    }
}

#[test]
fn an_open_request_names_what_it_is_about() {
    let evidence = |host: &Workers, permissions: Permissions| {
        let scope = scope("a");
        let view = HostView {
            permissions,
            ..host_view(&scope)
        };
        row(&host.board(&view, true).unwrap(), 1)["evidence"].clone()
    };
    let none = Permissions::none;
    let decides = || {
        none()
            .allow(Permission::Assign)
            .allow(Permission::Approve)
            .allow(Permission::Stop)
    };
    let (mut host, _dir) = started();
    assert_eq!(evidence(&host, decides()), Value::Null, "nothing is open");

    let run = host.live.get_mut("run").unwrap();
    run.report_state = Some("question".into());
    run.ask(&json!({"choices": ["A", "B"]}), false);
    for revision in [3, 4] {
        host.live.get_mut("run").unwrap().task_revision = revision;
        // The same as the panel says for this run.
        let shown = host.snapshot(&host_view(&scope("a")))["runs"][0]["questionRevision"].clone();
        assert_eq!(shown, revision);
        assert_eq!(evidence(&host, none()), format!("run:{revision}"));
    }

    let mut terminal = delegation::tests::coordinator(5, true, 9);
    let pty = terminal.pty;
    let run = host.live.get_mut("run").unwrap();
    run.report_state = None;
    run.inbox.pending = None;
    run.coordinator = Some(Owner::Terminal(pty));
    let stop = delegation::tests::stop_for("run", run, u64::MAX);
    terminal.stops.insert("stop-1".into(), stop);
    host.coordinators.insert("a".into(), terminal);
    assert_eq!(attention(&host).as_deref(), Some("stop"));
    assert_eq!(evidence(&host, decides()), "stop-1");
    assert_eq!(evidence(&host, none()), Value::Null);

    let mut chat = delegation::Board::new(bot("a", 5), 5);
    propose(&mut chat);
    let id = chat.proposals.keys().next().unwrap().clone();
    host.bots.insert("a".into(), chat);
    assert_eq!(evidence(&host, decides()), id);
    assert_eq!(evidence(&host, none()), Value::Null);
}

#[test]
fn a_snoozed_task_is_quiet_until_something_asks_again() {
    let (mut host, _dir) = two_spaces();
    host.tasklists.create("a", "Task", "", 1).unwrap();
    let ask = task_list::Change {
        status: Some(task_list::Status::NeedsYou),
        note: Some("Which?".into()),
        ..Default::default()
    };
    host.tasklists.update_person("a", 1, 1, ask, 2).unwrap();
    assert_eq!(attention(&host).as_deref(), Some("asked"));
    assert_eq!(host.waiting("a", None), 1);
    let before = host.tasklists.listed("a", clock());

    let until = clock() + 60_000;
    let own = scope("a");
    let none = HostView {
        permissions: Permissions::none(),
        ..host_view(&own)
    };
    let refused = host.snooze_task(&none, (1, 2), Some(until), clock());
    assert_eq!(refused.unwrap_err(), "permission denied");
    host.snooze_task(&host_view(&own), (1, 2), Some(until), clock())
        .unwrap();
    assert_eq!(attention(&host), None);
    assert_eq!(host.waiting("a", None), 0);
    let shown = row(&board(&host), 1).clone();
    assert_eq!(shown["snoozedUntil"], until);
    assert_eq!(
        (&shown["status"], &shown["stored"]),
        (&json!("waiting"), &json!("needs_you"))
    );
    assert_ne!(host.tasklists.listed("a", clock()), before);
    assert_eq!(host.tasklists.snooze_end("a", clock()), Some(until));
    // It ends by itself, and the panel hears of it.
    assert_eq!(host.tasklists.listed("a", until), before);

    let mut chat = delegation::Board::new(bot("a", 5), 5);
    propose(&mut chat);
    host.bots.insert("a".into(), chat);
    assert_eq!(attention(&host).as_deref(), Some("approval"));
    assert!(row(&board(&host), 1)["snoozedUntil"].is_null());
}

#[test]
fn an_open_panel_hears_of_a_comment() {
    let (mut host, _dir) = two_spaces();
    host.tasklists.create("a", "Task", "", 1).unwrap();
    let before = host.tasklists.listed("a", 2);
    let (mut list, _) = host.tasklists.list_and_dirty("a").unwrap();
    task_list::comment(&mut list, 1, "k", "Use CSV", 0, 2).unwrap();
    host.tasklists.restore("a", list, false);
    assert_ne!(host.tasklists.listed("a", 2), before);
}

mod active_runs;

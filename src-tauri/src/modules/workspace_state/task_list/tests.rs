use super::*;

mod archive;

fn with_task(list: &mut TaskList, title: &str, at: u64) -> Task {
    create(list, title, "", at).unwrap()
}

#[test]
fn create_starts_planned_and_the_201st_open_is_refused() {
    let mut list = TaskList::new();
    for i in 1..=MAX_OPEN {
        let task = create(&mut list, &format!("Task {i}"), "", 100 + i as u64).unwrap();
        assert_eq!(task.id as usize, i);
        assert_eq!(task.status, Status::Planned);
        assert_eq!(task.set_by, SetBy::Agent);
    }
    assert_eq!(list.open_count(), 200);
    let err = create(&mut list, "Task 201", "", 200).unwrap_err();
    assert_eq!(err.code, "queue_full");
    assert_eq!(err.message, "close tasks first");
    assert_eq!(list.tasks.len(), 200);
}

#[test]
fn title_and_note_limits_and_bad_characters() {
    let mut list = TaskList::new();
    assert!(validate_title("").is_err());
    assert!(validate_title(&"x".repeat(80)).is_ok());
    assert!(validate_title(&"x".repeat(81)).is_err());
    assert!(validate_note(&"x".repeat(240)).is_ok());
    assert!(validate_note(&"x".repeat(241)).is_err());
    for bad in [
        "a\nb",
        "a\rb",
        "a\u{0000}b",
        "a\u{200e}b",
        "a\u{202e}b",
        "a\u{2066}b",
    ] {
        let err = create(&mut list, bad, "", 1).unwrap_err();
        assert_eq!(err.code, "invalid_input", "{bad:?}");
        assert!(validate_note(bad).is_err());
    }
    assert!(list.tasks.is_empty());
}

#[test]
fn stale_revision_returns_the_current_task() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    let stale = Change {
        status: Some(Status::Done),
        ..Change::default()
    };
    let err = agent_update(
        &mut list,
        task.id,
        task.revision + 1,
        stale.clone(),
        WorkerView::default(),
        20,
    )
    .unwrap_err();
    assert_eq!(err.code, "stale_context");
    assert_eq!(err.task.as_deref().unwrap().revision, task.revision);
    let err = person_update(&mut list, task.id, 0, stale, 20).unwrap_err();
    assert_eq!(err.code, "stale_context");
}

#[test]
fn person_change_raises_both_revisions_and_reopens() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    let done = person_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::Done),
            ..Change::default()
        },
        20,
    )
    .unwrap();
    assert!(done.changed);
    assert_eq!(done.task.set_by, SetBy::Person);
    assert_eq!(done.task.revision, task.revision + 1);
    assert_eq!(done.task.person_revision, 1);
    let same = person_update(
        &mut list,
        task.id,
        done.task.revision,
        Change {
            status: Some(Status::Done),
            ..Change::default()
        },
        30,
    )
    .unwrap();
    assert!(!same.changed);
    assert_eq!(same.task.revision, done.task.revision);
    assert_eq!(same.task.updated_at, done.task.updated_at);
    let reopened = person_update(
        &mut list,
        task.id,
        done.task.revision,
        Change {
            status: Some(Status::Planned),
            ..Change::default()
        },
        40,
    )
    .unwrap();
    assert_eq!(reopened.task.status, Status::Planned);
    assert_eq!(reopened.task.person_revision, 2);
}

#[test]
fn a_person_closed_task_is_final_for_agents() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    let closed = person_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::Canceled),
            ..Change::default()
        },
        20,
    )
    .unwrap();
    for next in [
        Status::Planned,
        Status::InProgress,
        Status::Waiting,
        Status::Done,
        Status::Canceled,
    ] {
        let err = agent_update(
            &mut list,
            task.id,
            closed.task.revision,
            Change {
                status: Some(next),
                ..Change::default()
            },
            WorkerView::default(),
            30,
        )
        .unwrap_err();
        assert_eq!(err.code, "task_closed", "{next:?}");
        assert_eq!(err.task.unwrap().status, Status::Canceled);
    }
}

#[test]
fn agent_update_respects_a_running_worker_and_requires_a_note() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    let running = WorkerView {
        running: true,
        reported_done: false,
    };
    for status in [Status::Done, Status::Canceled, Status::Planned] {
        let err = agent_update(
            &mut list,
            task.id,
            task.revision,
            Change {
                status: Some(status),
                ..Change::default()
            },
            running,
            20,
        )
        .unwrap_err();
        assert_eq!(err.code, "worker_running", "{status:?}");
    }
    let reported = WorkerView {
        running: true,
        reported_done: true,
    };
    let ok = agent_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::Done),
            ..Change::default()
        },
        reported,
        30,
    )
    .unwrap();
    assert_eq!(ok.task.status, Status::Done);

    let task = create(&mut list, "Second", "", 40).unwrap();
    let err = agent_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::NeedsYou),
            ..Change::default()
        },
        WorkerView::default(),
        50,
    )
    .unwrap_err();
    assert_eq!(err.code, "note_required");
    let ok = agent_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::NeedsYou),
            note: Some("Which CSV?".into()),
            ..Change::default()
        },
        WorkerView::default(),
        60,
    )
    .unwrap();
    assert_eq!(ok.task.status, Status::NeedsYou);
    assert_eq!(ok.task.note, "Which CSV?");
}

#[test]
fn agent_update_that_changes_nothing_writes_nothing() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    let same = agent_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            title: Some("Fix CSV import".into()),
            ..Change::default()
        },
        WorkerView::default(),
        20,
    )
    .unwrap();
    assert!(!same.changed);
    assert_eq!(same.task.revision, task.revision);
    assert_eq!(same.task.updated_at, 10);
}

#[test]
fn table_c_worker_started_and_progress_make_in_progress() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    let first = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        20,
    )
    .unwrap();
    assert!(first.changed);
    assert_eq!(first.task.status, Status::InProgress);
    assert_eq!(first.task.set_by, SetBy::Tyller);
    assert_eq!(first.task.runs, vec!["run-1"]);
    let second = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Progress {
            run: "run-1".into(),
        },
        true,
        30,
    )
    .unwrap();
    assert!(!second.changed);
}

#[test]
fn table_c_worker_done_waits_for_a_live_coordinator() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        15,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone {
            run: "run-1".into(),
        },
        true,
        20,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::Waiting);
    assert_eq!(update.task.note, "Reported, coordinator checks it");

    let other = create(&mut list, "Second", "", 30).unwrap();
    worker_event(
        &mut list,
        other.id,
        WorkerEvent::Started {
            run: "run-2".into(),
        },
        false,
        35,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        other.id,
        WorkerEvent::ReportedDone {
            run: "run-2".into(),
        },
        false,
        40,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::Done);
}

#[test]
fn table_c_worker_failed_or_ended_with_and_without_a_coordinator() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        15,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Failed {
            run: "run-1".into(),
            reason: Some("Tests failed".into()),
        },
        true,
        20,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::Waiting);
    assert_eq!(update.task.note, "Tests failed");

    let second = create(&mut list, "Second", "", 30).unwrap();
    worker_event(
        &mut list,
        second.id,
        WorkerEvent::Started {
            run: "run-2".into(),
        },
        true,
        35,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        second.id,
        WorkerEvent::Ended {
            run: "run-2".into(),
            reason: None,
        },
        true,
        40,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::Waiting);
    assert_eq!(update.task.note, ENDED_REVIEW);

    let third = create(&mut list, "Third", "", 50).unwrap();
    worker_event(
        &mut list,
        third.id,
        WorkerEvent::Started {
            run: "run-3".into(),
        },
        false,
        55,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        third.id,
        WorkerEvent::Failed {
            run: "run-3".into(),
            reason: None,
        },
        false,
        60,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::NeedsYou);
    assert_eq!(update.task.note, FAILED);

    let fourth = create(&mut list, "Fourth", "", 70).unwrap();
    worker_event(
        &mut list,
        fourth.id,
        WorkerEvent::Started {
            run: "run-4".into(),
        },
        false,
        75,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        fourth.id,
        WorkerEvent::Ended {
            run: "run-4".into(),
            reason: Some("Exit 1".into()),
        },
        false,
        80,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::NeedsYou);
    assert_eq!(update.task.note, "Exit 1");
}

#[test]
fn table_c_worker_stopped_leaves_a_canceled_task_alone() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        15,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Stopped {
            run: "run-1".into(),
            by_coordinator: false,
        },
        true,
        20,
    )
    .unwrap();
    assert_eq!(update.task.status, Status::Waiting);
    assert_eq!(update.task.note, "Stopped");

    let task = create(&mut list, "Second", "", 30).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-2".into(),
        },
        true,
        35,
    )
    .unwrap();
    let task = list.task(task.id).unwrap().clone();
    let canceled = person_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::Canceled),
            ..Change::default()
        },
        40,
    )
    .unwrap();
    let update = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Stopped {
            run: "run-2".into(),
            by_coordinator: false,
        },
        true,
        50,
    )
    .unwrap();
    assert!(!update.changed);
    assert_eq!(update.task.status, Status::Canceled);
    assert_eq!(update.task.revision, canceled.task.revision);
}

#[test]
fn table_c_coordinator_ended_and_agent_done() {
    let mut list = TaskList::new();
    let own = create(&mut list, "Own work", "", 10).unwrap();
    let with_worker = create(&mut list, "With worker", "", 10).unwrap();
    worker_event(
        &mut list,
        with_worker.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        11,
    )
    .unwrap();
    let person_task = create(&mut list, "Person task", "", 10).unwrap();
    person_update(
        &mut list,
        person_task.id,
        person_task.revision,
        Change {
            title: Some("Person titled".into()),
            ..Change::default()
        },
        12,
    )
    .unwrap();
    let done = create(&mut list, "Done work", "", 10).unwrap();
    agent_update(
        &mut list,
        done.id,
        done.revision,
        Change {
            status: Some(Status::Done),
            ..Change::default()
        },
        WorkerView::default(),
        13,
    )
    .unwrap();
    let ended = coordinator_ended(&mut list, &["run-1".to_owned()], 20);
    assert_eq!(ended, 1);
    let own = list.task(own.id).unwrap();
    assert_eq!(own.status, Status::Waiting);
    assert_eq!(own.note, "Coordinator ended");
    assert_eq!(own.set_by, SetBy::Tyller);
    assert_eq!(
        list.task(with_worker.id).unwrap().status,
        Status::InProgress
    );
    assert_eq!(list.task(person_task.id).unwrap().status, Status::Planned);
    assert_eq!(list.task(done.id).unwrap().status, Status::Done);
    assert_eq!(coordinator_ended(&mut list, &["run-1".to_owned()], 21), 0);
}

#[test]
fn a_restart_asks_one_question_and_shown_status_follows_open_needs() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        20,
    )
    .unwrap();
    assert_eq!(after_restart(&mut list, &[], false, 30), 1);
    let task = list.task(task.id).cloned().unwrap();
    assert_eq!(task.status, Status::NeedsYou);
    let asked = task.decision.as_ref().unwrap();
    assert!(task.pending() && asked.choices.len() == 3);
    assert_eq!(asked.recommended.as_ref(), asked.choices.first());
    assert_eq!(after_restart(&mut list, &[], false, 31), 0);
    for (reason, expected) in [
        (Reason::Approval, "approval"),
        (Reason::Question, "question"),
        (Reason::Stop, "stop"),
        (Reason::Brief, "brief"),
    ] {
        let shown = shown_status(&task, Some(reason));
        assert_eq!(shown.status, Status::NeedsYou);
        assert_eq!(shown.reason.map(Reason::as_str), Some(expected));
    }
    assert_eq!(shown_status(&task, None).status, Status::NeedsYou);

    let done = Task {
        status: Status::Done,
        ..task.clone()
    };
    let shown = shown_status(&done, Some(Reason::Approval));
    assert_eq!(shown.status, Status::Done);
    assert_eq!(shown.reason, None);
}

#[test]
fn import_is_repeatable_and_maps_the_old_states() {
    let mut list = TaskList::new();
    let records = vec![
        RunRecord {
            run_id: "r1".into(),
            title: "One".into(),
            state: "done".into(),
            at: 100,
        },
        RunRecord {
            run_id: "r2".into(),
            title: "Two".into(),
            state: "stopped".into(),
            at: 110,
        },
        RunRecord {
            run_id: "r3".into(),
            title: "Three".into(),
            state: "failed".into(),
            at: 120,
        },
        RunRecord {
            run_id: "r4".into(),
            title: "Four".into(),
            state: "ended".into(),
            at: 130,
        },
        RunRecord {
            run_id: "r5".into(),
            title: "Five".into(),
            state: "unknown".into(),
            at: 140,
        },
        RunRecord {
            run_id: "r6".into(),
            title: "Six".into(),
            state: "running".into(),
            at: 150,
        },
        RunRecord {
            run_id: String::new(),
            title: "Ignored".into(),
            state: "done".into(),
            at: 160,
        },
    ];
    assert_eq!(import_runs(&mut list, &records, 999), 6);
    assert_eq!(import_runs(&mut list, &records, 1000), 0);
    assert_eq!(list.tasks.len(), 6);
    let state = |id| {
        let task = list.task(id).unwrap();
        (id, task.status, task.note.as_str(), task.runs[0].as_str())
    };
    assert_eq!(state(1), (1, Status::Done, "", "r1"));
    assert_eq!(state(2), (2, Status::Canceled, "", "r2"));
    assert_eq!(state(3), (3, Status::Canceled, "Failed", "r3"));
    assert_eq!(
        state(4),
        (
            4,
            Status::Canceled,
            "The worker ended without a result.",
            "r4"
        )
    );
    assert_eq!(
        state(5),
        (
            5,
            Status::Canceled,
            "The worker ended without a result.",
            "r5"
        )
    );
    assert_eq!(state(6), (6, Status::InProgress, "", "r6"));
    assert_eq!(list.run_task("r3"), Some(3));
    assert_eq!(list.task(1).unwrap().updated_at, 100);
    // A run already named by a task is not imported again.
    let task = create(&mut list, "Existing", "", 200).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "r7".into() },
        true,
        201,
    )
    .unwrap();
    let more = vec![RunRecord {
        run_id: "r7".into(),
        title: "Seven".into(),
        state: "done".into(),
        at: 300,
    }];
    assert_eq!(import_runs(&mut list, &more, 400), 0);
}

#[test]
fn import_cleans_titles_and_truncates_to_eight_runs() {
    let mut list = TaskList::new();
    let records = vec![RunRecord {
        run_id: "r1".into(),
        title: format!("  bad\u{202e}title\n{}  ", "x".repeat(100)),
        state: "done".into(),
        at: 1,
    }];
    assert_eq!(import_runs(&mut list, &records, 1), 1);
    let task = list.task(1).unwrap();
    assert!(!task.title.chars().any(forbidden));
    assert_eq!(task.title.chars().count(), MAX_TITLE);
    let empty = vec![RunRecord {
        run_id: "r2".into(),
        title: "   ".into(),
        state: "done".into(),
        at: 2,
    }];
    import_runs(&mut list, &empty, 2);
    assert_eq!(list.task(2).unwrap().title, "Worker run");

    let task = create(&mut list, "Many runs", "", 10).unwrap();
    for i in 0..12 {
        let update = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started {
                run: format!("run-{i}"),
            },
            true,
            20 + i as u64,
        )
        .unwrap();
        if i == 0 {
            assert_eq!(update.task.revision, task.revision + 1);
        }
    }
    let task = list.task(task.id).unwrap();
    assert_eq!(task.runs.len(), MAX_RUNS);
    assert_eq!(task.runs.first().map(String::as_str), Some("run-4"));
    assert_eq!(task.runs.last().map(String::as_str), Some("run-11"));
}

#[test]
fn unknown_fields_load_and_a_damaged_file_is_kept_as_bad() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-test.json");
    let json = r#"{
            "nextId": 3,
            "future": {"anything": true},
            "tasks": [{
                "id": 2,
                "title": "Kept",
                "status": "in_progress",
                "note": "",
                "runs": ["r1"],
                "setBy": "turbo",
                "revision": 4,
                "personRevision": 1,
                "createdAt": 10,
                "updatedAt": 20,
                "extra": 1
            }]
        }"#;
    // setBy "turbo" is unknown: the file is damaged, not silently guessed.
    let mut list = load(&path).unwrap();
    assert!(list.tasks.is_empty());

    std::fs::write(&path, json).unwrap();
    list = load(&path).unwrap();
    assert!(list.tasks.is_empty(), "unknown enum value is not guessed");
    let bad = PathBuf::from(format!("{}.bad", path.display()));
    assert!(bad.exists());
    assert!(!path.exists());
    let _ = std::fs::remove_file(&bad);

    let valid = r#"{
            "nextId": 3,
            "future": {"anything": true},
            "tasks": [{
                "id": 2,
                "title": "Kept",
                "status": "in_progress",
                "note": "",
                "runs": ["r1"],
                "setBy": "agent",
                "revision": 4,
                "personRevision": 1,
                "createdAt": 10,
                "updatedAt": 20,
                "extra": 1
            }]
        }"#;
    std::fs::write(&path, valid).unwrap();
    list = load(&path).unwrap();
    assert_eq!(list.next_id, 3);
    assert_eq!(list.tasks.len(), 1);
    assert_eq!(list.tasks[0].title, "Kept");
    assert_eq!(list.tasks[0].status, Status::InProgress);
}

#[test]
fn damaged_json_is_kept_as_bad() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-test.json");
    std::fs::write(&path, b"{not json").unwrap();
    let list = load(&path).unwrap();
    assert!(list.tasks.is_empty());
    let bad = dir.path().join("tasklist-test.json.bad");
    assert_eq!(std::fs::read(&bad).unwrap(), b"{not json");
    assert!(!path.exists());
}

#[test]
fn later_damaged_files_keep_the_earlier_bad_files_and_three_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-test.json");
    for i in 1..=4 {
        std::fs::write(&path, format!("bad{i}")).unwrap();
        let list = load(&path).unwrap();
        assert!(list.tasks.is_empty());
        assert!(!path.exists());
    }
    let kept: Vec<String> = ["bad", "bad.1", "bad.2"]
        .iter()
        .map(|suffix| {
            std::fs::read_to_string(dir.path().join(format!("tasklist-test.json.{suffix}")))
                .unwrap()
        })
        .collect();
    assert_eq!(
        kept,
        vec!["bad1".to_owned(), "bad2".to_owned(), "bad4".to_owned()]
    );
}

#[test]
fn load_round_trip_keeps_the_shape() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace.json");
    let path = tasklist_path(&workspace, "space", "/root").unwrap();
    assert!(path.to_string_lossy().contains("tasklist-"));
    assert_ne!(path, tasklist_path(&workspace, "other", "/root").unwrap());
    assert_ne!(path, tasklist_path(&workspace, "space", "/other").unwrap());

    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "check rows", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started {
            run: "run-1".into(),
        },
        true,
        20,
    )
    .unwrap();
    std::fs::write(&path, serde_json::to_vec(&list).unwrap()).unwrap();
    let loaded = load(&path).unwrap();
    assert_eq!(loaded, list);
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["tasks"][0]["setBy"], "tyller");
    assert_eq!(raw["tasks"][0]["status"], "in_progress");
    assert_eq!(raw["nextId"], 2);
}

#[test]
fn rate_allows_thirty_a_minute_per_pane() {
    let mut rate = Rate::default();
    for i in 0..30 {
        assert!(rate.allow(1000), "{i}");
    }
    assert!(!rate.allow(1000));
    assert!(!rate.allow(60_999), "the window is one minute");
    assert!(rate.allow(61_000), "the stamps left the window");
    // The panes keep their own tally.
    let mut other = Rate::default();
    assert!(other.allow(1000));
}

#[test]
fn older_run_events_do_not_move_a_task_with_a_newer_run() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        20,
    )
    .unwrap();
    let b = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "B".into() },
        true,
        30,
    )
    .unwrap();
    assert_eq!(b.task.runs, vec!["A", "B"]);
    let baseline = b.task.clone();
    let events = [
        WorkerEvent::ReportedDone { run: "A".into() },
        WorkerEvent::Failed {
            run: "A".into(),
            reason: Some("old failed".into()),
        },
        WorkerEvent::Ended {
            run: "A".into(),
            reason: None,
        },
        WorkerEvent::Stopped {
            run: "A".into(),
            by_coordinator: false,
        },
        WorkerEvent::Progress { run: "A".into() },
    ];
    for (i, event) in events.into_iter().enumerate() {
        let update = worker_event(&mut list, task.id, event, true, 40 + i as u64).unwrap();
        assert!(!update.changed, "old run event {i} changed the task");
        assert_eq!(update.task, baseline);
    }
    let done = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "B".into() },
        true,
        60,
    )
    .unwrap();
    assert!(done.changed);
    assert_eq!(done.task.status, Status::Waiting);
    assert_eq!(done.task.note, "Reported, coordinator checks it");
}

#[test]
fn started_makes_a_known_run_the_newest_again() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        20,
    )
    .unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "B".into() },
        true,
        30,
    )
    .unwrap();
    let again = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        40,
    )
    .unwrap();
    assert!(again.changed);
    assert_eq!(again.task.runs, vec!["B", "A"]);
    assert_eq!(again.task.status, Status::InProgress);
    let done = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "A".into() },
        true,
        50,
    )
    .unwrap();
    assert_eq!(done.task.status, Status::Waiting);

    // A new start of the same run clears the reported marker.
    let restarted = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        60,
    )
    .unwrap();
    assert_eq!(restarted.task.status, Status::InProgress);
    let ended = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Ended {
            run: "A".into(),
            reason: None,
        },
        true,
        70,
    )
    .unwrap();
    assert!(ended.changed);
    assert_eq!(ended.task.status, Status::Waiting);
    assert_eq!(ended.task.note, ENDED_REVIEW);
}

#[test]
fn ended_after_reported_done_changes_nothing() {
    let mut list = TaskList::new();
    let task = create(&mut list, "With coordinator", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        20,
    )
    .unwrap();
    let reported = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "A".into() },
        true,
        30,
    )
    .unwrap();
    assert_eq!(reported.task.note, "Reported, coordinator checks it");
    for (i, live) in [true, false].into_iter().enumerate() {
        let ended = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Ended {
                run: "A".into(),
                reason: None,
            },
            live,
            40 + i as u64,
        )
        .unwrap();
        assert!(!ended.changed);
        assert_eq!(ended.task.status, Status::Waiting);
        assert_eq!(ended.task.revision, reported.task.revision);
    }

    let task = create(&mut list, "No coordinator", "", 50).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "B".into() },
        false,
        55,
    )
    .unwrap();
    let done = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "B".into() },
        false,
        60,
    )
    .unwrap();
    assert_eq!(done.task.status, Status::Done);
    let ended = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Ended {
            run: "B".into(),
            reason: None,
        },
        false,
        65,
    )
    .unwrap();
    assert!(!ended.changed);
    assert_eq!(ended.task.status, Status::Done);

    let task = create(&mut list, "Moved on", "", 70).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "C".into() },
        true,
        75,
    )
    .unwrap();
    let reported = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "C".into() },
        true,
        80,
    )
    .unwrap();
    let moved = agent_update(
        &mut list,
        task.id,
        reported.task.revision,
        Change {
            status: Some(Status::NeedsYou),
            note: Some("Which file?".into()),
            ..Change::default()
        },
        WorkerView::default(),
        85,
    )
    .unwrap();
    let ended = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Ended {
            run: "C".into(),
            reason: None,
        },
        true,
        90,
    )
    .unwrap();
    assert!(!ended.changed);
    assert_eq!(ended.task.status, Status::NeedsYou);
    assert_eq!(ended.task.note, "Which file?");
    assert_eq!(ended.task.revision, moved.task.revision);
}

#[test]
fn stopped_after_reported_done_stays_reported() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Check backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        20,
    )
    .unwrap();
    let reported = worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "A".into() },
        true,
        30,
    )
    .unwrap();
    assert_eq!(
        (reported.task.status, reported.task.note.as_str()),
        (Status::Waiting, "Reported, coordinator checks it")
    );
    let stopped = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Stopped {
            run: "A".into(),
            by_coordinator: false,
        },
        true,
        40,
    )
    .unwrap();
    assert!(!stopped.changed);
    assert_eq!(stopped.task.status, Status::Waiting);
    assert_eq!(stopped.task.note, "Reported, coordinator checks it");
    assert_eq!(stopped.task.revision, reported.task.revision);
}

#[test]
fn forgotten_run_ids_are_kept_and_skipped_on_import() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-test.json");
    let mut list = TaskList::new();
    let task = create(&mut list, "Many runs", "", 10).unwrap();
    for i in 0..10 {
        worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started {
                run: format!("run-{i}"),
            },
            true,
            20 + i as u64,
        )
        .unwrap();
    }
    let kept = list.task(task.id).unwrap();
    assert_eq!(kept.runs.len(), MAX_RUNS);
    assert_eq!(kept.runs.first().map(String::as_str), Some("run-2"));
    assert_eq!(list.forgotten, vec!["run-0", "run-1"]);
    let records: Vec<RunRecord> = (0..10)
        .map(|i| RunRecord {
            run_id: format!("run-{i}"),
            title: "Old".into(),
            state: "done".into(),
            at: 1,
        })
        .collect();
    assert_eq!(import_runs(&mut list, &records, 500), 0);

    std::fs::write(&path, serde_json::to_vec(&list).unwrap()).unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["forgotten"], serde_json::json!(["run-0", "run-1"]));
    let mut loaded = load(&path).unwrap();
    assert_eq!(loaded.forgotten, vec!["run-0", "run-1"]);
    assert_eq!(import_runs(&mut loaded, &records, 501), 0);
    let fresh = vec![RunRecord {
        run_id: "run-10".into(),
        title: "Fresh".into(),
        state: "done".into(),
        at: 2,
    }];
    assert_eq!(import_runs(&mut loaded, &fresh, 502), 1);

    let mut many = TaskList::new();
    let task = create(&mut many, "Many", "", 1).unwrap();
    for i in 0..115 {
        worker_event(
            &mut many,
            task.id,
            WorkerEvent::Started {
                run: format!("r-{i:03}"),
            },
            true,
            10 + i as u64,
        )
        .unwrap();
    }
    assert_eq!(many.forgotten.len(), 100);
    assert_eq!(many.forgotten.first().map(String::as_str), Some("r-007"));
    assert_eq!(many.forgotten.last().map(String::as_str), Some("r-106"));
}

#[test]
fn progress_after_reported_done_lets_a_later_exit_wait_again() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        20,
    )
    .unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::ReportedDone { run: "A".into() },
        true,
        30,
    )
    .unwrap();
    let progress = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Progress { run: "A".into() },
        true,
        40,
    )
    .unwrap();
    assert_eq!(progress.task.status, Status::InProgress);
    assert_eq!(progress.task.reported_run, None);
    assert_eq!(progress.task.note, "");
    let ended = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Ended {
            run: "A".into(),
            reason: None,
        },
        true,
        50,
    )
    .unwrap();
    assert!(ended.changed);
    assert_eq!(ended.task.status, Status::Waiting);
    assert_eq!(ended.task.note, ENDED_REVIEW);

    let moved = create(&mut list, "Moved on", "", 60).unwrap();
    worker_event(
        &mut list,
        moved.id,
        WorkerEvent::Started { run: "B".into() },
        true,
        61,
    )
    .unwrap();
    let reported = worker_event(
        &mut list,
        moved.id,
        WorkerEvent::ReportedDone { run: "B".into() },
        true,
        62,
    )
    .unwrap();
    person_update(
        &mut list,
        moved.id,
        reported.task.revision,
        Change {
            status: Some(Status::InProgress),
            ..Default::default()
        },
        63,
    )
    .unwrap();
    let stopped = worker_event(
        &mut list,
        moved.id,
        WorkerEvent::Stopped {
            run: "B".into(),
            by_coordinator: false,
        },
        true,
        64,
    )
    .unwrap();
    assert!(stopped.changed);
    assert_eq!(stopped.task.status, Status::Waiting);
    assert_eq!(stopped.task.note, "Stopped");
}

#[test]
fn tyller_notes_clear_on_started_and_progress_but_agent_notes_stay() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Build backend", "", 10).unwrap();
    worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "A".into() },
        true,
        20,
    )
    .unwrap();
    let failed = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Failed {
            run: "A".into(),
            reason: Some("Tests failed".into()),
        },
        true,
        30,
    )
    .unwrap();
    assert_eq!(failed.task.note, "Tests failed");
    let started = worker_event(
        &mut list,
        task.id,
        WorkerEvent::Started { run: "B".into() },
        true,
        40,
    )
    .unwrap();
    assert_eq!(started.task.status, Status::InProgress);
    assert_eq!(started.task.note, "");

    let noted = create(&mut list, "Ask", "", 50).unwrap();
    let asked = agent_update(
        &mut list,
        noted.id,
        1,
        Change {
            status: Some(Status::NeedsYou),
            note: Some("Which CSV?".into()),
            ..Default::default()
        },
        WorkerView::default(),
        60,
    )
    .unwrap();
    assert_eq!(asked.task.note, "Which CSV?");
    let started = worker_event(
        &mut list,
        noted.id,
        WorkerEvent::Started { run: "C".into() },
        true,
        70,
    )
    .unwrap();
    assert_eq!(started.task.note, "Which CSV?", "an agent note is kept");
}

#[test]
fn a_person_sets_needs_you_without_a_note() {
    let mut list = TaskList::new();
    let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
    let updated = person_update(
        &mut list,
        task.id,
        task.revision,
        Change {
            status: Some(Status::NeedsYou),
            ..Default::default()
        },
        20,
    )
    .unwrap();
    assert!(updated.changed);
    assert_eq!(updated.task.status, Status::NeedsYou);
    assert_eq!(updated.task.note, "");
    let err = agent_update(
        &mut list,
        updated.task.id,
        updated.task.revision,
        Change {
            status: Some(Status::NeedsYou),
            ..Default::default()
        },
        WorkerView::default(),
        30,
    )
    .unwrap_err();
    assert_eq!(err.code, "note_required");
}

#[test]
fn coordinator_ended_takes_in_progress_tasks_without_a_live_run() {
    let mut list = TaskList::new();
    let live = create(&mut list, "Live work", "", 10).unwrap();
    worker_event(
        &mut list,
        live.id,
        WorkerEvent::Started {
            run: "run-live".into(),
        },
        true,
        11,
    )
    .unwrap();
    let gone = create(&mut list, "Gone work", "", 10).unwrap();
    worker_event(
        &mut list,
        gone.id,
        WorkerEvent::Started {
            run: "run-gone".into(),
        },
        true,
        12,
    )
    .unwrap();
    let person = create(&mut list, "Person work", "", 10).unwrap();
    person_update(
        &mut list,
        person.id,
        person.revision,
        Change {
            status: Some(Status::InProgress),
            ..Default::default()
        },
        13,
    )
    .unwrap();
    let planned = create(&mut list, "Planned", "", 10).unwrap();
    person_update(
        &mut list,
        planned.id,
        planned.revision,
        Change {
            title: Some("Person planned".into()),
            ..Default::default()
        },
        14,
    )
    .unwrap();
    assert_eq!(
        coordinator_ended(&mut list, &["run-live".to_owned()], 20),
        2
    );
    let live = list.task(live.id).unwrap();
    assert_eq!(live.status, Status::InProgress, "a live run keeps its task");
    for id in [gone.id, person.id] {
        let task = list.task(id).unwrap();
        assert_eq!(task.status, Status::Waiting);
        assert_eq!(task.note, "Coordinator ended");
    }
    assert_eq!(list.task(planned.id).unwrap().status, Status::Planned);
}

#[test]
fn after_restart_keeps_only_tasks_with_a_live_run_in_progress() {
    let mut list = TaskList::new();
    let live = create(&mut list, "Live work", "", 10).unwrap();
    worker_event(
        &mut list,
        live.id,
        WorkerEvent::Started {
            run: "run-live".into(),
        },
        true,
        11,
    )
    .unwrap();
    let old = create(&mut list, "Old work", "", 10).unwrap();
    worker_event(
        &mut list,
        old.id,
        WorkerEvent::Started {
            run: "run-old".into(),
        },
        true,
        12,
    )
    .unwrap();
    assert_eq!(
        after_restart(&mut list, &["run-live".to_owned()], false, 20),
        1
    );
    assert_eq!(list.task(live.id).unwrap().status, Status::InProgress);
    let old = list.task(old.id).unwrap();
    assert_eq!(old.status, Status::NeedsYou);
    assert!(old.pending());
}

/// A file from before `proposed`, or a spawn that did not name its task.
#[test]
fn a_coordinators_needs_you_waits_after_a_restart_and_can_still_be_moved() {
    let ask = |list: &mut TaskList, person: bool| {
        let task = create(list, "Assign another opencode worker", "", 10).unwrap();
        let change = Change {
            status: Some(Status::NeedsYou),
            note: Some("spawn 1 (pending_review)".into()),
            ..Default::default()
        };
        if person {
            person_update(list, task.id, task.revision, change, 11).unwrap();
        } else {
            agent_update(
                list,
                task.id,
                task.revision,
                change,
                WorkerView::default(),
                11,
            )
            .unwrap();
        }
        task.id
    };
    let mut list = TaskList::new();
    let (agent, person) = (ask(&mut list, false), ask(&mut list, true));
    assert_eq!(
        after_restart(&mut list, &[], true, 20),
        0,
        "its coordinator is bound"
    );
    assert_eq!(after_restart(&mut list, &[], false, 20), 1);
    let task = list.task(agent).cloned().unwrap();
    assert_eq!(
        (task.status, task.note.as_str()),
        (Status::Waiting, "spawn 1 (pending_review)")
    );
    assert_eq!(list.task(person).unwrap().status, Status::NeedsYou);

    // A resumed coordinator and the person can both move it on.
    let to = |status| Change {
        status: Some(status),
        ..Default::default()
    };
    let mut resumed = list.clone();
    for status in [Status::InProgress, Status::Done] {
        let revision = resumed.task(agent).unwrap().revision;
        let moved = agent_update(
            &mut resumed,
            agent,
            revision,
            to(status),
            WorkerView::default(),
            30,
        )
        .unwrap();
        assert_eq!(moved.task.status, status);
    }
    let closed = person_update(&mut list, agent, task.revision, to(Status::Canceled), 30).unwrap();
    assert_eq!(closed.task.status, Status::Canceled);
}

#[test]
fn only_a_missing_file_is_empty_and_an_unreadable_file_is_not_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.json");
    let list = load(&missing).unwrap();
    assert!(list.tasks.is_empty());
    assert!(list.forgotten.is_empty());
    assert!(!dir.path().join("missing.json.bad").exists());

    let path = dir.path().join("tasklist-dir.json");
    std::fs::create_dir(&path).unwrap();
    assert_eq!(load(&path), Err(Unreadable));
    assert!(path.is_dir(), "nothing is renamed on a read error");
    assert!(!dir.path().join("tasklist-dir.json.bad").exists());
}

#[test]
fn done_means_survives_review_progress_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.json");
    let mut list = TaskList::new();
    let criteria = "🍏".repeat(240);
    let t = create_with_criteria(&mut list, "Export", "", &criteria, 1).unwrap();
    assert_eq!(t.revision, 1);
    let edit = Change {
        done_means: Some("CSV round trip".into()),
        ..Default::default()
    };
    assert!(agent_update(&mut list, t.id, 0, edit.clone(), WorkerView::default(), 2).is_err());
    assert_eq!(list.tasks[0], t);
    agent_update(&mut list, t.id, 1, edit, WorkerView::default(), 2).unwrap();
    for event in [
        WorkerEvent::Started { run: "w".into() },
        WorkerEvent::Progress { run: "w".into() },
        WorkerEvent::ReportedDone { run: "w".into() },
    ] {
        worker_event(&mut list, t.id, event, true, 3).unwrap();
    }
    assert_eq!(list.tasks[0].status, Status::Waiting);
    std::fs::write(&path, serde_json::to_vec(&list).unwrap()).unwrap();
    let mut list = load(&path).unwrap();
    after_restart(&mut list, &[], true, 4);
    assert_eq!(list.tasks[0].done_means.as_deref(), Some("CSV round trip"));
    let revision = list.tasks[0].revision;
    let clear = Change {
        done_means: Some(String::new()),
        ..Default::default()
    };
    person_update(&mut list, t.id, revision, clear, 5).unwrap();
    assert!(list.tasks[0].done_means.is_none());
}

#[test]
fn old_file_at_byte_limit_loads_and_oversize_changes_are_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.json");
    let mut list = TaskList::new();
    create(&mut list, "A", "", 1).unwrap();
    list.forgotten.push(String::new());
    let bytes = serde_json::to_vec(&list).unwrap();
    assert!(!String::from_utf8(bytes.clone())
        .unwrap()
        .contains("doneMeans"));
    list.forgotten[0] = "x".repeat(MAX_BYTES - bytes.len());
    let bytes = serde_json::to_vec(&list).unwrap();
    assert_eq!(bytes.len(), MAX_BYTES);
    std::fs::write(&path, bytes).unwrap();
    let mut loaded = load(&path).unwrap();
    assert_eq!(loaded, list);
    let edit = Change {
        done_means: Some("🍏".repeat(240)),
        ..Default::default()
    };
    assert!(person_update(&mut loaded, 1, 1, edit, 2).is_err());
    assert!(create_with_criteria(&mut loaded, "B", "", "x", 3).is_err());
    assert_eq!(loaded, list);
}

#[test]
fn an_agent_adds_links_that_stay_bounded_and_move_no_retention() {
    let mut list = TaskList::new();
    let id = create(&mut list, "Task", "", 1).unwrap().id;
    let mut add = |links: &[&str]| {
        let revision = list.task(id).unwrap().revision;
        let change = Change {
            links: links.iter().map(|link| (*link).to_owned()).collect(),
            ..Change::default()
        };
        agent_update(&mut list, id, revision, change, WorkerView::default(), 2)
            .map(|update| (update.changed, update.task.links))
    };
    assert_eq!(
        add(&["983618b", "#12"]).unwrap(),
        (true, vec!["983618b".into(), "#12".into()])
    );
    // The same commit with its whole address takes the place of the short hash.
    let whole = "https://github.com/o/r/commit/983618b0c1";
    assert_eq!(add(&[whole]).unwrap().1, [whole, "#12"]);
    assert!(!add(&["983618b", "#12"]).unwrap().0);
    for bad in [
        "https://example.com",
        "983618b on main",
        "javascript:alert(1)",
    ] {
        assert_eq!(add(&["#13", bad]).unwrap_err().code, "invalid_input");
    }
    let many: Vec<String> = (100..109).map(|n| format!("#{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let links = add(&many).unwrap().1;
    assert_eq!(
        (links.len(), links[0].as_str(), links[9].as_str()),
        (10, "#12", "#108")
    );

    let before = list.task(id).unwrap().clone();
    assert!(found_commits(&mut list, id, "work", &["1234567".into()], 9));
    let after = list.task(id).unwrap();
    assert_eq!(after.branch.as_deref(), Some("work"));
    assert_eq!(
        (after.revision, after.updated_at),
        (before.revision, before.updated_at)
    );
}

#[test]
fn a_refused_start_tail_does_not_become_the_current_worker_or_block_its_report() {
    let mut list = TaskList::new();
    let id = create(&mut list, "REST handoff", "", 1).unwrap().id;
    let real = "run-real".to_owned();
    worker_event(
        &mut list,
        id,
        WorkerEvent::Started { run: real.clone() },
        true,
        2,
    )
    .unwrap();
    // Automatic replacements are refused while the real worker is busy; the
    // old build linked each refusal as the newest run.
    for (at, failed) in [(3u64, "run-fail-1"), (4, "run-fail-2")] {
        link_failed(
            &mut list,
            id,
            failed,
            "Another worker of this task is still open and has not reported done.",
            false,
            true,
            at,
        )
        .unwrap();
    }
    let task = list.task(id).unwrap();
    assert_eq!(task.runs.last().map(String::as_str), Some("run-fail-2"));
    assert_eq!(task.current_run().map(String::as_str), Some("run-real"));
    assert!(task.is_failed_start_run("run-fail-1"));
    assert!(task.is_failed_start_run("run-fail-2"));
    assert!(!task.is_failed_start_run("run-real"));

    // The idle real worker speaks up and reports later; the phantom tail must
    // not gate its progress or its report.
    worker_event(
        &mut list,
        id,
        WorkerEvent::Progress { run: real.clone() },
        true,
        5,
    )
    .unwrap();
    worker_event(
        &mut list,
        id,
        WorkerEvent::ReportedDone { run: real.clone() },
        true,
        6,
    )
    .unwrap();
    let task = list.task(id).unwrap();
    assert_eq!(task.reported_run.as_deref(), Some("run-real"));
    assert!(
        task.reported(),
        "reported() follows the real run, not the phantom"
    );
    assert_eq!(task.note, REVIEW_NOTE);
}

#[test]
fn when_every_run_was_refused_the_newest_id_still_names_the_failure() {
    let mut list = TaskList::new();
    let id = create(&mut list, "Never starts", "", 1).unwrap().id;
    for (at, failed) in [(2u64, "fail-1"), (3, "fail-2")] {
        link_failed(&mut list, id, failed, "CLI unavailable", false, true, at).unwrap();
    }
    let task = list.task(id).unwrap();
    assert_eq!(task.current_run().map(String::as_str), Some("fail-2"));
    assert!(task.is_failed_start_run("fail-2"));
}

#[test]
fn a_real_run_with_a_report_or_outcome_is_never_a_failed_start() {
    let mut list = TaskList::new();
    let id = create(&mut list, "REST handoff", "", 1).unwrap().id;
    let real = "run-real".to_owned();
    worker_event(
        &mut list,
        id,
        WorkerEvent::Started { run: real.clone() },
        true,
        2,
    )
    .unwrap();
    report(
        &mut list,
        &real,
        "studio-rest",
        Some(("done", "REST API configured")),
        3,
    );
    link_failed(
        &mut list,
        id,
        "run-fail",
        "worker_still_running",
        false,
        true,
        4,
    )
    .unwrap();
    let task = list.task(id).unwrap();
    assert!(!task.is_failed_start_run("run-real"));
    assert!(task.is_failed_start_run("run-fail"));
    assert_eq!(task.current_run().map(String::as_str), Some("run-real"));

    // Even if a later build attached a failed outcome to the real start entry,
    // its Report entry proves it actually ran, so it stays the current run.
    let task = list.tasks.iter_mut().find(|t| t.id == id).unwrap();
    task.history
        .iter_mut()
        .filter(|e| e.kind == EntryKind::Worker && e.run.as_deref() == Some("run-real"))
        .for_each(|e| e.outcome = Some("failed".to_owned()));
    assert!(!task.is_failed_start_run("run-real"));
    assert_eq!(task.current_run().map(String::as_str), Some("run-real"));
}

use super::*;
use serde_json::json;

fn lines(task: &Task) -> Vec<String> {
    let line = |entry: &Entry| {
        let status = entry.status.map(Status::as_str);
        let parts = [
            serde_json::to_value(entry.by)
                .unwrap()
                .as_str()
                .map(str::to_owned),
            serde_json::to_value(entry.kind)
                .unwrap()
                .as_str()
                .map(str::to_owned),
            status.map(str::to_owned),
            entry.outcome.clone(),
            entry.worker.clone(),
            Some(entry.text.clone()).filter(|text| !text.is_empty()),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
    };
    task.history.iter().map(line).collect()
}

fn agent(list: &mut TaskList, change: Change, now: u64) {
    let revision = list.tasks[0].revision;
    agent_update(list, 1, revision, change, WorkerView::default(), now).unwrap();
}

#[test]
fn a_task_tells_its_whole_way_from_start_to_closing() {
    let mut list = TaskList::new();
    create(&mut list, "Export", "Monthly", 1).unwrap();
    let started = WorkerEvent::Started { run: "r1".into() };
    worker_event(&mut list, 1, started, true, 2).unwrap();
    report(&mut list, "r1", "oak", None, 3);
    report(
        &mut list,
        "r1",
        "oak",
        Some(("done", "CSV works\nPDF too")),
        4,
    );
    let done = WorkerEvent::ReportedDone { run: "r1".into() };
    worker_event(&mut list, 1, done, true, 4).unwrap();
    let args =
        json!({"task":1,"context":"Both work","question":"Which one?","choices":["CSV","PDF"]});
    let asked = ask_owner(&mut list, &args, WorkerView::default(), 5).unwrap();
    answer(&mut list, 1, asked.revision, "CSV", false, 6).unwrap();
    let mut close = Change {
        status: Some(Status::Done),
        note: Some("CSV ships. Tests pass.".into()),
        links: vec!["1234567".into()],
        ..Change::default()
    };
    close.coordinator(&list.tasks[0], &json!({})).unwrap();
    agent(&mut list, close, 7);
    let task = &list.tasks[0];
    assert_eq!(
        lines(task),
        [
            "agent created Monthly",
            "tyller worker oak",
            "tyller report done oak CSV works\nPDF too",
            "agent question Which one?",
            "person answer CSV",
            "agent links 1234567",
            "agent status done checked CSV ships. Tests pass.",
        ]
    );
    assert_eq!(task.activity(), 7);
    let saved: TaskList = serde_json::from_slice(&encode_list(&list).unwrap()).unwrap();
    assert_eq!(saved, list);
}

#[test]
fn a_repeated_event_and_a_refused_change_add_nothing() {
    let mut list = TaskList::new();
    create(&mut list, "Export", "", 1).unwrap();
    let start = || WorkerEvent::Started { run: "r1".into() };
    worker_event(&mut list, 1, start(), true, 2).unwrap();
    let before = list.tasks[0].history.clone();
    worker_event(&mut list, 1, start(), true, 3).unwrap();
    assert!(person_update(&mut list, 1, 1, Change::default(), 4).is_err());
    let same = Change {
        note: Some(String::new()),
        ..Change::default()
    };
    agent(&mut list, same, 5);
    assert_eq!(list.tasks[0].history, before);
}

#[test]
fn a_failure_without_a_report_and_a_lost_worker_are_told() {
    let mut list = TaskList::new();
    create(&mut list, "Export", "", 1).unwrap();
    let start = |run: &str| WorkerEvent::Started { run: run.into() };
    worker_event(&mut list, 1, start("r1"), true, 2).unwrap();
    after_restart(&mut list, &[], false, 3);
    worker_event(&mut list, 1, start("r2"), true, 4).unwrap();
    let failed = WorkerEvent::Failed {
        run: "r2".into(),
        reason: Some("No disk".into()),
    };
    worker_event(&mut list, 1, failed, true, 5).unwrap();
    let told = lines(&list.tasks[0]);
    assert!(told[2].starts_with("tyller question"), "{told:?}");
    assert_eq!(told[4], "tyller status waiting No disk");
}

#[test]
fn a_task_from_before_histories_starts_with_what_comes_next() {
    let mut list = TaskList::new();
    create(&mut list, "Export", "", 1).unwrap();
    list.tasks[0].history.clear();
    let note = Change {
        note: Some("Half done".into()),
        ..Change::default()
    };
    agent(&mut list, note, 2);
    assert_eq!(lines(&list.tasks[0]), ["agent note Half done"]);
}

#[test]
fn a_long_history_keeps_its_newest_entries_whole_within_its_limits() {
    let mut list = TaskList::new();
    create(&mut list, "Export", "", 1).unwrap();
    let long = "\u{1f34f}".repeat(MAX_NOTE - 5);
    for i in 0..200 {
        let note = Change {
            note: Some(format!("{i:03}{long}")),
            ..Change::default()
        };
        agent(&mut list, note, 2 + i);
    }
    let task = &list.tasks[0];
    let size = serde_json::to_vec(&task.history).unwrap().len();
    assert!(size <= MAX_HISTORY + 2 && size > MAX_HISTORY / 2, "{size}");
    assert!(task.history.len() <= MAX_ENTRIES);
    assert_eq!(task.history.last().unwrap().text, task.note);
    assert_eq!(task.activity(), 201);
    let ids: Vec<u32> = task.history.iter().map(|entry| entry.id).collect();
    assert!(ids.windows(2).all(|pair| pair[0] + 1 == pair[1]));
    assert_ne!(task.history[0].kind, EntryKind::Created);
}

#[test]
fn full_histories_fit_the_file() {
    const { assert!((MAX_OPEN + MAX_CLOSED) * MAX_HISTORY <= MAX_BYTES / 2) };
}

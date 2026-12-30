use super::*;
use crate::modules::workspace_state::coordinator_bot::TaskAnswer;
use serde_json::json;
use std::fs;

fn group() -> Value {
    json!({"context":"Export","question":"How should we export?","questions":[
        {"id":"format","question":"Format?","choices":["CSV","PDF"],"recommended":"CSV"},
        {"id":"name","question":"File name?","allowText":true},
        {"id":"check","question":"Verify?","multiple":true,"allowText":true,"choices":["Rows","Totals"]}
    ]})
}

fn new_list() -> TaskList {
    let mut list = TaskList::new();
    ask_owner(&mut list, &group(), Default::default(), 1).unwrap();
    list
}

fn part(id: &str, revision: u64, labels: &[&str], text: Option<&str>) -> TaskAnswer {
    serde_json::from_value(json!({"task":1,"revision":revision,"text":"","close":false,
        "part":{"id":id,"revision":revision,"selected":labels,"text":text}}))
    .unwrap()
}
fn left(list: &TaskList) -> usize {
    list.task(1).unwrap().decision.as_ref().unwrap().remaining()
}

#[test]
fn rejects_stale_or_mixed_inputs_before_any_write() {
    let mut list = new_list();
    let before = list.clone();
    let valid = part("format", 2, &["PDF"], None);
    let invalid = [
        part("format", 2, &["PDF", "CSV"], None),
        part("format", 2, &[], Some("CSV")),
        part("format", 2, &["bad"], None),
        part("none", 2, &["CSV"], None),
        part("name", 2, &[], Some("  ")),
        part("name", 2, &[], Some(&"é".repeat(1025))),
        part("check", 2, &["Rows", "Rows"], None),
        part("check", 2, &["Totals"], Some("note")),
        part("check", 2, &[], None),
        part("check", 1, &["Rows"], None),
        TaskAnswer {
            close: true,
            ..valid.clone()
        },
        TaskAnswer {
            approve_plan_revision: Some(2),
            ..valid.clone()
        },
        TaskAnswer {
            images: vec!["x".into()],
            ..valid.clone()
        },
        TaskAnswer {
            revision: 3,
            ..valid.clone()
        },
        TaskAnswer {
            text: "CSV".into(),
            ..valid.clone()
        },
        TaskAnswer {
            choice_revision: Some(1),
            ..valid
        },
    ];
    for ask in invalid {
        assert!(respond(&mut list, &ask, 2).is_err(), "{ask:?}");
    }
    assert!(answer(&mut list, 1, 2, "Yes", false, 2)
        .unwrap_err()
        .contains("latest version"));
    assert_eq!(list, before);
}

#[test]
fn revised_questions_keep_only_identical_rows_and_cannot_finish_by_omission() {
    let mut list = new_list();
    let a = part("format", 2, &["CSV"], None);
    respond(&mut list, &a, 2).unwrap();
    let mut args = group();
    args["task"] = 1.into();
    args["questions"][1]["detail"] = "Without extension".into();
    args["questions"].as_array_mut().unwrap().reverse();
    let saved = ask_owner(&mut list, &args, Default::default(), 3).unwrap();
    assert_eq!(left(&list), 2);
    assert!(respond(&mut list, &a, 4).is_err());
    assert!(respond(&mut list, &part("name", 2, &[], Some("Old")), 4).is_err());
    respond(&mut list, &part("check", 2, &["Rows", "Totals"], None), 5).unwrap();
    let mut omitted = args.clone();
    omitted["questions"].as_array_mut().unwrap().remove(1);
    assert!(ask_owner(&mut list, &omitted, Default::default(), 5).is_err());
    assert!(ask_owner(
        &mut list,
        &json!({"task":1,"question":"Replace?","context":"Export"}),
        Default::default(),
        5
    )
    .is_err());
    assert_eq!(left(&list), 1);
    let row = respond(
        &mut list,
        &part("name", saved.revision, &[], Some("New")),
        6,
    )
    .unwrap();
    assert_eq!(row.status, Status::InProgress);
    let input = row.decision.unwrap().answer_text().unwrap();
    assert!(
        input.contains("New")
            && input.contains("CSV")
            && input.contains("Totals")
            && !input.contains("Old")
    );
    assert_eq!(
        row.history
            .iter()
            .filter(|e| e.kind == EntryKind::Answer)
            .count(),
        3
    );
}

#[test]
fn cancellation_and_reopening_never_reuse_a_row() {
    let mut list = new_list();
    let stale = part("name", 2, &[], Some("Hi"));
    let change = |status| Change {
        status: Some(status),
        ..Default::default()
    };
    assert!(change(Status::Done)
        .coordinator(list.task(1).unwrap(), &Value::Null)
        .is_err());
    let closed = person_update(&mut list, 1, 2, change(Status::Canceled), 2)
        .unwrap()
        .task;
    let mut args = group();
    args["task"] = 1.into();
    assert!(ask_owner(&mut list, &args, Default::default(), 2).is_err());
    assert!(respond(&mut list, &stale, 2).is_err());
    person_update(&mut list, 1, closed.revision, change(Status::InProgress), 3).unwrap();
    ask_owner(&mut list, &args, Default::default(), 4).unwrap();
    assert!(respond(&mut list, &stale, 5).is_err());
    assert_eq!(left(&list), 3);
}

#[test]
fn disk_restart_retains_partial_answers_and_damaged_group_returns_an_error() {
    let mut list = new_list();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.json");
    let answer = part("check", 2, &[], Some(&"é".repeat(1024)));
    respond(&mut list, &answer, 2).unwrap();
    fs::write(&path, encode_list(&list).unwrap()).unwrap();
    let mut read = load(&path).unwrap();
    after_restart(&mut read, &[], false, 3);
    assert_eq!(left(&read), 2);
    assert!(respond(&mut read, &answer, 4).is_err());
    for bad in [json!("bad"), json!(0)] {
        let mut saved = serde_json::to_value(&read).unwrap();
        saved["tasks"][0]["decision"]["questions"][1]["revision"] = bad;
        let bytes = serde_json::to_vec(&saved).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(load(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn legacy_single_question_round_trips_and_image_answer_links_only_its_request() {
    let mut list = TaskList::new();
    let task = ask_owner(
        &mut list,
        &json!({"context":"Export","question":"File name?"}),
        Default::default(),
        1,
    )
    .unwrap();
    let bytes = encode_list(&list).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("questions"));
    let mut list: TaskList = serde_json::from_slice(&bytes).unwrap();
    assert!(respond(&mut list, &part("name", 2, &[], Some("Name")), 2).is_err());
    let ask = TaskAnswer {
        task: task.id,
        revision: task.revision,
        text: "Sample".into(),
        images: vec!["fixture".into()],
        ..Default::default()
    };
    let done = respond(&mut list, &ask, 3).unwrap();
    let answer = done
        .history
        .iter()
        .find(|e| e.kind == EntryKind::Answer)
        .unwrap();
    assert_eq!(
        (answer.key.as_deref(), answer.images),
        (Some("answer/1/2"), Some(1))
    );
    assert!(!String::from_utf8_lossy(&encode_list(&list).unwrap()).contains("fixture"));
}

#[test]
fn manual_changes_invalidate_the_old_context_and_agents_cannot_bypass_a_pending_group() {
    let mut list = new_list();
    let old = part("format", 2, &["CSV"], None);
    let done = Change {
        status: Some(Status::Done),
        ..Default::default()
    };
    assert!(agent_update(&mut list, 1, 2, done, Default::default(), 2).is_err());
    let changed = Change {
        note: Some("A different export".into()),
        ..Default::default()
    };
    person_update(&mut list, 1, 2, changed, 3).unwrap();
    assert!(respond(&mut list, &old, 4).is_err());
    respond(&mut list, &part("format", 3, &["CSV"], None), 5).unwrap();
    assert_eq!(left(&list), 2);
}

#[test]
fn a_group_cannot_take_over_explicit_plan_approval() {
    let mut list = TaskList::new();
    let old = create(&mut list, "Export", "Criteria", 1).unwrap();
    let mut flow=flow::merge(&old,&json!({"kind":"feature","plan":{"goal":"Deliver","verify":"Check","parts":[{"work":"Test","worker":"oak","files":"tests"}]}})).unwrap().unwrap();
    let change = Change {
        status: Some(Status::NeedsYou),
        ask: flow.ask_for_plan(2),
        flow: Some(flow),
        ..Default::default()
    };
    agent_update(&mut list, 1, 1, change, Default::default(), 2).unwrap();
    let mut args = group();
    args["task"] = 1.into();
    assert!(ask_owner(&mut list, &args, Default::default(), 3).is_err());
    assert!(respond(&mut list, &part("format", 2, &["CSV"], None), 3).is_err());
    assert_eq!(
        approve_plan(&mut list, 1, 2, 4)
            .unwrap()
            .flow
            .unwrap()
            .plan
            .unwrap()
            .approved,
        Some(true)
    );
}

#[test]
fn previous_reader_can_open_the_list_and_legacy_answers_never_flatten_it_on_the_new_host() {
    #[derive(Deserialize)]
    struct Previous {
        revision: u64,
        question: String,
        choices: Vec<String>,
        recommended: Option<String>,
        confirm: bool,
        answer: Option<String>,
        #[serde(default)]
        closed: bool,
        next: Option<u32>,
    }
    let mut list = new_list();
    respond(&mut list, &part("format", 2, &["PDF"], None), 2).unwrap();
    let bytes = encode_list(&list).unwrap();
    let legacy: Value = serde_json::from_slice(&bytes).unwrap();
    let old: Previous = serde_json::from_value(legacy["tasks"][0]["decision"].clone()).unwrap();
    assert_eq!(old.revision, 2);
    assert_eq!(old.question, "How should we export?");
    assert!(old.choices.is_empty() && old.recommended.is_none() && old.answer.is_none());
    assert!(!old.confirm && !old.closed && old.next.is_none());
    assert!(answer(&mut list, 1, 3, "Just CSV", false, 3).is_err());
    assert_eq!(encode_list(&list).unwrap(), bytes);
    assert_eq!(left(&list), 2);
}

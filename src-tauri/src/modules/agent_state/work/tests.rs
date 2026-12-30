use super::*;
use serde_json::{json, Value};
use tyller_state::agents::policy::{
    work::{WorkItem, WorkQuestion},
    NotificationDelivery,
};

const CLOCK: WorkClock = WorkClock { now: 20, since: 1 };

fn key(space: &str, task: u32) -> Value {
    json!({"spaceId":space,"activationEpoch":3,"task":task,"revision":5,"questionRevision":4})
}

fn view(decisions: Value) -> Value {
    let mut work = json!({"spaceId":"a","tasks":true,"chat":false});
    if !decisions.is_null() {
        work["decisions"] = decisions;
    }
    work
}

fn window(registry: &mut Registry, name: &str, focused: bool, work: Value) {
    let focus = serde_json::from_value(json!({
        "windowFocused":focused,"visibleLeaves":[],"focusedLeaf":null,"work":work
    }))
    .unwrap();
    registry.windows.insert(
        name.into(),
        Owner {
            focus: Some(focus),
            ..Default::default()
        },
    );
}

fn snapshot(space: &str, tasks: &[u32]) -> WorkRead {
    let items = tasks
        .iter()
        .map(|&task| WorkItem {
            sign: "Needs your answer:4:run".into(),
            weak: false,
            notice: WorkNotice {
                chat_id: None,
                id: WorkNotice::key(space, Some(task)),
                space_id: space.into(),
                space_name: space.into(),
                activation_epoch: 3,
                task: Some(task),
                revision: 5,
                title: "Export".into(),
                note: String::new(),
                label: "Needs your answer".into(),
                kind: NotificationKind::Attention,
                group: NotificationGroup::Needs,
                agent: None,
                provider: None,
                leaf_id: None,
                at: 10,
                read: false,
                restored_question_revision: None,
                question: Some(WorkQuestion {
                    remaining: None,
                    approval: None,
                    created_at: Some(1),
                    revision: 4,
                    question: "Which?".into(),
                    choices: vec![],
                    recommended: None,
                    confirm: false,
                    next: None,
                }),
            },
        })
        .collect();
    WorkRead {
        space: space.into(),
        part: WorkPart::Tasks,
        items,
        panes: Default::default(),
    }
}

fn read(r: &mut Registry, snapshot: WorkRead) -> Vec<WorkNotice> {
    take(r, vec![snapshot], true, &CLOCK).1
}

#[test]
fn decision_focus_only_silences_the_exact_rows_across_spaces() {
    let contract: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/src/features/orchestration/tests/fixtures/work.json"
    )))
    .unwrap();
    for focus in [
        view(json!([key("a", 1), key("b", 2)])),
        contract["focus"].clone(),
    ] {
        let mut r = Registry::default();
        window(&mut r, "main", true, focus);
        for (space, other) in [("a", 2), ("b", 1)] {
            let news = read(&mut r, snapshot(space, &[1, 2]));
            assert_eq!(news.len(), 1);
            assert_eq!(news[0].task, Some(other));
            let (_, effect) = r.announce(&news, NotificationSettings::default()).unwrap();
            assert_eq!(effect.delivery, NotificationDelivery::Toast);
            assert!(effect.sound);
            let bell = r.notifications.as_ref().unwrap();
            for row in bell.work().iter().filter(|row| row.space_id == space) {
                assert_eq!(row.read, row.task != Some(other));
            }
            assert!(read(&mut r, snapshot(space, &[1, 2])).is_empty());
        }
    }
}

#[test]
fn decision_focus_does_not_infer_a_decision_from_the_space() {
    for visible in [Value::Null, json!([]), json!([key("b", 1)])] {
        let mut r = Registry::default();
        window(&mut r, "main", true, view(visible));
        assert_eq!(read(&mut r, snapshot("a", &[1])).len(), 1);
    }
}

#[test]
fn decision_focus_revised_or_reactivated_rows_are_new_even_with_the_same_label() {
    for field in ["revision", "question", "activation"] {
        let mut r = Registry::default();
        window(&mut r, "main", true, view(json!([key("a", 1)])));
        assert!(read(&mut r, snapshot("a", &[1])).is_empty());
        let mut next = snapshot("a", &[1]);
        let row = &mut next.items[0].notice;
        match field {
            "revision" => row.revision += 1,
            "question" => row.question.as_mut().unwrap().revision += 1,
            _ => row.activation_epoch += 1,
        }
        assert_eq!(read(&mut r, next).len(), 1, "{field}");
    }
}

#[test]
fn decision_focus_after_delivery_marks_only_visible_requests_and_does_not_dismiss_them() {
    let mut r = Registry::default();
    let mut rows = snapshot("a", &[1, 2, 3]);
    rows.items[1].notice.set(NotificationKind::Error, "Failed");
    rows.items[2].notice.leaf_id = Some(5);
    assert_eq!(read(&mut r, rows).len(), 3);
    assert_eq!(read(&mut r, snapshot("b", &[1])).len(), 1);
    let visible = view(json!([key("a", 1), key("a", 3)]));
    let bell = r.notifications.as_mut().unwrap();
    let view: WorkFocus = serde_json::from_value(visible).unwrap();
    assert!(saw(bell, &view));
    assert!(!saw(bell, &view));
    assert_eq!(bell.work().len(), 4);
    for row in bell.work() {
        assert_eq!(row.read, row.space_id == "a" && row.task == Some(1));
    }
}

#[test]
fn decision_focus_lost_or_remote_does_not_hide_native_delivery() {
    let mut r = Registry::default();
    let visible = view(json!([key("a", 1)]));
    window(&mut r, "main", false, visible.clone());
    window(&mut r, "remote-1", true, visible);
    let news = read(&mut r, snapshot("a", &[1]));
    assert_eq!(news.len(), 1);
    let (label, effect) = r.announce(&news, NotificationSettings::default()).unwrap();
    assert_eq!(
        (label.as_str(), effect.delivery),
        ("main", NotificationDelivery::Native)
    );
    assert!(effect.sound);
    let quiet = NotificationSettings {
        sound: false,
        enabled: true,
    };
    assert!(!r.announce(&news, quiet).unwrap().1.sound);
    assert!(take(&mut r, vec![snapshot("a", &[2])], false, &CLOCK)
        .1
        .is_empty());
    assert!(r.notifications.as_ref().unwrap().work().is_empty());
}

#[test]
fn decision_focus_after_a_remote_answer_clears_only_the_answered_row() {
    let mut r = Registry::default();
    window(&mut r, "main", true, view(json!([key("a", 1)])));
    let news = read(&mut r, snapshot("a", &[1, 2]));
    assert_eq!(news[0].task, Some(2));
    assert!(read(&mut r, snapshot("a", &[2])).is_empty());
    let rows = r.notifications.as_ref().unwrap().work();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].task, Some(2));
    assert!(!rows[0].read);
    let mut next = snapshot("a", &[1, 2]);
    next.items[0].notice.question.as_mut().unwrap().revision += 1;
    let news = read(&mut r, next);
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].task, Some(1));
}

#[test]
fn decision_focus_without_question_identity_only_covers_a_request_without_a_question() {
    let mut r = Registry::default();
    let mut request = key("a", 1);
    request.as_object_mut().unwrap().remove("questionRevision");
    window(&mut r, "main", true, view(json!([request])));
    let mut rows = snapshot("a", &[1]);
    rows.items[0].notice.question = None;
    assert!(read(&mut r, rows).is_empty());
    assert_eq!(read(&mut r, snapshot("a", &[1])).len(), 1);
}

#[test]
fn decision_focus_leaves_routine_results_quiet_and_keeps_the_chat_independent() {
    let mut r = Registry::default();
    window(&mut r, "main", true, view(json!([key("a", 1)])));
    for space in ["a", "b"] {
        let mut done = snapshot(space, &[1]);
        let row = &mut done.items[0].notice;
        row.question = None;
        row.set(NotificationKind::Finished, "Done");
        let news = read(&mut r, done);
        assert!(r.announce(&news, NotificationSettings::default()).is_none());
        assert_eq!(news.is_empty(), space == "a");
    }
    let mut chat = snapshot("a", &[1]);
    chat.part = WorkPart::Chat;
    let row = &mut chat.items[0].notice;
    row.question = None;
    row.task = None;
    row.id = WorkNotice::key("a", None);
    assert_eq!(read(&mut r, chat).len(), 1);
}

#[test]
fn busy_reads_keep_restored_rows_navigable_without_choices_until_the_task_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent-notifications.json");
    let mut r = Registry::default();
    let mut original = snapshot("a", &[1, 2]);
    original.items[0]
        .notice
        .question
        .as_mut()
        .unwrap()
        .created_at = None;
    read(&mut r, original);
    let bell = r.notifications.as_mut().unwrap();
    bell.mark_work_read(|row| row.task == Some(2));
    agent_notification::save(&path, bell).unwrap();
    for now in [21, 22] {
        r.notifications = Some(agent_notification::load(&path, now, &Default::default()).unwrap());
        assert!(apply_read(&mut r, "a", notices::Reads::Busy, true, &CLOCK).is_none());
        let restored = r.notifications.as_ref().unwrap();
        assert_eq!(restored.work().len(), 2);
        for row in restored.work() {
            assert_eq!(row.space_id, "a");
            assert_eq!(row.activation_epoch, 3);
            assert_eq!(row.question_revision(), Some(4));
            assert_eq!(row.read, row.task == Some(2));
            assert!(row.question.is_none());
        }
        agent_notification::save(&path, restored).unwrap();
    }
    let live = notices::Reads::Found(vec![snapshot("a", &[1])]);
    let (changed, news) = apply_read(&mut r, "a", live, true, &CLOCK).unwrap();
    assert!(changed && news.is_empty());
    let rows = r.notifications.as_ref().unwrap().work();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].task, Some(1));
    assert_eq!(rows[0].question.as_ref().unwrap().revision, 4);
    assert_eq!(rows[0].restored_question_revision, None);
    assert!(!rows[0].read);
}

#[test]
fn another_chat_or_earlier_snapshot_does_not_dismiss_unseen_results() {
    let mut r = Registry::default();
    let mut results = snapshot("a", &[1, 2]);
    results.part = WorkPart::Chat;
    for (item, id) in results.items.iter_mut().zip(["base", "side"]) {
        let row = &mut item.notice;
        row.task = None;
        row.question = None;
        row.chat_id = Some(id.into());
        row.id = format!("chat:a:{id}");
        row.set(NotificationKind::Finished, "Replied");
    }
    let again = WorkRead {
        space: "a".into(),
        part: WorkPart::Chat,
        items: results.items.clone(),
        panes: Default::default(),
    };
    read(&mut r, results);
    read(&mut r, snapshot("a", &[]));
    assert!(read(&mut r, again).is_empty());
    let bell = r.notifications.as_mut().unwrap();
    assert_eq!(bell.work().len(), 2);
    let view = |id: &str, epoch, revision| {
        serde_json::from_value(json!({"spaceId":"a","chat":true,"tasks":false,"visibleChat":{"id":id,"activationEpoch":epoch,"revision":revision}})).unwrap()
    };
    assert!(!saw(bell, &view("side", 2, 5)));
    assert!(!saw(bell, &view("base", 3, 4)));
    assert!(saw(bell, &view("side", 3, 5)));
    assert_eq!(bell.work().len(), 1);
    assert_eq!(bell.work()[0].chat_id.as_deref(), Some("base"));
    assert!(!bell.work()[0].read);
}

#[test]
fn delayed_automatic_reads_match_the_exact_result_inside_the_bell_lock() {
    for chat in [Some("side"), None] {
        let mut r = Registry::default();
        let mut work = snapshot("a", &[1]);
        work.part = WorkPart::Chat;
        let row = &mut work.items[0].notice;
        row.task = None;
        row.question = None;
        row.chat_id = chat.map(str::to_string);
        row.id = "chat:a".into();
        row.set(NotificationKind::Finished, "Replied");
        read(&mut r, work);
        let bell = r.notifications.as_mut().unwrap();
        let legacy = serde_json::from_value(json!({"kind":"dismiss","id":"chat:a"})).unwrap();
        let changed =
            super::super::bell::apply_action(bell, "old page", legacy, 21, |_| false, |_| true)
                .unwrap()
                .0;
        assert!(!changed);
        assert_eq!(bell.work().len(), 1);
        let mut see = |room: &str, epoch, rev, allowed| {
            let action = serde_json::from_value(json!({
                "kind":"seen-work", "id":"chat:a", "spaceId":"a", "activationEpoch":epoch,
                "task":null, "chatId":room, "revision":rev
            }))
            .unwrap();
            super::super::bell::apply_action(bell, "phone", action, 22, |_| false, |_| allowed)
                .unwrap()
                .0
        };
        let destination = chat.unwrap_or("base");
        assert!(!see("other", 3, 5, true));
        assert!(!see(destination, 2, 5, true));
        assert!(!see(destination, 3, 4, true));
        assert!(!see(destination, 3, 5, false));
        assert!(see(destination, 3, 5, true));
        assert!(!see(destination, 3, 5, true));
        assert!(bell.work().is_empty());
    }
}

#[test]
fn manual_click_matches_one_result_or_question_across_devices() {
    use super::super::{bell::apply_action, AgentAcknowledgement};
    assert!(serde_json::from_value::<AgentAcknowledgement>(
        json!({"kind":"dismiss-work","id":"chat:a"})
    )
    .is_err());
    for task in [false, true] {
        let mut registry = Registry::default();
        let mut item = snapshot("a", &[1]);
        let row = &mut item.items[0].notice;
        if !task {
            item.part = WorkPart::Chat;
            row.id = "chat:a".into();
            row.task = None;
            row.question = None;
            row.set(NotificationKind::Finished, "Replied");
        }
        row.chat_id = Some("side".into());
        row.revision = 26;
        let mut version = serde_json::to_value(&*row).unwrap();
        version["questionRevision"] = json!(row.question_revision());
        let id = row.id.clone();
        read(&mut registry, item);
        let bell = registry.notifications.as_mut().unwrap();
        let act = |bell: &mut NotificationState, version: &Value, allowed| {
            let a =
                serde_json::from_value(json!({"kind":"dismiss-work","id":id,"version":version}))
                    .unwrap();
            apply_action(bell, "phone", a, 30, |_| false, |_| allowed)
                .unwrap()
                .0
        };
        for (key, v) in [
            ("spaceId", json!("b")),
            ("activationEpoch", json!(4)),
            ("revision", json!(17)),
            ("task", json!(2)),
            ("chatId", json!("base")),
            ("kind", json!("error")),
            ("leafId", json!(7)),
            ("questionRevision", json!(9)),
        ] {
            let mut old = version.clone();
            old[key] = v;
            assert!(!act(bell, &old, true), "{key}");
        }
        assert!(!act(bell, &version, false));
        assert_eq!(bell.work().len(), 1);
        assert!(act(bell, &version, true));
        assert!(bell.work().is_empty());
    }
}

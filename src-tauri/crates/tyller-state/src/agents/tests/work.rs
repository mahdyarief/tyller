use super::super::NotificationIntent;
use super::*;
use crate::agents::WindowAgents;

const CLOCK: WorkClock = WorkClock {
    now: 1_000,
    since: 500,
};

fn notice(task: Option<u32>, kind: NotificationKind, label: &str, at: u64) -> WorkNotice {
    let mut row = WorkNotice {
        chat_id: None,
        id: WorkNotice::key("s", task),
        space_id: "s".into(),
        space_name: "Space".into(),
        activation_epoch: 1,
        task,
        revision: 1,
        title: "Fix the login".into(),
        note: String::new(),
        label: String::new(),
        kind,
        group: NotificationGroup::New,
        agent: None,
        provider: Some("claude".into()),
        restored_question_revision: None,
        question: None,
        leaf_id: None,
        at,
        read: false,
    };
    row.set(kind, label);
    row
}

fn item(task: u32, kind: NotificationKind, label: &str) -> WorkItem {
    WorkItem {
        sign: label.into(),
        weak: false,
        notice: notice(Some(task), kind, label, 900),
    }
}

fn read(items: Vec<WorkItem>) -> WorkRead {
    WorkRead {
        space: "s".into(),
        part: WorkPart::Tasks,
        items,
        panes: BTreeMap::new(),
    }
}

fn asks(task: u32) -> WorkItem {
    item(task, NotificationKind::Attention, "Needs your answer")
}

fn done(task: u32) -> WorkItem {
    item(task, NotificationKind::Finished, "Done")
}

fn tell(bell: &mut NotificationState, items: Vec<WorkItem>) -> Vec<String> {
    let (_, news) = bell.read_work(read(items), |_| false, true, &CLOCK);
    news.into_iter().map(|row| row.label).collect()
}

fn labels(bell: &NotificationState) -> Vec<&str> {
    bell.work().iter().map(|row| row.label.as_str()).collect()
}

fn alert(bell: &mut NotificationState, kind: NotificationKind) -> Option<NotificationEffect> {
    bell.route(
        NotificationIntent::terminal("claude", kind, Some(2), 7, None),
        NotificationFocus::default(),
        NotificationSettings::default(),
        1_000,
    )
}

fn with_worker(bell: &mut NotificationState, items: Vec<WorkItem>, open: bool) {
    let mut row = notice(Some(1), NotificationKind::Finished, "", 900);
    if open {
        row.group = NotificationGroup::Needs;
    }
    let mut next = read(items);
    next.panes.insert(7, row);
    bell.read_work(next, |_| false, true, &CLOCK);
}

#[test]
fn a_task_has_one_row_that_changes_in_place_and_tells_each_state_once() {
    let mut bell = NotificationState::default();
    assert_eq!(tell(&mut bell, vec![asks(1)]), ["Needs your answer"]);
    assert!(tell(&mut bell, vec![asks(1)]).is_empty());
    assert_eq!(tell(&mut bell, vec![done(1)]), ["Done"]);
    assert_eq!(labels(&bell), ["Done"]);
    // Answered elsewhere: works again, so nothing is left to say.
    tell(&mut bell, vec![asks(1), done(2)]);
    assert_eq!(labels(&bell), ["Needs your answer", "Done"]);
    tell(&mut bell, vec![done(2)]);
    assert_eq!(labels(&bell), ["Done"]);
    assert_eq!(tell(&mut bell, vec![asks(1)]), ["Needs your answer"]);
}

#[test]
fn a_dismissed_row_returns_only_with_a_new_state() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1)]);
    assert!(!bell.dismiss_work("task:s:1", |_| false));
    assert!(bell.dismiss_work("task:s:1", |_| true));
    assert!(tell(&mut bell, vec![asks(1)]).is_empty());
    assert!(bell.work().is_empty());
    assert_eq!(tell(&mut bell, vec![done(1)]), ["Done"]);
}

#[test]
fn what_finished_before_the_start_is_no_news_but_a_question_is_listed() {
    let mut bell = NotificationState::default();
    let old = |mut item: WorkItem| {
        item.notice.at = 100;
        item
    };
    assert!(tell(&mut bell, vec![old(asks(1)), old(done(2))]).is_empty());
    assert_eq!(labels(&bell), ["Needs your answer"]);
    assert!(bell.work()[0].read);
}

#[test]
fn the_view_on_screen_gets_no_news_and_settles_what_finished_there() {
    let mut bell = NotificationState::default();
    let (_, news) = bell.read_work(read(vec![asks(1), done(2)]), |_| true, true, &CLOCK);
    assert!(news.is_empty());
    assert_eq!(labels(&bell), ["Needs your answer"]);
    tell(&mut bell, vec![asks(1), done(3)]);
    assert!(!bell.saw_work("s", WorkPart::Chat, |_| true));
    assert!(bell.saw_work("s", WorkPart::Tasks, |_| true));
    assert_eq!(labels(&bell), ["Needs your answer"]);
}

#[test]
fn the_chat_and_the_tasks_do_not_clear_each_other() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1)]);
    let chat = WorkRead {
        part: WorkPart::Chat,
        items: vec![WorkItem {
            sign: "turn".into(),
            weak: false,
            notice: notice(None, NotificationKind::Finished, "Replied", 900),
        }],
        ..read(Vec::new())
    };
    let (_, news) = bell.read_work(chat, |_| false, true, &CLOCK);
    assert_eq!(news.len(), 1);
    assert_eq!(labels(&bell), ["Needs your answer", "Replied"]);
    assert!(tell(&mut bell, vec![asks(1)]).is_empty());
    assert_eq!(bell.work().len(), 2);
}

#[test]
fn an_alert_of_a_workers_terminal_folds_into_its_task() {
    let mut bell = NotificationState::default();
    with_worker(&mut bell, vec![], true);
    assert!(alert(&mut bell, NotificationKind::Finished).is_none());
    let effect = alert(&mut bell, NotificationKind::Attention).unwrap();
    assert_eq!(effect.notification.target.source, AgentSource::Work);
    assert_eq!(effect.notification.title, "Needs input · Space");
    assert_eq!(effect.notification.body.as_deref(), Some("Fix the login"));
    assert!(bell.history().is_empty());
    // A quiet worker says less than a terminal that asks.
    let mut quiet = item(1, NotificationKind::Attention, "Worker is quiet");
    quiet.weak = true;
    with_worker(&mut bell, vec![quiet], true);
    assert_eq!(labels(&bell), ["Needs input"]);
    with_worker(&mut bell, vec![], true);
    assert_eq!(labels(&bell), ["Needs input"]);
    assert!(bell.answered(7));
    assert!(bell.work().is_empty());

    alert(&mut bell, NotificationKind::Error).unwrap();
    with_worker(&mut bell, vec![], false);
    assert!(bell.work().is_empty(), "the task was closed");
}

#[test]
fn a_terminal_without_a_task_keeps_its_own_line() {
    let mut bell = NotificationState::default();
    assert!(alert(&mut bell, NotificationKind::Finished).is_some());
    assert_eq!(bell.history().len(), 1);
}

#[test]
fn a_restart_keeps_open_questions_and_drops_what_is_stale() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1), done(2)]);
    let saved = serde_json::to_string(&bell).unwrap();
    let mut same_day: NotificationState = serde_json::from_str(&saved).unwrap();
    same_day.restore(2_000, &BTreeMap::new());
    assert_eq!(labels(&same_day), ["Needs your answer", "Done"]);
    // The same states are not told again.
    assert!(tell(&mut same_day, vec![asks(1), done(2)]).is_empty());

    let mut later: NotificationState = serde_json::from_str(&saved).unwrap();
    later.restore(1_000 + STALE_MS, &BTreeMap::new());
    assert_eq!(labels(&later), ["Needs your answer"]);
    let mut read: NotificationState = serde_json::from_str(&saved).unwrap();
    read.mark_work_read(|_| true);
    read.restore(2_000, &BTreeMap::new());
    assert_eq!(labels(&read), ["Needs your answer"]);
}

#[test]
fn switched_off_or_forgotten_a_space_has_no_rows() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1)]);
    assert!(bell.mute_work(true));
    assert!(tell(&mut bell, vec![asks(1)]).is_empty());
    assert!(bell.work().is_empty() && bell.work_off());
    assert!(bell.mute_work(false));
    tell(&mut bell, vec![asks(1)]);
    let (changed, news) = bell.read_work(read(vec![asks(1)]), |_| false, false, &CLOCK);
    assert!(changed && news.is_empty() && bell.work().is_empty());
}

#[test]
fn the_badge_counts_what_needs_the_person_apart_from_what_finished() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1), done(2), done(3)]);
    let model = WindowAgents::default();
    let all = model.summary(&bell, None, |_| true, |_| true);
    assert_eq!((all.needs, all.badge), (1, 3));
    let none = model.summary(&bell, None, |_| true, |_| false);
    assert_eq!((none.needs, none.badge, none.work.len()), (0, 0, 0));
    bell.mark_work_read(|_| true);
    let read = model.summary(&bell, None, |_| true, |_| true);
    assert_eq!((read.needs, read.badge), (1, 1));
}

#[test]
fn a_skip_takes_finished_rows_and_can_be_undone() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1), done(2)]);
    assert!(!bell.skip_work("me", "t", 1_000, |_| false));
    assert!(bell.skip_work("me", "t", 1_000, |_| true));
    assert_eq!(labels(&bell), ["Needs your answer"]);
    assert!(!bell.undo("other", "t", 1_001, |_| true));
    assert!(bell.undo("me", "t", 1_001, |_| true));
    assert_eq!(labels(&bell), ["Needs your answer", "Done"]);
}

#[test]
fn upgrading_an_old_decision_sign_preserves_read_and_dismissed_rows() {
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![asks(1), asks(2), asks(3)]);
    bell.mark_work_read(|row| row.task == Some(1));
    assert!(bell.dismiss_work("task:s:2", |_| true));
    let mut saved = serde_json::to_value(bell).unwrap();
    for task in 1..=3 {
        saved["work_seen"]["s"][format!("task:s:{task}")] = asks(task).sign.into();
    }
    let mut restored: NotificationState = serde_json::from_value(saved).unwrap();
    let mut revised = asks(3);
    revised.notice.revision += 1;
    assert_eq!(
        tell(&mut restored, vec![asks(1), asks(2), revised]),
        ["Needs your answer"]
    );
    assert_eq!(restored.work().len(), 2);
    assert!(restored.work().iter().any(|r| r.task == Some(1) && r.read));
    assert!(restored.work().iter().any(|r| r.task == Some(3) && !r.read));
    let mut changed = asks(2);
    changed.notice.activation_epoch += 1;
    assert_eq!(tell(&mut restored, vec![changed]), ["Needs your answer"]);
}

#[test]
fn only_a_live_work_read_can_offer_the_plan() {
    let mut item = asks(1);
    item.notice.question = Some(
        serde_json::from_value(serde_json::json!({
            "revision":2,"question":"Start?","recommended":null,"choices":[],"confirm":false,
            "approval":{"goal":"Private plan","parts":[],"verify":"Open file","doneMeans":null}
        }))
        .unwrap(),
    );
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![item.clone()]);
    let saved = serde_json::to_string(&bell).unwrap();
    assert!(!saved.contains("Private plan"));
    let mut restored: NotificationState = serde_json::from_str(&saved).unwrap();
    assert!(restored.work()[0].question.is_none());
    assert!(tell(&mut restored, vec![item]).is_empty());
    assert_eq!(restored.work()[0].question, bell.work()[0].question);
}

#[test]
fn restored_questions_wait_for_a_task_read_without_replaying_the_alert() {
    for legacy in [true, false] {
        let mut item = asks(1);
        let mut question = serde_json::json!({
            "revision":2,"question":"Should the work start with this plan?",
            "choices":["Start with this plan","Change the plan"],"confirm":false
        });
        if !legacy {
            question["createdAt"] = 8.into();
        }
        item.notice.question = Some(serde_json::from_value(question).unwrap());
        let mut bell = NotificationState::default();
        tell(&mut bell, vec![item.clone()]);
        if legacy {
            bell.mark_work_read(|_| true);
        }
        let mut expected = serde_json::json!(bell.work()[0]);
        expected["question"] = serde_json::Value::Null;
        expected["restoredQuestionRevision"] = 2.into();
        let mut saved = serde_json::to_value(&bell).unwrap();
        if legacy {
            saved["work_seen"]["s"]["task:s:1"] = item.sign.clone().into();
        }
        for _ in 0..2 {
            bell = serde_json::from_value(saved).unwrap();
            bell.restore(2_000, &BTreeMap::new());
            // An unrelated chat read cannot grant permission to answer from history.
            let chat = WorkRead {
                part: WorkPart::Chat,
                ..read(vec![])
            };
            bell.read_work(chat, |_| false, true, &CLOCK);
            let model = WindowAgents::default();
            let view = model.summary(&bell, None, |_| true, |_| true);
            assert!(view.work[0].question.is_none());
            assert_eq!(serde_json::json!(view.work[0]), expected);
            assert!(model
                .summary(&bell, None, |_| true, |_| false)
                .work
                .is_empty());
            saved = serde_json::to_value(&bell).unwrap();
        }
        let q = item.notice.question.as_mut().unwrap();
        q.created_at = Some(8);
        if legacy {
            q.approval = Some(
                serde_json::from_value(serde_json::json!({
                    "goal":"Export","parts":[],"verify":"Open file","doneMeans":null
                }))
                .unwrap(),
            );
        }
        let (changed, news) = bell.read_work(read(vec![item.clone()]), |_| false, true, &CLOCK);
        assert!(changed && news.is_empty());
        assert_eq!(bell.work()[0].read, legacy);
        assert_eq!(bell.work()[0].question, item.notice.question);
        item.notice.question.as_mut().unwrap().revision += 1;
        assert_eq!(tell(&mut bell, vec![item.clone()]).len(), 1);
        assert!(tell(&mut bell, vec![item]).is_empty());
    }
}

#[test]
fn restored_plan_recovers_only_its_revision_from_the_previous_saved_stamp() {
    let mut item = asks(1);
    item.notice.question = Some(
        serde_json::from_value(serde_json::json!({
            "revision":2,"question":"Start?","choices":[],"confirm":false
        }))
        .unwrap(),
    );
    let mut bell = NotificationState::default();
    tell(&mut bell, vec![item.clone()]);
    let mut saved = serde_json::to_value(&bell).unwrap();
    // A previous release already omitted the plan from the persisted row.
    saved["work"][0]["question"] = serde_json::Value::Null;
    let mut restored: NotificationState = serde_json::from_value(saved).unwrap();
    restored.restore(2_000, &BTreeMap::new());
    assert_eq!(
        serde_json::json!(restored.work()[0])["restoredQuestionRevision"],
        2
    );
    assert!(restored.work()[0].question.is_none());
    assert!(tell(&mut restored, vec![item]).is_empty());
}

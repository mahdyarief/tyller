//! A promise to look again costs no turn and tells the owner once.
use super::*;

/// The Coordinator leaves the task waiting and promises to look at it again.
fn promised(minutes_ago: i64) -> (tempfile::TempDir, Context, Writer, Arc<Fake>, u64) {
    let (dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "question", true);
    pass(&mut w, &h);
    let due = (now() as i64 - minutes_ago * 60) as u64;
    let waits =
        json!({"task":5,"revision":1,"status":"waiting","remindAt":due,"remindWhy":"Check CI"});
    turn(
        &mut w,
        &c,
        Some(("task_update", waits)),
        TurnState::Completed,
    );
    assert!(w.hear_promises().unwrap());
    (dir, c, w, h, due)
}
fn lines(w: &Writer, start: &str) -> usize {
    let records = w.since(0).unwrap().into_iter();
    records
        .filter(
            |r| matches!(&r.item, ChatItem::Worker { summary, .. } if summary.starts_with(start)),
        )
        .count()
}
fn ask(due: u64) -> Reminding {
    Reminding {
        task: 5,
        revision: 1,
        due,
        reason: "Look at the pull request".into(),
    }
}

#[test]
fn a_promise_is_told_once_at_its_time_and_costs_nothing() {
    let (_dir, _c, mut w, h, due) = promised(-60);
    assert_eq!(pending(&w), 0, "waiting with a reminder settles the report");
    assert_eq!(w.wake.reminders.due(), Some(due));
    assert!(!w.hear_promises().unwrap(), "a receipt counts once");
    // Off, paused and without room for a turn: a reminder needs none of it.
    w.wake.follow.off = true;
    w.wake.paused = Some("Quota exhausted".into());
    w.wake.spent = vec![now(); 48];
    // A clock that was set back only makes it wait.
    assert!(!w.remind(&*h, due - 7200).unwrap());
    assert!(!w.remind(&*h, due - 1).unwrap());
    assert!(w.remind(&*h, due).unwrap());
    assert!(!w.remind(&*h, due + 1).unwrap());
    assert_eq!(lines(&w, "Reminder · Task #5 · Check CI"), 1);
    assert_eq!((w.wake.spent.len(), w.queue.len()), (48, 0));
    assert_eq!(w.wake.reminders.told().len(), 1);
    assert_eq!(w.wake.reminders.due(), None);
}

#[test]
fn one_that_passed_while_tyller_was_closed_is_told_once_after_the_start() {
    let (_dir, c, w, h, _) = promised(3 * 24 * 60);
    drop(w);
    let mut w = open(&c);
    assert!(!w.hear_promises().unwrap());
    assert!(w.remind(&*h, now()).unwrap());
    drop(w);
    let mut w = open(&c);
    assert!(!w.hear_promises().unwrap() && !w.remind(&*h, now()).unwrap());
    assert_eq!(lines(&w, "Reminder · Task #5"), 1);

    let (_dir, _c, mut w, h, due) = promised(-1);
    assert!(w.remind(&*h, due + 8 * 86400).unwrap());
    assert_eq!(lines(&w, "Reminder for task #5 expired"), 1);
    assert!(w.wake.reminders.told().is_empty(), "too old to interrupt");
}

#[test]
fn a_closed_task_or_a_cancelled_reminder_says_nothing() {
    let (_dir, _c, mut w, h, due) = promised(-1);
    h.tasks.lock().unwrap().clear();
    assert!(w.remind(&*h, due).unwrap());
    assert_eq!(lines(&w, "Reminder · "), 0);
    assert!(w.wake.reminders.status().is_empty());

    let (_dir, c, mut w, h, due) = promised(-1);
    w.set_reminder(&*h, &c, ask(0), now()).unwrap();
    assert!(!w.remind(&*h, due).unwrap());
    assert!(w.set_reminder(&*h, &c, ask(0), now()).is_err());

    for end in [json!({"remindAt":0}), json!({"status":"done"})] {
        let (_dir, c, mut w, h, due) = promised(-1);
        event(&mut w, &c, "question", false);
        pass(&mut w, &h);
        let mut result = json!({"task":5,"revision":2,"status":"waiting"});
        result
            .as_object_mut()
            .unwrap()
            .extend(end.as_object().unwrap().clone());
        turn(
            &mut w,
            &c,
            Some(("task_update", result)),
            TurnState::Completed,
        );
        assert!(w.hear_promises().unwrap());
        assert!(!w.remind(&*h, due).unwrap(), "{end}");
    }
}

#[test]
fn a_report_at_the_same_time_gets_its_review_and_no_second_reminder() {
    let (_dir, c, mut w, h, due) = promised(-1);
    event(&mut w, &c, "question", false);
    assert!(w.remind(&*h, due).unwrap());
    pass(&mut w, &h);
    pass(&mut w, &h);
    assert!(!w.remind(&*h, due + 1).unwrap());
    assert_eq!((w.queue.len(), lines(&w, "Reminder · Task #5")), (1, 1));
}

#[test]
fn unreadable_tasks_lose_no_reminder_and_only_who_may_assign_can_set_one() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let at = now();
    w.set_reminder(&*h, &c, ask(at + 3600), at).unwrap();
    assert!(w.wake.reminders.status()[0].by_owner);
    // The newer one takes the place of the older one.
    w.set_reminder(&*h, &c, ask(at + 60), at).unwrap();
    assert_eq!(w.wake.reminders.due(), Some(at + 60));
    for wrong in [
        ask(at),
        ask(at + 91 * 86400),
        Reminding {
            revision: 9,
            ..ask(at + 60)
        },
        Reminding {
            reason: " ".into(),
            ..ask(at + 60)
        },
    ] {
        assert!(w.set_reminder(&*h, &c, wrong, at).is_err());
    }
    let device = Principal::Device("phone".into(), 1).context(&w);
    h.revoked.store(true, SeqCst);
    assert_eq!(
        w.set_reminder(&*h, &device, ask(at + 60), at),
        Err(STALE.into())
    );
    let view = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    assert!(!permitted(&view, &ChatAction::Remind(ask(at + 60))));
}

//! A wait for something outside Tyller names it and has a due check. The clock
//! of these tests moves only by `look`.
use super::next_move::Kit;
use super::*;
use crate::modules::github::GithubState;
use crate::modules::workspace_state::task_list::{self, Change, Status, WorkerView};

const HOUR: u64 = 3600;
const DAY: u64 = 86400;

/// The Coordinator sets the wait in a turn, with or without a time of its own.
fn wait(k: &mut Kit, note: &str, hours: Option<u64>) -> (u32, u64) {
    let id = k.task(Status::InProgress, "");
    k.settle();
    assert_eq!(k.checks(), [id]);
    write(k, id, note);
    let mut result = json!({"task":id,"revision":k.get(id).revision,"status":"waiting"});
    let due = k.at + hours.map_or(3 * DAY, |n| n * HOUR);
    if hours.is_some() {
        result["remindAt"] = due.into();
        result["remindWhy"] = "The checks are green".into();
    }
    k.end_turn(Some(("task_update", result)), TurnState::Completed);
    k.look(0);
    assert!(k.w.queue.is_empty() && k.asked(id).is_none());
    let shown = k.w.wake.reminders.status();
    let [check] = &shown[..] else {
        panic!("{shown:?}")
    };
    assert!(check.check_back && check.by_coordinator && check.told.is_none());
    assert!(check.due.abs_diff(due) <= 1, "the owner sees when");
    (id, check.due)
}
fn write(k: &Kit, id: u32, note: &str) {
    let revision = k.get(id).revision;
    let at = k.at * 1000;
    let change = Change {
        status: Some(Status::Waiting),
        note: Some(note.into()),
        ..Default::default()
    };
    k.h.on_board(|b| {
        let worker = WorkerView::default();
        task_list::agent_update(&mut b.list, id, revision, change, worker, at).unwrap()
    });
}
/// Lines that ask the owner to do something.
fn told(k: &Kit) -> usize {
    let start = |line: &&String| line.starts_with("Reminder · ");
    notices(&k.w).iter().filter(start).count()
}

#[test]
fn a_check_that_passed_while_tyller_was_closed_runs_once_after_the_start() {
    for hours in [Some(2), None] {
        let mut k = Kit::new(false);
        let (id, _) = wait(&mut k, "The shop confirms the order", hours);
        k.restart();
        k.look(20 * DAY);
        k.look(21);
        assert_eq!(k.checks(), [id]);
        k.restart();
        k.settle();
        assert_eq!(k.checks(), [id], "it never ran, so it is still owed");
        k.end_turn(None, TurnState::Completed);
        k.settle();
        assert!(k.w.queue.is_empty() && k.asked(id).is_some());
        assert_eq!((k.w.wake.spent.len(), told(&k)), (1, 0));
    }
}

#[test]
fn a_named_time_is_kept_by_an_edit_and_wins_over_the_three_days() {
    let mut k = Kit::new(false);
    let (id, due) = wait(&mut k, "CI runs", Some(100));
    write(&k, id, "CI runs on the second commit");
    k.look(DAY);
    assert_eq!(k.w.wake.reminders.due(), Some(due));
    k.look(due - k.at - 1);
    assert!(k.w.queue.is_empty());
    k.look(1);
    k.look(21);
    assert_eq!(k.checks(), [id]);
}

/// Nothing tells Tyller about a pull request, so only the due check goes on.
#[test]
fn a_pull_request_without_events_is_checked_at_its_time() {
    let mut k = Kit::new(false);
    let (id, due) = wait(&mut k, "The pull request is merged", None);
    let link = "https://github.com/o/r/pull/12".into();
    let seen = pr::Seen {
        number: 12,
        state: GithubState::Open,
        head: "aaaaaaaa".into(),
        checks: None,
    };
    let desktop = Principal::from(&k.c).context(&k.w);
    let ask = PullAsk { task: id, link };
    k.w.note_pull(&*k.h, &desktop, ask, seen, k.at).unwrap();
    k.look(DAY);
    assert!(k.w.queue.is_empty(), "a reading starts nothing");
    assert_eq!(k.w.wake.reminders.due(), Some(due));
    k.look(due - k.at);
    k.look(21);
    assert_eq!((k.checks(), told(&k)), (vec![id], 0));
}

#[test]
fn nobody_has_to_be_there_and_the_owner_finds_one_question() {
    let mut k = Kit::new(false);
    let (id, _) = wait(&mut k, "The shop confirms the order", Some(5));
    for _ in 0..6 {
        k.look(HOUR);
    }
    assert_eq!(k.checks(), [id]);
    k.end_turn(None, TurnState::Completed);
    for _ in 0..30 {
        k.look(DAY);
    }
    let shown = k.asked(id).unwrap();
    assert!(shown.contains("could not go on"), "{shown}");
    assert!(k.w.queue.is_empty() && k.w.wake.reminders.status().is_empty());
    // The turn that set the wait and its one check.
    assert_eq!((k.w.wake.spent.len(), told(&k)), (2, 0));

    // With automatic work off the question comes at the same time, without a turn.
    let mut k = Kit::new(false);
    let (id, _) = wait(&mut k, "The shop confirms the order", Some(5));
    k.w.configure_follow(false).unwrap();
    k.look(4 * HOUR);
    assert!(k.asked(id).is_none());
    k.look(HOUR + 1);
    k.look(21);
    assert!(k.asked(id).unwrap().contains("Automatic work is off"));
}

#[test]
fn a_shortened_list_loses_no_check() {
    let mut k = Kit::new(false);
    let (named, _) = wait(&mut k, "CI runs", Some(10));
    k.h.on_board(|b| b.cut = true);
    // This one was never seen with its full row.
    let plain = k.task(Status::Waiting, "The shop confirms the order");
    k.look(1);
    let mut tasks: Vec<_> = k.w.wake.reminders.status().iter().map(|r| r.task).collect();
    tasks.sort_unstable();
    assert_eq!(tasks, [named, plain]);
    k.look(10 * HOUR);
    k.look(21);
    assert_eq!(k.checks(), [named]);
    k.h.on_board(|b| b.list.tasks[0].status = Status::Done);
    k.end_turn(None, TurnState::Completed);
    k.look(3 * DAY);
    k.look(21);
    assert_eq!((k.checks(), told(&k)), (vec![plain], 0));
}

#[test]
fn a_snoozed_wait_is_checked_when_the_snooze_ends() {
    let mut k = Kit::new(false);
    let (id, _) = wait(&mut k, "CI runs", Some(2));
    let end = k.at + 2 * DAY;
    let revision = k.get(id).revision;
    let now = k.at * 1000;
    k.h.on_board(|b| task_list::snooze(&mut b.list, id, revision, Some(end * 1000), now).unwrap());
    k.look(1);
    assert_eq!(k.w.wake.reminders.due(), Some(end));
    k.look(DAY);
    assert!(k.w.queue.is_empty() && k.asked(id).is_none());
    k.look(end - k.at + 1);
    k.look(21);
    assert_eq!((k.checks(), told(&k)), (vec![id], 0));
}

#[test]
fn a_cancelled_or_ended_wait_has_no_check() {
    for status in [Status::Canceled, Status::Done, Status::Planned] {
        let mut k = Kit::new(false);
        let (id, _) = wait(&mut k, "CI runs", Some(2));
        k.person(id, status);
        for _ in 0..4 {
            k.look(DAY);
        }
        assert!(k.w.queue.is_empty() && k.asked(id).is_none(), "{status:?}");
        assert!(k.w.wake.reminders.status().is_empty());
        assert_eq!(told(&k), 0);
    }
}

#[test]
fn a_reminder_of_the_owner_neither_moves_nor_ends_the_check() {
    for hours in [1, 90] {
        let mut k = Kit::new(false);
        let (id, due) = wait(&mut k, "CI runs", Some(24));
        let ask = Reminding {
            task: id,
            revision: k.get(id).revision,
            due: k.at + hours * HOUR,
            reason: "Call the shop".into(),
        };
        let desktop = Principal::from(&k.c).context(&k.w);
        k.w.set_reminder(&*k.h, &desktop, ask, k.at).unwrap();
        k.look(2 * HOUR);
        assert_eq!(told(&k), usize::from(hours == 1));
        k.look(due - k.at);
        k.look(21);
        assert_eq!(k.checks(), [id]);
        k.end_turn(None, TurnState::Completed);
        k.look(80 * HOUR);
        assert_eq!(told(&k), 1, "it is told at its own time");
    }
}

#[test]
fn a_wait_without_a_name_is_checked_now_and_gets_no_date() {
    let mut k = Kit::new(false);
    let id = k.task(Status::Waiting, "");
    k.look(0);
    assert!(k.w.wake.reminders.status().is_empty());
    k.look(21);
    assert_eq!(k.checks(), [id]);
}

#[test]
fn the_checks_of_an_older_version_keep_their_time() {
    let mut k = Kit::new(false);
    let id = k.task(Status::Waiting, "The shop confirms the order");
    let due = k.at + HOUR;
    let mut saved = serde_json::to_value(&k.w.wake).unwrap();
    saved["reminders"] = json!({"checked":0,"tasks":{id.to_string():{"revision":2,"reason":"No change for 3 days",
        "due":due,"expires":u64::MAX,"by":null,"told":null,"check":true}}});
    saved["waits"] = json!({id.to_string():2});
    let file = path(&k.c.workspace, &k.c.space).unwrap();
    std::fs::write(&file, saved.to_string()).unwrap();
    k.restart();
    k.look(0);
    assert_eq!(k.w.wake.reminders.due(), Some(due));
    k.look(HOUR);
    k.look(21);
    assert_eq!((k.checks(), told(&k)), (vec![id], 0));
}

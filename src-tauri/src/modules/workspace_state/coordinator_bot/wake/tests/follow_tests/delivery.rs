//! A report is taken by a turn and counts as reviewed only when that turn runs.
//! Whatever happens in between, one turn goes on with it and nobody retries by hand.
use super::next_move::Kit;
use super::*;
use crate::modules::workspace_state::task_list::{Status, WorkerEvent};

const HOUR: u64 = 3600;

/// A worker that reported and waits in its terminal.
fn reported(on: bool) -> (Kit, u32) {
    let mut k = Kit::new(on);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.work("oak", ("reported", true, k.at));
    k.event(id, WorkerEvent::ReportedDone { run: "oak".into() });
    say(&mut k, id, "done · exported");
    (k, id)
}
pub(super) fn say(k: &mut Kit, id: u32, text: &str) {
    let owner = Owner::Bot(k.c.space.clone(), k.c.activation);
    let mut inbox = events::Inbox::default();
    inbox.push("oak", Some(id), format!("Oak · {text}"));
    let batch = inbox.take(&k.c.workspace, &owner).unwrap();
    batch.append(&mut *k.w.journal).unwrap();
}
fn no_homework(k: &Kit) {
    let words = notices(&k.w).join("\n");
    assert!(!words.contains("Continue with Coordinator"), "{words}");
    assert!(!words.contains("needs a review"), "{words}");
}

#[test]
fn the_same_mail_twice_is_one_review() {
    for on in [false, true] {
        let (mut k, id) = reported(on);
        say(&mut k, id, "done · exported");
        k.look(0);
        assert_eq!(k.w.queue.len(), 1);
        k.end_turn(None, TurnState::Completed);
        say(&mut k, id, "done · exported");
        k.restart();
        k.settle();
        assert_eq!(k.checks(), [id], "{on}: one more try, no second review");
        assert!(!k.w.queue[0].input.contains("Task to review"));
        k.end_turn(None, TurnState::Completed);
        k.settle();
        assert!(k.w.queue.is_empty(), "{on}");
        assert_eq!(k.w.wake.spent.len(), 2);
        assert!(k.asked(id).is_some());
        no_homework(&k);
    }
}

// Only Linux has the computer identity that a continued turn needs.
#[cfg(target_os = "linux")]
#[test]
fn a_restart_at_any_point_leaves_one_continuation() {
    for on in [false, true] {
        for point in ["heard", "accepted", "admitted", "running", "ended"] {
            let (mut k, id) = reported(on);
            if point == "heard" {
                k.w.observe(&*k.h).unwrap();
            } else {
                k.w.observe(&*k.h).unwrap();
                let file = path(&k.c.workspace, &k.c.space).unwrap();
                let before = std::fs::read(&file).unwrap();
                k.look(0);
                assert_eq!(k.w.queue.len(), 1, "{on} {point}");
                // Something else saves the state while the turn still waits.
                k.w.wake.save(&k.w).unwrap();
                if point == "accepted" {
                    // The turn is in the journal, its admission is not saved.
                    std::fs::write(&file, before).unwrap();
                }
                let seen = k.w.wake.follow.status().pending[0].reviewing;
                assert!(seen && k.w.wake.spent.is_empty());
            }
            if point == "running" {
                let key = k.w.queue.pop_front().unwrap().key;
                k.w.state(&key.turn, TurnState::Running, None).unwrap();
                k.restart();
                if let Some(job) = k.w.queue.pop_front() {
                    assert!(job.continuing && job.key.turn == key.turn);
                    assert!(
                        on || job.input.contains("Task to review"),
                        "its report again"
                    );
                    k.w.resume_follow(&job);
                    let again = Some("continuing".into());
                    k.w.state(&key.turn, TurnState::Running, again).unwrap();
                    k.w.state(&key.turn, TurnState::Completed, None).unwrap();
                } else {
                    panic!("{on}: the same turn goes on");
                }
                if on {
                    // It no longer knows its reports, so it is no try for one of them.
                    k.settle();
                    assert_eq!(k.checks(), [id]);
                    k.end_turn(None, TurnState::Completed);
                }
            } else {
                if point == "ended" {
                    k.end_turn(None, TurnState::Completed);
                }
                k.restart();
                k.look(1);
                let left = usize::from(point != "ended");
                assert_eq!(k.w.queue.len(), left, "{on} {point}");
                if left > 0 {
                    // The driver does this for a turn that a restart kept.
                    if let Some(job) = k.w.queue.pop_front() {
                        if job.restored {
                            k.w.resume_follow(&job);
                        }
                        k.w.queue.push_front(job);
                    }
                    k.end_turn(None, TurnState::Completed);
                }
            }
            k.settle();
            assert_eq!(k.checks(), [id], "{on} {point}");
            assert!(k.asked(id).is_none());
            k.end_turn(None, TurnState::Completed);
            k.settle();
            assert!(k.w.queue.is_empty(), "{on} {point}");
            let turns = if on && point == "running" { 3 } else { 2 };
            assert_eq!(k.w.wake.spent.len(), turns, "{on} {point}");
            assert!(k.asked(id).is_some(), "{on} {point}");
            no_homework(&k);
        }
    }
}

#[test]
fn an_answer_that_came_before_a_crash_is_reviewed_once() {
    let (mut k, id) = reported(false);
    k.look(0);
    let sent = json!({"status":"delivered","runId":"oak"});
    k.end_turn(Some(("task_send", sent)), TurnState::Completed);
    k.look(0);
    assert!(k.w.queue.is_empty() && k.w.wake.follow.status().asked.len() == 1);
    say(&mut k, id, "done · with the checks");
    k.restart();
    k.look(1);
    assert_eq!(k.checks(), [id]);
    assert!(k.w.queue[0].input.contains("with the checks"));
    assert!(k.w.wake.follow.status().asked.is_empty());
}

#[test]
fn a_request_that_is_read_but_not_answered_is_checked_at_its_deadline() {
    for read in [false, true] {
        let (mut k, id) = reported(false);
        k.look(0);
        let sent = json!({"status":"delivered","runId":"oak"});
        k.end_turn(Some(("task_send", sent)), TurnState::Completed);
        k.look(0);
        if read {
            let at = k.w.wake.follow.status().asked[0].sent_at + 1;
            delegation::read(&k.c.workspace, &k.c.space, k.c.activation, "oak", at);
        }
        k.look(1700);
        assert!(k.w.queue.is_empty() && k.asked(id).is_none());
        assert_eq!(k.w.wake.holds().len(), 1);
        k.look(101);
        k.look(21);
        assert_eq!(k.checks(), [id]);
        assert!(k.w.queue[0]
            .input
            .contains("did not answer your last request"));
        assert!(k.w.wake.holds().is_empty(), "silence keeps no task open");
        k.restart();
        k.settle();
        assert_eq!(k.checks(), [id]);
        k.prose_twice(id);
        for _ in 0..4 {
            k.look(HOUR);
        }
        assert!(k.w.queue.is_empty() && k.asked(id).is_some());
        assert_eq!(k.w.wake.spent.len(), 3);
    }
}

#[test]
fn a_report_held_by_a_limit_or_a_missing_agent_goes_on_by_itself() {
    for limit in [true, false] {
        let (mut k, id) = reported(false);
        if limit {
            k.w.wake.spent = vec![k.at - 600; 12];
        } else {
            k.h.unavailable.store(true, SeqCst);
        }
        k.settle();
        let left = k.w.wake.follow.status().pending.remove(0);
        assert!(k.w.queue.is_empty() && left.waiting && left.reason.is_some());
        let due = k.w.wake.moves.due().unwrap();
        assert_eq!(due - k.at > 1000, limit, "it looks again by itself");
        k.restart();
        k.h.unavailable.store(false, SeqCst);
        k.look(due - k.at);
        assert_eq!(k.checks(), [id], "{limit}");
        assert!(k.w.queue[0].input.contains("Task to review"));
        no_homework(&k);
    }
}

#[test]
fn after_three_reviews_a_last_check_looks_before_the_owner_is_asked() {
    for on in [false, true] {
        let mut k = Kit::new(on);
        let id = k.task(Status::InProgress, "");
        k.start(id, "oak");
        for n in 0..4 {
            say(&mut k, id, &format!("question · number {n}"));
            pass(&mut k.w, &k.h);
            assert_eq!(k.w.queue.len(), usize::from(n < 3), "{on} {n}");
            if n < 3 {
                k.end_turn(None, TurnState::Completed);
            }
        }
        k.work("oak", ("reported", true, k.at));
        k.settle();
        assert_eq!(k.checks(), [id], "{on}");
        // It sends the work back once more, and that report is one too many.
        let sent = json!({"status":"delivered","runId":"oak"});
        k.end_turn(Some(("task_send", sent)), TurnState::Completed);
        k.settle();
        assert!(k.w.queue.is_empty() && k.asked(id).is_none());
        say(&mut k, id, "question · number 5");
        k.settle();
        assert!(k.w.queue.is_empty(), "{on}");
        let asked = k.asked(id).unwrap();
        assert!(asked.contains("checked 4 reports"), "{asked}");
        assert_eq!(k.w.wake.spent.len(), 4);
        no_homework(&k);
    }
}

#[test]
fn a_review_the_owner_stopped_asks_once_and_starts_nothing() {
    let (mut k, id) = reported(false);
    k.look(0);
    let key = k.w.queue.pop_front().unwrap().key;
    k.w.state(&key.turn, TurnState::Running, None).unwrap();
    k.w.mark_stopping(&key.turn).unwrap();
    k.w.state(&key.turn, TurnState::Cancelled, None).unwrap();
    k.restart();
    k.settle();
    assert!(k.w.queue.is_empty());
    assert!(k.asked(id).unwrap().starts_with("You stopped its review"));
    say(&mut k, id, "done · again");
    k.settle();
    assert!(k.w.queue.is_empty() && k.w.wake.spent.len() == 1);
}

/// The turn never ran, for example because its permission changed for a moment.
#[test]
fn a_turn_that_never_ran_gives_its_report_back() {
    let (mut k, id) = reported(false);
    k.look(0);
    let key = k.w.queue.pop_front().unwrap().key;
    k.w.state(&key.turn, TurnState::Cancelled, None).unwrap();
    k.look(1);
    let left = k.w.wake.follow.status().pending.remove(0);
    assert!(left.waiting && k.w.wake.spent.is_empty());
    k.look(300);
    assert_eq!(k.checks(), [id]);
}

/// A feature has a report for each part, the review and the tests.
#[test]
fn each_phase_has_its_own_three_reviews() {
    let (_dir, c, mut w, h) = setup(false);
    let phase = |phase: &str| {
        *h.tasks.lock().unwrap() = vec![json!({"id":5,"revision":1,"personRevision":0,
            "title":"Export","status":"waiting","kind":"feature","phase":phase})];
    };
    let mut first = true;
    let mut reviewed = |w: &mut Writer| {
        event(w, &c, "question", first);
        first = false;
        w.delegated(&*h).unwrap();
        !w.queue.is_empty()
    };
    for name in ["execute", "review"] {
        phase(name);
        for _ in 0..3 {
            assert!(reviewed(&mut w), "{name}");
            w = run(w, &h);
        }
        assert!(!reviewed(&mut w), "{name}");
    }
    // Going back for a finding is no new phase.
    phase("execute");
    assert!(!reviewed(&mut w));
}

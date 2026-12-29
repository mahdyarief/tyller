//! What only the owner decides, and the owner's reports of work that hung.
use super::next_move::Kit;
use super::*;
use crate::modules::workspace_state::task_list::{self, Status, WorkerEvent};
use crate::modules::workspace_state::worker_host::record_request;

#[test]
fn automatic_work_that_is_off_limited_or_paused_ends_in_one_question() {
    for (why, words) in [
        ("off", "Automatic work is off"),
        ("limit", "Hourly limit reached"),
        ("revoked", "no permission"),
        ("paused", "Engine failed"),
    ] {
        let mut k = Kit::new(why == "paused");
        let id = k.task(Status::InProgress, "");
        match why {
            "off" => drop(k.w.configure_follow(false).unwrap()),
            "limit" => k.w.wake.spent = vec![now(); 12],
            "revoked" => k.h.manage_revoked.store(true, SeqCst),
            _ => k.w.pause("Engine failed").unwrap(),
        }
        k.settle();
        let question = k.asked(id).expect(why);
        assert!(question.contains(words), "{question}");
        for _ in 0..3 {
            k.look(3600);
        }
        assert!(
            k.w.queue.is_empty() && k.h.starts.load(SeqCst) == 0,
            "{why}"
        );
        assert_eq!(k.asked(id), Some(question));
    }
}

#[test]
fn a_missing_agent_or_a_cut_reply_is_waited_for_and_then_asked() {
    for cut in [false, true] {
        let mut k = Kit::new(false);
        let id = k.task(Status::InProgress, "");
        if cut {
            let person = Principal::from(&k.c).context(&k.w);
            let action = ChatAction::SendMessage {
                images: vec![],
                choice_revision: None,
                request: "manual".into(),
                text: "hello".into(),
                generation: k.w.change.generation,
            };
            k.w.apply(&*k.h, person, action).unwrap();
            k.end_turn(None, TurnState::Uncertain);
            assert!(k.w.journal.interruption().unwrap().is_some());
        } else {
            k.h.unavailable.store(true, SeqCst);
        }
        k.settle();
        k.look(600);
        assert!(k.w.queue.is_empty() && k.asked(id).is_none());
        k.look(3600);
        assert!(k.w.queue.is_empty() && k.asked(id).is_some(), "{cut}");
    }
}

#[test]
fn a_worker_the_owner_stopped_is_never_replaced_by_itself() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.work("oak", ("stopped", false, 0));
    let (run, by_coordinator) = ("oak".into(), false);
    k.event(
        id,
        WorkerEvent::Stopped {
            run,
            by_coordinator,
        },
    );
    k.settle();
    assert!(k.w.queue.is_empty());
    assert!(k.asked(id).unwrap().starts_with("You stopped its worker"));
}

#[test]
fn the_answer_of_the_owner_holds() {
    let answered = |k: &mut Kit, id: u32, text: &str| {
        let at = k.at * 1000;
        k.h.on_board(|b| {
            let revision = b.list.task(id).unwrap().revision;
            task_list::answer(&mut b.list, id, revision, text, false, at).unwrap()
        });
    };
    let mut k = Kit::new(false);
    k.w.configure_follow(false).unwrap();
    let id = k.task(Status::InProgress, "");
    k.settle();
    answered(&mut k, id, "Keep it for later");
    for _ in 0..5 {
        k.look(86400);
    }
    assert!(k.w.queue.is_empty() && k.asked(id).is_none());

    // "Continue" is a new fact: one more check, then the next question.
    k.w.configure_follow(true).unwrap();
    let id = k.task(Status::InProgress, "");
    k.settle();
    k.end_turn(None, TurnState::Completed);
    k.look(0);
    answered(&mut k, id, "Continue it now");
    k.settle();
    assert_eq!(k.checks(), [id]);
    k.end_turn(None, TurnState::Completed);
    k.look(0);
    assert!(k.asked(id).is_some());
}

#[test]
fn stopping_a_check_is_an_answer_but_losing_it_is_not() {
    for stopped in [false, true] {
        let mut k = Kit::new(false);
        let id = k.task(Status::InProgress, "");
        k.settle();
        let turn = k.w.queue[0].key.turn.clone();
        if !stopped {
            k.w.queue.clear();
        }
        k.w.state(&turn, TurnState::Cancelled, None).unwrap();
        k.w.queue.clear();
        k.look(1);
        assert_eq!(k.asked(id).is_some(), stopped);
        k.look(300);
        assert_eq!(k.w.queue.len(), usize::from(!stopped));
    }
}

#[test]
fn a_closed_space_keeps_what_it_owes_and_looks_at_once_when_it_opens() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.look(0);
    k.h.on_board(|b| b.closed = true);
    for _ in 0..3 {
        k.at += 86400;
        k.w.next_move(&*k.h, k.at, false).unwrap();
    }
    assert!(k.w.queue.is_empty() && k.w.wake.moves.due().is_none());
    k.h.on_board(|b| b.closed = false);
    // Opening it starts a new activation, which reads the state again.
    k.c.activation = 2;
    let state = State::load(&k.c).unwrap();
    assert!(serde_json::to_value(&state.moves).unwrap()["tasks"][id.to_string()].is_object());
    k.look(0);
    assert_eq!(k.checks(), [id]);
}

/// The reviewed report of task 14: its review could not read a file, said so in
/// prose, and the card showed a lost terminal.
#[test]
fn a_review_that_ends_in_prose_leaves_one_question_and_no_dead_card() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.event(id, WorkerEvent::ReportedDone { run: "oak".into() });
    let owner = Owner::Bot(k.c.space.clone(), k.c.activation);
    let mut inbox = events::Inbox::default();
    inbox.push(
        "oak",
        Some(id),
        "Oak · done · report in /other/report.md".into(),
    );
    let batch = inbox.take(&k.c.workspace, &owner).unwrap();
    batch.append(&mut *k.w.journal).unwrap();
    k.work("oak", ("ended", false, 0));
    k.look(0);
    assert_eq!(k.checks(), [id]);
    k.end_turn(None, TurnState::Completed);
    k.restart();
    k.settle();
    assert!(k.w.queue.is_empty() && k.asked(id).is_some());
    assert_eq!(k.w.wake.spent.len(), 1, "its review was the check");
    assert_eq!(pending(&k.w), 0, "the question took the report over");
}

/// Task 17: a request that ended without a task got one that only waited.
#[test]
fn the_task_of_an_untracked_request_is_checked_and_closed_without_the_owner() {
    let mut k = Kit::new(false);
    let at = k.at * 1000;
    let text = format!("Verify the report of #14\n{}", "with its files ".repeat(9));
    let id =
        k.h.on_board(|b| record_request(&mut b.list, &text, at, at, None).unwrap());
    k.settle();
    assert_eq!(k.checks(), [id]);
    k.h.on_board(|b| b.list.tasks[0].status = Status::Done);
    let done = json!({"task":id,"revision":3,"status":"done"});
    k.end_turn(Some(("task_update", done)), TurnState::Completed);
    k.settle();
    assert!(k.w.queue.is_empty() && k.w.wake.moves.due().is_none());
}

#[test]
fn a_report_that_no_review_can_take_reaches_the_owner() {
    let mut k = Kit::new(true);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.w.pause("Engine failed").unwrap();
    k.work("oak", ("reported", true, k.at));
    let run = "oak".into();
    k.event(id, WorkerEvent::ReportedDone { run });
    let owner = Owner::Bot(k.c.space.clone(), k.c.activation);
    let mut inbox = events::Inbox::default();
    inbox.push("oak", Some(id), "Oak · done · exported".into());
    let batch = inbox.take(&k.c.workspace, &owner).unwrap();
    batch.append(&mut *k.w.journal).unwrap();
    k.settle();
    assert!(k.w.queue.is_empty() && k.asked(id).is_some());
}

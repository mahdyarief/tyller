//! A check that stopped is tried again and hears what stopped it. The owner is
//! asked only when the same thing stops it twice, and then reads what it was.
use super::next_move::Kit;
use super::*;
use crate::modules::workspace_state::coordinator_bot::runner::wake::heard;
use crate::modules::workspace_state::task_list::{Status, WorkerEvent};

const NAMED: &str = "request_names_task:The owner's message is about task #1. Send this again with that number as task";

/// A worker that reported, and its first review waits.
fn reported(on: bool) -> (Kit, u32) {
    let mut k = Kit::new(on);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.work("oak", ("reported", true, k.at));
    k.event(id, WorkerEvent::ReportedDone { run: "oak".into() });
    super::delivery::say(&mut k, id, "done · the check passed");
    k.look(0);
    assert_eq!(k.w.queue.len(), 1);
    (k, id)
}
/// The turn that waits is refused a step and ends in prose.
fn refused(k: &mut Kit, id: Option<u32>, tool: &str, text: &str) {
    heard(&k.w.queue[0].key.turn, id, tool, Some(text));
    k.end_turn(None, TurnState::Completed);
}
fn cut(k: &mut Kit, reason: &str) {
    let job = k.w.queue.pop_front().unwrap();
    if job.restored {
        k.w.resume_follow(&job);
    }
    let (key, again) = (&job.key, job.continuing.then(|| "continuing".into()));
    k.w.state(&key.turn, TurnState::Running, again).unwrap();
    let reason = Some(reason.into());
    k.w.state(&key.turn, TurnState::Uncertain, reason).unwrap();
}

#[test]
fn a_refused_step_is_in_the_next_check_and_the_second_one_is_asked_in_plain_words() {
    for on in [false, true] {
        let (mut k, id) = reported(on);
        refused(&mut k, Some(id), "agent_assign", NAMED);
        // The next check knows it also after a restart.
        k.restart();
        k.settle();
        assert_eq!((k.checks(), k.asked(id)), (vec![id], None), "{on}");
        let input = &k.w.queue[0].input;
        assert!(input.contains("agent_assign was refused: request_names_task"));
        assert!(
            input.contains("the check passed"),
            "the report is there too"
        );
        refused(&mut k, Some(id), "agent_assign", NAMED);
        k.settle();
        assert!(k.w.queue.is_empty());
        let asked = k.asked(id).unwrap();
        assert_eq!(
            asked,
            "The Coordinator tried twice and could not go on: its step did not name this task. How should it go on?"
        );
        assert_eq!(k.w.wake.spent.len(), 2);
    }
}

#[test]
fn another_reason_gets_a_third_try_and_no_more() {
    let (mut k, id) = reported(false);
    let steps = [
        "phase_open: Send summary",
        "stale_context:{}",
        "review_scope:x",
    ];
    for (n, text) in steps.into_iter().enumerate() {
        assert_eq!((k.checks(), k.asked(id)), (vec![id], None), "{n}");
        refused(&mut k, None, "task_update", text);
        k.settle();
    }
    assert!(k.w.queue.is_empty());
    assert!(k.asked(id).unwrap().contains("tried three times"));
}

#[test]
fn a_step_that_worked_after_all_was_no_refusal() {
    let (mut k, id) = reported(false);
    let turn = k.w.queue[0].key.turn.clone();
    heard(&turn, Some(id), "task_update", Some("stale_context:{}"));
    heard(&turn, Some(id), "task_update", None);
    k.end_turn(None, TurnState::Completed);
    k.settle();
    assert!(!k.w.queue[0].input.contains("was refused"));
}

/// The owner restarted Tyller about ten times in a day, twice within ten minutes.
#[test]
fn restarts_in_the_middle_of_a_check_never_ask_the_owner() {
    for on in [false, true] {
        let (mut k, id) = reported(on);
        for n in 0..5 {
            cut(&mut k, "restart");
            k.restart();
            assert!(k.w.wake.paused.is_none(), "{on} {n}");
            k.settle();
            assert_eq!(k.w.queue.len(), 1, "{on} {n}: no reply waits for Continue");
            assert!(k.asked(id).is_none(), "{on} {n}");
        }
    }
}

#[test]
fn an_agent_that_stops_twice_is_named_in_the_question() {
    let (mut k, id) = reported(false);
    cut(&mut k, "engine_silent");
    k.settle();
    assert_eq!((k.checks(), k.asked(id)), (vec![id], None));
    cut(&mut k, "engine_silent");
    k.settle();
    k.look(3600);
    k.look(21);
    assert!(k.w.queue.is_empty());
    let asked = k.asked(id).unwrap();
    assert!(asked.contains("its agent stopped in the middle"), "{asked}");
}

#[test]
fn a_task_that_was_tried_once_waits_for_the_limit_and_not_for_the_owner() {
    let (mut k, id) = reported(false);
    k.end_turn(None, TurnState::Completed);
    let start = k.at - 600;
    k.w.wake.spent = vec![start; 12];
    k.settle();
    k.look(1200);
    assert!(k.w.queue.is_empty() && k.asked(id).is_none());
    assert_eq!(k.w.wake.moves.due(), Some(start + 3600));
    k.look(start + 3600 - k.at);
    assert_eq!(k.checks(), [id]);
}

#[test]
fn the_check_after_the_last_review_can_still_close_the_task() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.work("oak", ("reported", true, k.at));
    for n in 0..4 {
        super::delivery::say(&mut k, id, &format!("question · number {n}"));
        k.look(0);
        if n < 3 {
            let sent = json!({"status":"delivered","runId":"oak"});
            k.end_turn(Some(("task_send", sent)), TurnState::Completed);
        }
    }
    k.settle();
    assert_eq!((k.checks(), k.asked(id)), (vec![id], None));
    assert!(k.w.queue[0].input.contains("number 3"));
}

/// A message of the owner about the task was refused. Its next check goes on there.
#[test]
fn what_a_turn_of_the_owner_was_refused_reaches_the_check() {
    let (mut k, id) = reported(false);
    k.end_turn(None, TurnState::Completed);
    let person = Principal::from(&k.c).context(&k.w);
    let action = ChatAction::SendMessage {
        images: vec![],
        choice_revision: None,
        request: "manual".into(),
        text: format!("Look at task #{id} once more"),
        generation: k.w.change.generation,
    };
    k.w.apply(&*k.h, person, action).unwrap();
    refused(&mut k, Some(id), "agent_assign", NAMED);
    k.settle();
    assert_eq!((k.checks(), k.asked(id)), (vec![id], None));
    assert!(k.w.queue[0].input.contains("request_names_task"));
}

/// The state of the build before this one says only that a check had begun.
#[test]
fn a_check_of_an_older_version_is_made_again() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.look(0);
    let mut saved = serde_json::to_value(&k.w.wake).unwrap();
    assert!(saved["moves"].get("stops").is_none());
    saved["moves"]["tasks"][id.to_string()]["checked"] = true.into();
    k.w.wake = serde_json::from_value(saved).unwrap();
    k.settle();
    assert_eq!((k.checks(), k.asked(id)), (vec![id], None));
}

//! A used up limit ends by itself, so nobody is asked about it. A Space that is
//! switched on again looks after its tasks without an open page.
use super::next_move::Kit;
use super::*;
use crate::modules::workspace_state::task_list::{Status, WorkerEvent};

#[test]
fn a_used_up_limit_waits_for_room_and_then_checks_once() {
    for on in [false, true] {
        for (used, window) in [(12, 3600), (48, 86400)] {
            let mut k = Kit::new(on);
            let id = k.task(Status::InProgress, "");
            let start = k.at - 600;
            k.w.wake.spent = vec![start; used];
            k.settle();
            assert!(k.w.queue.is_empty() && k.asked(id).is_none());
            assert_eq!(k.w.wake.moves.due(), Some(start + window));
            assert_eq!(k.w.wake.paused.is_some(), on);
            // Longer than any check may take, and across a restart.
            k.restart();
            k.look(1200);
            assert!(k.w.queue.is_empty() && k.asked(id).is_none());
            assert_eq!(k.w.wake.moves.due(), Some(start + window));
            k.look(start + window - k.at);
            assert_eq!(k.checks(), [id], "{on} {window}");
            assert!(k.w.wake.paused.is_none());
            k.prose_twice(id);
            k.look(0);
            assert!(k.w.queue.is_empty());
            assert!(k.asked(id).unwrap().contains("could not go on"));
        }
    }
}

/// The one that waits longest goes first, whether it needs a check or a review,
/// and each card says when its turn comes.
#[test]
fn the_longest_wait_gets_the_first_free_turn() {
    for on in [false, true] {
        let mut k = Kit::new(on);
        let idle = k.task(Status::InProgress, "");
        let start = k.at - 3000;
        // One turn is free after ten minutes, the next one a minute later.
        k.w.wake.spent = (0..12).map(|n| start + n * 60).collect();
        k.settle();
        assert_eq!(*k.h.turns.lock().unwrap(), [(idle, start + 3600)]);
        let reported = k.task(Status::InProgress, "");
        k.start(reported, "oak");
        k.work("oak", ("reported", true, k.at));
        let run = "oak".into();
        k.event(reported, WorkerEvent::ReportedDone { run });
        super::delivery::say(&mut k, reported, "done · exported");
        k.look(0);
        k.restart();
        k.look(30);
        let line = [(idle, start + 3600), (reported, start + 3660)];
        assert_eq!(*k.h.turns.lock().unwrap(), line, "{on}");
        assert!(k.w.queue.is_empty());

        k.look(start + 3600 - k.at);
        assert_eq!(k.checks(), [idle], "{on}");
        assert_eq!(k.h.turns.lock().unwrap()[0].0, reported);
        k.end_turn(None, TurnState::Completed);
        k.look(0);
        assert!(k.w.queue.is_empty() && k.asked(reported).is_none());
        k.look(start + 3660 - k.at);
        assert_eq!(k.w.queue.len(), 1, "{on}");
        // Its first check settled nothing, so it is the next one again.
        assert_eq!(k.h.turns.lock().unwrap()[0].0, idle);
        assert!(k.asked(reported).is_none());
    }
}

#[test]
fn a_pause_that_needs_a_person_does_not_end_with_a_limit() {
    let mut k = Kit::new(true);
    let id = k.task(Status::InProgress, "");
    k.w.wake.spent = vec![k.at; 12];
    k.w.pause("Login required").unwrap();
    k.settle();
    assert!(k.asked(id).unwrap().contains("Login required"));
    k.look(7200);
    assert_eq!(k.w.wake.paused.as_deref(), Some("Login required"));
}

fn again(k: &Kit) -> Context {
    Context {
        workspace: k.c.workspace.clone(),
        activation: k.c.activation,
        space: k.c.space.clone(),
        caller: Caller::Desktop("main".into()),
    }
}

/// Only opening the chat used to move its writer to the new activation, so the
/// tasks of a Space that was switched on waited for the owner to look.
#[test]
fn a_space_switched_on_again_is_looked_after_without_opening_its_chat() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.look(0);
    let space = k.c.space.id.clone();
    let (_dir, _, other, _) = setup(false);
    let writer = std::mem::replace(&mut k.w, other);
    let slot: Slot = Arc::new(Mutex::new(Some(writer)));
    SPACES.lock().unwrap().insert(space.clone(), slot.clone());
    // Off: whatever still runs for the old activation finds nothing to do.
    k.h.on_board(|b| b.closed = true);
    scheduler::enter(k.h.clone(), again(&k)).unwrap();
    assert_eq!(scheduler::waits(&space), None);

    k.h.on_board(|b| b.closed = false);
    k.c.activation = 2;
    scheduler::enter(k.h.clone(), again(&k)).unwrap();
    // The app does this when it publishes the change of the chat.
    scheduler::signal(&space);
    let end = Instant::now() + Duration::from_secs(20);
    while scheduler::waits(&space).is_none_or(|(_, due)| due.is_none()) {
        assert!(Instant::now() < end, "nothing looks at the tasks");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The scheduler thread has the real clock.
    let (activation, due) = scheduler::waits(&space).unwrap();
    assert_eq!(activation, 2);
    k.w = slot.lock().unwrap().take().unwrap();
    SPACES.lock().unwrap().remove(&space);
    assert_eq!(k.w.change.activation_epoch, 2);
    k.look(due.unwrap() - k.at);
    assert_eq!(k.checks(), [id]);
}

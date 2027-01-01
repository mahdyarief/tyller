//! The owner's three cards: #4 claims a push without proof, #3 waits for its
//! own checks and #2 for the owner's test.
use super::*;
#[path = "boundaries.rs"]
mod boundaries;
#[path = "delivery.rs"]
mod delivery;
#[path = "incidents.rs"]
mod incidents;
#[path = "next_move.rs"]
mod next_move;
#[path = "next_move_limit.rs"]
mod next_move_limit;
#[path = "next_move_owner.rs"]
mod next_move_owner;
#[cfg(unix)]
#[path = "stops.rs"]
mod stops;
#[path = "waits.rs"]
mod waits;

fn report(w: &mut Writer, c: &Context, run: &str, text: &str) {
    let owner = Owner::Bot(c.space.clone(), c.activation);
    let mut inbox = events::Inbox::default();
    inbox.push(run, Some(5), format!("Oak · {text}"));
    let batch = inbox.take(&c.workspace, &owner).unwrap();
    batch.append(&mut *w.journal).unwrap();
}

#[test]
fn missing_evidence_comes_from_one_successor_and_the_other_cards_stay() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let others = [
        json!({"id":6,"revision":1,"title":"#3","status":"waiting"}),
        json!({"id":7,"revision":1,"title":"#2","status":"needs_you"}),
    ];
    h.tasks.lock().unwrap().extend(others.clone());
    hire(&c, "run");
    report(&mut w, &c, "run", "done · pushed, all fine");
    pass(&mut w, &h);
    assert_eq!(w.queue[0].review, Some((5, "run".into())));
    let sent = json!({"status":"delivered","runId":"run"});
    turn(&mut w, &c, Some(("task_send", sent)), TurnState::Completed);
    pass(&mut w, &h);
    assert!(w.queue.is_empty());
    assert_eq!(w.wake.follow.status().asked.len(), 1);

    // Its tab closes before the reply, and Tyller restarts.
    report(&mut w, &c, "run", "exited");
    drop(w);
    let mut w = open(&c);
    pass(&mut w, &h);
    assert_eq!(w.wake.follow.status().asked[0].state, AskState::Exited);
    assert_eq!((pending(&w), w.queue.len()), (1, 1));

    // One successor takes over. The restart after its start asks nothing again.
    hire(&c, "next");
    let started = json!({"proposalId":"p","status":"starting","outcome":"resume","task":5});
    turn(
        &mut w,
        &c,
        Some(("agent_assign", started)),
        TurnState::Completed,
    );
    pass(&mut w, &h);
    drop(w);
    let mut w = open(&c);
    pass(&mut w, &h);
    let status = w.wake.follow.status();
    assert!(status.asked.is_empty() && status.pending.is_empty() && w.queue.is_empty());

    report(
        &mut w,
        &c,
        "next",
        "done · remote has abc123, nothing pushed",
    );
    pass(&mut w, &h);
    assert_eq!(w.queue.len(), 1);
    assert_eq!(w.queue[0].review, Some((5, "next".into())));
    let done = json!({"task":5,"revision":2,"status":"done"});
    turn(
        &mut w,
        &c,
        Some(("task_update", done)),
        TurnState::Completed,
    );
    h.tasks.lock().unwrap().retain(|t| t["id"] != 5);
    for _ in 0..3 {
        pass(&mut w, &h);
        assert!(w.queue.is_empty());
    }
    assert_eq!(pending(&w), 0);
    assert_eq!(*h.tasks.lock().unwrap(), others);
}

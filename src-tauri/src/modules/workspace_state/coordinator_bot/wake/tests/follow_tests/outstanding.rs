//! A request to a worker stays open until an answer or a visible end.
use super::*;

/// A report came in, and its review sent a request back to the worker.
fn asked() -> (tempfile::TempDir, Context, Writer, Arc<Fake>) {
    let (dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    let sent = json!({"status":"delivered","runId":"run"});
    turn(&mut w, &c, Some(("task_send", sent)), TurnState::Completed);
    (dir, c, w, h)
}
fn open_ask(w: &Writer) -> Option<WorkerAsk> {
    w.wake.follow.status().asked.pop()
}

#[test]
fn a_delivered_request_stays_open_without_proof_that_it_was_read() {
    let (_dir, c, mut w, h) = asked();
    assert_eq!(pending(&w), 0);
    let first = open_ask(&w).unwrap();
    assert!(first.state == AskState::Sent && first.task == 5 && first.run == "run");
    // Progress is a sign of life. It neither reads nor answers.
    event(&mut w, &c, "progress", false);
    pass(&mut w, &h);
    let after = open_ask(&w).unwrap();
    assert!(after.state == AskState::Sent && after.active_at >= first.active_at);
    // Silence and a restart send nothing again.
    drop(w);
    let mut w = open(&c);
    pass(&mut w, &h);
    assert_eq!(open_ask(&w).unwrap().state, AskState::Sent);
    assert!(w.queue.is_empty());
    let read = |at| delegation::read(&c.workspace, &c.space, c.activation, "run", at);
    read(first.sent_at - 1);
    pass(&mut w, &h);
    assert_eq!(open_ask(&w).unwrap().state, AskState::Sent);
    read(first.sent_at + 1);
    pass(&mut w, &h);
    assert_eq!(open_ask(&w).unwrap().state, AskState::Read);
}

#[test]
fn a_read_alone_tells_an_open_page_to_read_again_once() {
    let (_dir, c, mut w, h) = asked();
    w.look_again(&*h, false).unwrap();
    let at = open_ask(&w).unwrap().sent_at + 1;
    delegation::read(&c.workspace, &c.space, c.activation, "run", at);
    let before = w.change.revision;
    let (change, changed) = w.look_again(&*h, false).unwrap();
    assert!(changed && change.asks.is_some());
    assert_eq!(change.revision, before, "a read writes no record");
    assert!(!w.look_again(&*h, false).unwrap().1);
}

#[test]
fn a_repeated_receipt_is_the_same_request() {
    let (_dir, _c, mut w, _h) = asked();
    let first = open_ask(&w).unwrap().sent_at;
    let mut records = w.journal.page(None).unwrap().records.into_iter();
    let mut again = records
        .find(|r| matches!(r.item, ChatItem::EffectEnded { .. }))
        .unwrap();
    again.timestamp_ms += 5000;
    again.seq += 100;
    w.wake.follow.ask(5, 1, &again);
    assert_eq!(w.wake.follow.status().asked.len(), 1);
    assert_eq!(open_ask(&w).unwrap().sent_at, first);
}

#[test]
fn an_answer_a_failure_or_a_question_closes_it_also_late() {
    for (before, kind) in [
        (None, "done"),
        (None, "failed"),
        (None, "question"),
        (Some("exited"), "done"),
    ] {
        let (_dir, c, mut w, h) = asked();
        if let Some(kind) = before {
            event(&mut w, &c, kind, false);
            pass(&mut w, &h);
            assert_eq!(open_ask(&w).unwrap().state, AskState::Exited);
            turn(&mut w, &c, None, TurnState::Completed);
        }
        event(&mut w, &c, kind, false);
        pass(&mut w, &h);
        assert!(open_ask(&w).is_none(), "{kind}");
    }
}

#[test]
fn an_exit_or_a_stop_shows_and_a_successor_takes_over() {
    let (_dir, c, mut w, h) = asked();
    event(&mut w, &c, "exited", false);
    pass(&mut w, &h);
    assert_eq!(open_ask(&w).unwrap().state, AskState::Exited);
    // The open request comes back as a review, once.
    assert_eq!((pending(&w), w.queue.len()), (1, 1));

    let (_dir, c, mut w, h) = asked();
    delegation::stopped(&c.workspace, c.space.clone(), c.activation, "run").unwrap();
    pass(&mut w, &h);
    assert_eq!(open_ask(&w).unwrap().state, AskState::Stopped);
    assert!(w.queue.is_empty());

    let (_dir, c, mut w, h) = asked();
    hire(&c, "next");
    pass(&mut w, &h);
    assert!(open_ask(&w).is_none());

    let (_dir, _c, mut w, h) = asked();
    h.tasks.lock().unwrap().clear();
    pass(&mut w, &h);
    assert!(open_ask(&w).is_none(), "the task is closed");
}

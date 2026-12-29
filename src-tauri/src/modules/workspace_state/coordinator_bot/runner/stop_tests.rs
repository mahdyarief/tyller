use super::*;

#[test]
fn stop_only_targets_requested_queued_turn() {
    let (s, h) = setup();
    let first = send(&s, &h, "1", "wait");
    wait_for("engine start", || {
        h.data.lock().unwrap().calls.contains(&"start")
    });
    let second = send(&s, &h, "2", "finish");
    let stop = |turn, generation| {
        dispatch_slot(
            s.clone(),
            h.clone(),
            context(),
            ChatAction::Stop { turn, generation },
        )
    };
    assert!(stop(first.clone(), 1).is_err());
    assert!(stop("old".into(), 0).is_err());
    stop(second, 0).unwrap();
    assert_eq!(h.data.lock().unwrap().calls, ["sync", "start"]);
    stop(first, 0).unwrap();
    idle(&s);
    assert_eq!(
        h.data.lock().unwrap().calls,
        ["sync", "start", "revoke", "interrupt"]
    );
}

#[test]
fn stale_root_and_activation_are_denied_before_acceptance() {
    let (s, h) = setup();
    let mut root = context();
    root.space.root = "other".into();
    let mut epoch = context();
    epoch.activation += 1;
    for c in [root, epoch] {
        let action = ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "1".into(),
            text: "hello".into(),
            generation: 0,
        };
        assert!(dispatch_slot(s.clone(), h.clone(), c, action).is_err());
    }
    assert!(h.data.lock().unwrap().accepted.is_empty());
}

#[path = "chat_state_tests.rs"]
mod chat_state_tests;

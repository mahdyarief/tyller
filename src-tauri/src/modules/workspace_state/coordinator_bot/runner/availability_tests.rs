use super::*;

#[test]
fn missing_bridge_blocks_tool_turns_before_acceptance_but_not_manual_chat() {
    let (s, h) = setup();
    h.missing_bridge.store(true, SeqCst);
    h.mcp.store(true, SeqCst);
    let snapshot =
        || dispatch_slot(s.clone(), h.clone(), context(), ChatAction::Snapshot {}).unwrap();
    assert!(matches!(snapshot(), ChatReply::Snapshot{snapshot,..} if !snapshot.available));
    let action = ChatAction::SendMessage {
        images: vec![],
        choice_revision: None,
        request: "blocked".into(),
        text: "finish".into(),
        generation: 0,
    };
    let result = dispatch_slot(s.clone(), h.clone(), context(), action);
    assert!(matches!(result, Err(e) if e=="engine_unavailable"));
    assert!(h.data.lock().unwrap().records.is_empty());
    h.mcp.store(false, SeqCst);
    assert!(matches!(snapshot(), ChatReply::Snapshot{snapshot,..} if snapshot.available));
    send(&s, &h, "new", "finish");
    idle(&s);
    assert_eq!(h.data.lock().unwrap().starts.len(), 1);
}

#[test]
fn launch_failures_record_only_known_steps() {
    for (input, expected) in [
        ("launch failure", "engine_bridge_spawn"),
        ("unknown failure", "engine_launch_failed"),
    ] {
        let (s, h) = setup();
        send(&s, &h, "1", input);
        idle(&s);
        assert!(
            matches!(&h.data.lock().unwrap().records.last().unwrap().item, ChatItem::Turn {state:TurnState::Failed,reason:Some(reason),..} if reason==expected)
        );
    }
}

#[test]
fn full_turn_requires_terminal_input_again_after_queue_answer_and_restore() {
    let (slot, h) = setup();
    let mut guard = slot.lock().unwrap();
    let w = guard.as_mut().unwrap();
    let mut c = context();
    c.caller = Caller::Browser(crate::modules::web_remote::access::AccessScope {
        device_id: "device".into(),
        grant_epoch: 1,
        space_ids: ["space".into()].into(),
        tab: "tab".into(),
        session_id: "session".into(),
        document_id: "document".into(),
    });
    w.apply(
        &*h,
        c,
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "queued".into(),
            text: "check".into(),
            generation: 0,
        },
    )
    .unwrap();
    let mut job = w.queue.pop_front().unwrap();
    assert!(job.authorized(&*h));
    job.policy.full = true;
    assert!(!job.authorized(&*h));
    job.continuing = true;
    assert!(!job.authorized(&*h));
    job.restored = true;
    assert!(!job.authorized(&*h));
}

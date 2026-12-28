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

use super::*;
#[test]
fn freebuff_is_a_synced_choice_with_no_automated_input() {
    let (s, h) = setup();
    h.mcp.store(true, SeqCst);
    let select = |model| ChatAction::SetChoice {
        engine: ChatEngine::Freebuff,
        generation: 0,
        revision: 0,
        model,
    };
    assert!(apply(&s, &h, select(Some("invalid".into()))).is_err());
    apply(&s, &h, select(None)).unwrap();
    for id in ["queued", "wake/report"] {
        run(&s, &h, 1, id);
        let ChatReply::Snapshot { snapshot, .. } = apply(&s, &h, ChatAction::Snapshot {}).unwrap()
        else {
            panic!()
        };
        assert_eq!(snapshot.engine, ChatEngine::Freebuff);
    }
    let d = h.data.lock().unwrap();
    assert_eq!(d.accepted.len(), 2);
    assert!(d.starts.is_empty() && d.calls.is_empty());
    assert_eq!(
        d.records
            .iter()
            .filter(|r| matches!(
                r.item,
                ChatItem::Turn {
                    state: TurnState::Cancelled,
                    ..
                }
            ))
            .count(),
        2
    );
}

#[test]
fn freebuff_retains_messages_and_reports_through_reconnect_without_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = switch_fixture(path);
    queue(&mut w, path, "running").unwrap();
    let first = w.queue.pop_front().unwrap();
    w.state(&first.key.turn, TurnState::Running, None).unwrap();
    w.active = Some(Active {
        key: first.key.clone(),
        stopped: false,
    });
    w.refresh().unwrap();
    queue(&mut w, path, "queued").unwrap();
    choose(&mut w, path, ChatEngine::Freebuff, None).unwrap();
    assert!(w.active.is_some() && w.queue.is_empty());
    w.state(&first.key.turn, TurnState::Completed, None)
        .unwrap();
    drop(w);
    let mut w = reopen(path);
    assert_eq!(w.selection.engine, ChatEngine::Freebuff);
    w.append(
        None,
        ChatItem::Worker {
            run: "worker".into(),
            task: None,
            summary: "report".into(),
        },
        Durability::Sync,
    )
    .unwrap();
    w.refresh().unwrap();
    queue(&mut w, path, "arrived").unwrap();
    assert!(w.queue.is_empty());
    drop(w);
    let mut w = reopen(path);
    let records = w.journal.page(None).unwrap().records;
    assert_eq!(
        records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::User { .. }))
            .count(),
        3
    );
    assert!(records
        .iter()
        .any(|r| matches!(r.item, ChatItem::Worker { .. })));
    assert!(!records
        .iter()
        .any(|r| matches!(r.item, ChatItem::EffectStarted { .. })));
    assert_eq!(w.selection.engine, ChatEngine::Freebuff);
    assert!(matches!(
        choose(&mut w, path, registry::fixture::ENTRY.id, None).unwrap(),
        ChatReply::Preview { .. }
    ));
}

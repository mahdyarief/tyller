use super::*;

fn clear(s: &Slot, h: &Arc<Fake>, generation: u64) -> Result<ChatReply, String> {
    dispatch_slot(
        s.clone(),
        h.clone(),
        context(),
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation,
            request: "clear".into(),
            text: "/CLEAR ".into(),
        },
    )
}

#[test]
fn clear_drops_the_handover_and_every_engine_checkpoint() {
    for engine in std::iter::once(ChatEngine::Codex).chain(alternatives()) {
        let (s, h) = setup();
        h.data.lock().unwrap().rules = "project instructions".into();
        send(&s, &h, "one", "finish");
        idle(&s);
        let generation = u64::from(engine != ChatEngine::Codex);
        if generation == 1 {
            let ChatReply::Preview { review, full, .. } = dispatch_slot(
                s.clone(),
                h.clone(),
                context(),
                ChatAction::SelectEngine {
                    engine,
                    generation: 0,
                },
            )
            .unwrap() else {
                panic!()
            };
            assert!(full.contains("answer"));
            dispatch_slot(
                s.clone(),
                h.clone(),
                context(),
                ChatAction::ConfirmEngine {
                    generation: 0,
                    engine,
                    review,
                    sharing: Sharing::Full,
                },
            )
            .unwrap();
        }
        for request in ["two", "three"] {
            assert!(matches!(
                clear(&s, &h, generation),
                Ok(ChatReply::Changed { .. })
            ));
            idle(&s);
            dispatch_slot(
                s.clone(),
                h.clone(),
                context(),
                ChatAction::SendMessage {
                    generation,
                    request: request.into(),
                    text: "finish".into(),
                    images: vec![],
                    choice_revision: None,
                },
            )
            .unwrap();
            idle(&s);
            let data = h.data.lock().unwrap();
            let (actual, prompt) = data.starts.last().unwrap();
            assert_eq!(*actual, engine);
            for value in ["approved note", "project instructions", "open ticket"] {
                assert!(prompt.contains(value), "{prompt}");
            }
            assert!(
                !prompt.contains(r#""finish""#) && !prompt.contains(r#""answer""#),
                "{prompt}"
            );
            assert_eq!(data.resumes.last(), Some(&None));
        }
        assert_eq!(h.data.lock().unwrap().starts.len(), 3);
    }
}

#[test]
fn clear_refuses_running_and_queued_messages() {
    let (s, h) = setup();
    send(&s, &h, "1", "/clear later");
    wait_for("engine start", || {
        h.data.lock().unwrap().calls.contains(&"start")
    });
    assert_eq!(clear(&s, &h, 0).err().as_deref(), Some("turn_busy"));
    send(&s, &h, "2", "finish");
    assert_eq!(clear(&s, &h, 0).err().as_deref(), Some("turn_busy"));
    h.revoked.store(true, SeqCst);
    idle(&s);
    assert!(clear(&s, &h, 0).is_err());
    assert!(!h
        .data
        .lock()
        .unwrap()
        .records
        .iter()
        .any(|r| matches!(r.item, ChatItem::NewConversation)));
}

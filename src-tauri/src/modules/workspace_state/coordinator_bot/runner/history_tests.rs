use super::*;

#[test]
fn old_decision_is_searchable_but_recent_correction_stays_visible_after_restart() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let mut w = reopen(p);
    let h = Fake::default();
    h.mcp.store(true, SeqCst);
    for n in 0..63 {
        let input = match n {
            1 => "Decision: green paint",
            62 => "Correction: blue paint replaces green",
            _ => "ordinary progress",
        };
        let j = start(&mut w, &h, p, &format!("r{n}"), input);
        if n == 1 {
            assert!(!j.extra.contains("history_read"));
        }
        finish(&mut w, j);
    }
    drop(w);
    let mut w = reopen(p);
    let j = start(&mut w, &h, p, "later", "current input");
    assert!(j.extra.contains("Correction: blue paint"));
    assert!(!j.extra.contains("Decision: green paint"));
    assert_eq!(j.extra.matches("history_read").count(), 1);
    let hits = w.history(json!({"query":"PAINT"})).unwrap();
    assert_eq!(
        hits["messages"][0]["text"],
        "Correction: blue paint replaces green"
    );
    assert_eq!(hits["messages"][1]["text"], "Decision: green paint");
    let seq = &hits["messages"][1]["seq"];
    assert_eq!(
        w.history(json!({"seq":seq})).unwrap()["messages"][0]["text"],
        "Decision: green paint"
    );
    let newest = w.history(json!({})).unwrap();
    assert_eq!(newest["messages"].as_array().unwrap().len(), 5);
    assert!(!newest.to_string().contains("current input"));
    let before = &newest["before"];
    let older = w.history(json!({"before":before})).unwrap();
    assert!(older["messages"][0]["seq"].as_u64() < before.as_u64());
    finish(&mut w, j);
    h.mcp.store(false, SeqCst);
    let j = start(&mut w, &h, p, "offline", "missing tool");
    assert!(!j.extra.contains("history_read"));
    finish(&mut w, j);
    w.new_conversation(&fresh(p)).unwrap();
    drop(w);
    let mut w = reopen(p);
    let j = start(&mut w, &h, p, "clean", "new conversation");
    assert!(!j.extra.contains("paint"));
    for args in [
        json!({"seq":seq}),
        json!({"query":"paint"}),
        json!({"before":99999}),
    ] {
        assert_eq!(w.history(args).unwrap()["messages"], json!([]));
    }
}

#[test]
fn switching_shares_only_the_approved_preview_and_never_unlocks_older_records() {
    for sharing in [
        Sharing::Full,
        Sharing::WithoutNotes,
        Sharing::Empty,
        Sharing::EmptyWithoutMemory,
    ] {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let mut w = reopen(p);
        let h = Fake::default();
        h.mcp.store(true, SeqCst);
        let j = start(&mut w, &h, p, "a", "Earlier decision");
        let seq = j.seq;
        call(&mut w, "remember", json!({"fact":"remembered detail"})).unwrap();
        finish(&mut w, j);
        let ChatReply::Preview { review, .. } =
            w.preview(&h, &fresh(p), ChatEngine::Claude, None).unwrap()
        else {
            panic!()
        };
        let history = matches!(sharing, Sharing::Full | Sharing::WithoutNotes);
        let memory = matches!(sharing, Sharing::Full | Sharing::Empty);
        w.confirm(&h, &fresh(p), ChatEngine::Claude, &review, sharing)
            .unwrap();
        let j = start(&mut w, &h, p, "b", "Next question");
        assert_eq!(j.extra.contains("Earlier decision"), history);
        assert_eq!(j.extra.contains("remembered detail"), memory);
        assert!(!j.extra.contains("history_read"));
        assert_eq!(
            w.history(json!({"seq":seq})).unwrap()["messages"],
            json!([])
        );
        finish(&mut w, j);
        drop(w);
        let mut w = reopen(p);
        let _j = start(&mut w, &h, p, "c", "Continue");
        let past = w.history(json!({})).unwrap().to_string();
        assert!(!past.contains("Earlier decision") && !past.contains("remembered detail"));
        assert!(past.contains("Next question"));
    }
}

#[test]
fn forgotten_memory_also_cuts_lookup() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let mut w = reopen(p);
    let h = Fake::default();
    let j = start(&mut w, &h, p, "a", "Remember indigo");
    call(&mut w, "remember", json!({"fact":"indigo"})).unwrap();
    finish(&mut w, j);
    let j = start(&mut w, &h, p, "b", "forget indigo");
    call(&mut w, "forget", json!({"fact":"indigo"})).unwrap();
    finish(&mut w, j);
    drop(w);
    let mut w = reopen(p);
    let _j = start(&mut w, &h, p, "c", "read");
    assert_eq!(
        w.history(json!({"query":"indigo"})).unwrap()["messages"],
        json!([])
    );
}

#[test]
fn queued_input_can_read_the_previous_reply_but_not_the_live_or_next_turn() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let mut w = reopen(p);
    let h = Fake::default();
    let j = start(&mut w, &h, p, "first", "first question");
    for request in ["second", "third"] {
        w.apply(
            &h,
            fresh(p),
            ChatAction::SendMessage {
                images: vec![],
                choice_revision: None,
                request: request.into(),
                text: request.into(),
                generation: w.change.generation,
            },
        )
        .unwrap();
    }
    let reply = |text: &str| ChatItem::Assistant {
        batch: None,
        text: text.into(),
        partial: false,
        truncated: false,
        shape: None,
    };
    w.append(Some(&j.key.turn), reply("previous reply"), Durability::Sync)
        .unwrap();
    finish(&mut w, j);
    let mut next = w.queue.pop_front().unwrap();
    w.prepare(&h, &mut next).unwrap();
    w.state(&next.key.turn, TurnState::Running, None).unwrap();
    w.append(
        Some(&next.key.turn),
        reply("current reply"),
        Durability::Sync,
    )
    .unwrap();
    let results = w.history(json!({"before":999999})).unwrap();
    assert_eq!(results["messages"].as_array().unwrap().len(), 2);
    assert_eq!(results["messages"][0]["text"], "previous reply");
    assert_eq!(results["messages"][1]["text"], "first question");
}

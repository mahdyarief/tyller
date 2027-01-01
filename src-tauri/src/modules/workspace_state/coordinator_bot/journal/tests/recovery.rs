use super::*;

#[test]
fn restart_at_each_boundary() {
    for stop in 0..=5 {
        let f = Fixture::new();
        let mut j = f.open();
        f.send(&mut *j, "hello").unwrap();
        let events = [
            state(Running),
            ChatItem::EffectStarted {
                operation: "start".into(),
            },
            answer("visible", true),
            ChatItem::EffectEnded {
                receipt: None,
                operation: "start".into(),
                success: true,
            },
            state(Completed),
        ];
        for item in events.into_iter().take(stop) {
            j.append(record(item), Durability::Checkpoint).unwrap();
        }
        drop(j);
        for _ in 0..2 {
            let mut j = f.open();
            let recovered = j.recover().unwrap();
            assert_eq!(!recovered.queued.is_empty(), stop == 0);
            assert_eq!(!recovered.uncertain.is_empty(), (1..5).contains(&stop));
            let snap = j.snapshot(8).unwrap();
            assert!(!snap.available && !snap.read_only);
            assert!(snap.active_turn.is_none());
            assert_eq!(snap.change.activation_epoch, 8);
            assert_eq!(
                snap.page
                    .records
                    .iter()
                    .any(|r| matches!(&r.item,ChatItem::Assistant{text,..} if text=="visible")),
                stop >= 3
            );
        }
    }
}

#[test]
fn torn_tail_and_uncommitted_input() {
    let f = Fixture::new();
    f.send(&mut *f.open(), "hello").unwrap();
    let path = f.segment();
    let data = fs::read(&path).unwrap();
    fs::write(&path, &data[..data.len() - 3]).unwrap();
    let mut j = f.open();
    assert!(j.page(None).unwrap().records.is_empty());
    assert!(!f.send(&mut *j, "new").unwrap().duplicate);
    drop(j);
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(b"{")
        .unwrap();
    let mut j = f.open();
    assert!(f.send(&mut *j, "new").unwrap().duplicate);
    assert!(!j.recover().unwrap().read_only);
}

#[test]
fn corrupt_interior_is_read_only() {
    let f = Fixture::new();
    let mut j = f.running();
    append(&mut *j, answer("visible", true));
    append(&mut *j, state(Completed));
    drop(j);
    let path = f.segment();
    let data = fs::read_to_string(&path)
        .unwrap()
        .replace("visible", "damaged");
    fs::write(path, data).unwrap();
    let mut j = f.open();
    assert!(j.recover().unwrap().read_only);
    assert_eq!(j.page(None).unwrap().records.len(), 3);
    assert!(j.append(record(state(Failed)), Durability::Sync).is_err());
}

#[test]
fn checkpoints_and_generation_survive_index_loss() {
    let f = Fixture::new();
    let mut j = f.open();
    for n in 0..INDEX_TURNS {
        let t = n.to_string();
        let mut key = f.key.clone();
        key.turn = t.clone();
        j.accept(&t, "text", &key, "desktop", ChatEngine::Codex, None)
            .unwrap();
        let mut r = record(state(Cancelled));
        r.turn = Some(t);
        j.append(r, Durability::Sync).unwrap();
    }
    let path = f.dir().join("index.json");
    let index: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(index["requests"].as_object().unwrap().len(), INDEX_TURNS);
    append(
        &mut *j,
        ChatItem::EngineChanged {
            effort: None,
            generation: 2,
            handover: None,
        },
    );
    drop(j);
    for corrupt in [false, true] {
        if corrupt {
            fs::write(&path, "bad").unwrap()
        } else {
            fs::remove_file(&path).unwrap()
        }
        let mut j = f.open();
        assert_eq!(j.recover().unwrap().generation, 2);
        assert!(f.send(&mut *j, "old").is_err());
        assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).is_ok());
    }
}

#[test]
fn only_a_terminal_record_can_carry_bounded_stats_across_reopen() {
    for (next, output, ok) in [
        (AwaitingApproval, 10, false),
        (Completed, u32::MAX, false),
        (Completed, 10, true),
    ] {
        let f = Fixture::new();
        let mut j = f.running();
        let stats = ReplyStats {
            output,
            input: Some(22),
            cached: Some(8),
            total: None,
            model_ms: Some(2300),
        };
        let item = ChatItem::Turn {
            state: next,
            reason: None,
            context: None,
            stats: Some(stats),
        };
        assert_eq!(j.append(record(item), Durability::Sync).is_ok(), ok);
        drop(j);
        if ok {
            let snap = f.open().snapshot(1).unwrap();
            assert!(
                matches!(snap.page.records.last().unwrap().item,ChatItem::Turn{stats:Some(s),..} if s==stats)
            );
        }
    }
}

#[test]
fn context_survives_reopen_without_spend_and_rejects_invalid_windows() {
    for (used, ok) in [(0, false), (100, true), (201, false)] {
        let f = Fixture::new();
        let mut j = f.running();
        let context = TurnContext {
            window: Some(ContextWindow {
                used,
                size: 200,
                categories: vec![],
            }),
            compactions: vec![ContextCompaction {
                before: Some(180),
                after: None,
            }],
        };
        let item = ChatItem::Turn {
            state: Completed,
            reason: None,
            stats: None,
            context: Some(context.clone()),
        };
        assert_eq!(j.append(record(item), Durability::Sync).is_ok(), ok);
        drop(j);
        if ok {
            let snap = f.open().snapshot(1).unwrap();
            assert!(
                matches!(&snap.page.records.last().unwrap().item,ChatItem::Turn{context:Some(c),..} if *c==context)
            );
        }
    }
}

#[test]
fn a_silence_stop_continues_itself_and_an_older_stop_still_loads() {
    for (stored, automatic) in [(None, false), (Some("engine_silent"), true)] {
        let f = Fixture::new();
        let mut j = f.running();
        // An unfinished action must not replace the reason of a silence stop.
        if stored.is_some() {
            append(
                &mut *j,
                ChatItem::EffectStarted {
                    operation: "task_update task #7".into(),
                },
            );
        }
        append(
            &mut *j,
            ChatItem::Turn {
                state: Uncertain,
                reason: stored.map(Into::into),
                stats: None,
                context: None,
            },
        );
        drop(j);
        let mut j = f.open();
        assert!(!j.recover().unwrap().read_only);
        assert_eq!(j.interruption().unwrap().unwrap().automatic, automatic);
        let snap = j.snapshot(1).unwrap();
        assert_eq!(snap.state, Some(Uncertain));
        assert!(matches!(&snap.page.records.last().unwrap().item,
            ChatItem::Turn { reason, .. } if reason.as_deref() == stored));
    }
}

/// The Coordinator reads the refusal, does what is missing elsewhere and closes again.
#[test]
fn a_refused_task_update_may_be_sent_again_unchanged() {
    let f = Fixture::new();
    let _j = f.running();
    let args = serde_json::json!({"task":1,"revision":1,"status":"done"});
    let send = |answer: Result<serde_json::Value, String>| {
        receipts::once(&f.workspace, &f.key, "task_update", &args, || answer)
    };
    let refused = send(Err("phase_open: Send summary".into()));
    assert!(refused.unwrap_err().starts_with("phase_open"));
    let done = serde_json::json!({"task":1,"revision":2,"status":"done"});
    assert_eq!(send(Ok(done.clone())), Ok(done.clone()));
    // One that was saved is only read again.
    assert_eq!(send(Err("applied twice".into())), Ok(done));
}

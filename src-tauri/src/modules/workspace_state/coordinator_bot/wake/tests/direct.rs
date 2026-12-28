use super::*;

#[test]
fn file_read_reaches_the_chat_snapshot_and_leaves_review_on_every_exit() {
    for outcome in ["allow", "deny", "expiry", "stop", "exit"] {
        if matches!(outcome, "allow" | "deny") {
            if let Err(reason) = policy::capability() {
                policy::assert_disabled(reason);
                continue;
            }
        }
        let (dir, mut c, _, h) = setup(false);
        c.space.root = dir.path().to_str().unwrap().into();
        std::fs::create_dir(dir.path().join("IDrouter")).unwrap();
        std::fs::write(dir.path().join("IDrouter/README.md"), "test").unwrap();
        let mut w = open(&c);
        let caller = || Context {
            space: c.space.clone(),
            workspace: c.workspace.clone(),
            activation: 1,
            caller: Caller::Desktop("main".into()),
        };
        w.submit(
            &*h,
            caller(),
            ChatAction::SendMessage {
                generation: 1,
                choice_revision: None,
                request: "read".into(),
                text: "read".into(),
                images: vec![],
            },
        )
        .unwrap();
        let key = w.queue.pop_front().unwrap().key;
        w.state(&key.turn, TurnState::Running, None).unwrap();
        w.active = Some(Active {
            key: key.clone(),
            stopped: false,
        });
        let slot = Arc::new(Mutex::new(Some(w)));
        SPACES
            .lock()
            .unwrap()
            .insert(c.space.id.clone(), slot.clone());
        let allowed = policy::exercise_read(&c, &key, |row| {
            let mut lock = slot.lock().unwrap();
            let w = lock.as_mut().unwrap();
            let (
                ChatReply::Snapshot {
                    snapshot,
                    policy_access,
                    ..
                },
                _,
            ) = w.apply(&*h, caller(), ChatAction::Snapshot {}).unwrap()
            else {
                panic!()
            };
            assert_eq!(snapshot.state, Some(TurnState::AwaitingApproval));
            assert!(snapshot.page.records.iter().any(|r|
                matches!(&r.item, ChatItem::Tool{name,summary,..} if name=="file_read" && summary.contains("Awaiting approval"))));
            assert_eq!(policy_access, Some(true));
            w.submit(
                &*h,
                caller(),
                ChatAction::SendMessage {
                    generation: 1,
                    choice_revision: None,
                    request: "queued".into(),
                    text: "next".into(),
                    images: vec![],
                },
            )
            .unwrap();
            assert_eq!(
                w.journal.snapshot(1).unwrap().state,
                Some(TurnState::AwaitingApproval)
            );
            assert!(row
                .detail
                .contains(&format!("{}/IDrouter/README.md", c.space.root)));
            assert_eq!(policy::pending_actions(&c.space.id, 1), 1);
            match outcome {
                "allow" | "deny" => {
                    w.apply(
                        &*h,
                        caller(),
                        ChatAction::Policy {
                            generation: 1,
                            edit: PolicyEdit::Decide {
                                id: row.id.clone(),
                                choice: if outcome == "allow" {
                                    PolicyChoice::Once
                                } else {
                                    PolicyChoice::Deny
                                },
                            },
                        },
                    )
                    .unwrap();
                }
                "stop" => {
                    w.apply(
                        &*h,
                        caller(),
                        ChatAction::Stop {
                            turn: key.turn.clone(),
                            generation: 1,
                        },
                    )
                    .unwrap();
                }
                "exit" => {
                    w.stop(&*h).unwrap();
                    w.state(&key.turn, TurnState::Uncertain, None).unwrap();
                    w.active = None;
                }
                _ => {}
            }
        });
        SPACES.lock().unwrap().remove(&c.space.id);
        assert_eq!(allowed, outcome == "allow");
        assert_eq!(policy::pending_actions(&c.space.id, 1), 0);
        let lock = slot.lock().unwrap();
        let snapshot = lock.as_ref().unwrap().journal.snapshot(1).unwrap();
        assert_eq!(
            snapshot.state,
            Some(if outcome == "exit" {
                TurnState::Uncertain
            } else {
                TurnState::Running
            })
        );
    }
}

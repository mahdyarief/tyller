use super::*;

#[test]
fn failed_spawn_keeps_the_preview_for_the_same_owner_and_unchanged_access_only() {
    for full in [false, true] {
        let f = Fixture::new();
        if full {
            for marker in ["full", "terminal"] {
                fs::write(f.dir.path().join(marker), "").unwrap();
            }
        }
        let (side, preview) = confirm_side(&f, false);
        fs::remove_file(f.dir.path().join("chats")).unwrap();
        let ChatReply::Accepted { turn, .. } =
            call(&f, &side, false, next_send("missing")).unwrap()
        else {
            panic!()
        };
        reopen(&f);
        assert!(snapshot(&f, &side).page.records.iter().any(|r| {
            r.turn.as_ref() == Some(&turn)
                && matches!(&r.item, ChatItem::Turn {
                    state: TurnState::Failed, reason, ..
                } if reason.as_deref() == Some("engine_spawn_failed"))
        }));
        fs::write(f.dir.path().join("chats"), "").unwrap();
        assert!(!next_context(&f, BASE, "other").contains(FACT));
        assert_eq!(
            call(&f, &side, true, next_send("another")).err().as_deref(),
            Some("context_review_required")
        );
        reopen(&f);
        assert_eq!(f.starts.load(SeqCst), 3);
        assert_eq!(next_context(&f, &side, "retry"), preview);
        reopen(&f);
        assert!(!next_context(&f, &side, "later").contains(FACT));
    }
}

fn on_device(
    f: &Arc<Fixture>,
    chat: &str,
    device: &str,
    action: ChatAction,
) -> Result<ChatReply, String> {
    let mut c = f.context(true);
    let Caller::Browser(scope) = &mut c.caller else {
        panic!()
    };
    scope.device_id = device.into();
    dispatch_in(f.slot.clone(), f.clone(), c, action, Some(chat.into()))
}

fn required(f: &Arc<Fixture>, chat: &str, device: &str) -> bool {
    let ChatReply::Snapshot { snapshot, .. } =
        on_device(f, chat, device, ChatAction::Snapshot {}).unwrap()
    else {
        panic!()
    };
    snapshot.chats.unwrap().review_required.unwrap_or(false)
}

fn preview(f: &Arc<Fixture>, chat: &str, device: &str) -> Result<(String, String), String> {
    let s = snapshot(f, chat);
    let action = ChatAction::SetChoice {
        generation: s.change.generation,
        revision: s.change.revision,
        engine: s.engine,
        model: None,
        effort: None,
        choice_revision: None,
    };
    let ChatReply::Preview {
        review,
        empty_without_memory,
        ..
    } = on_device(f, chat, device, action)?
    else {
        panic!()
    };
    Ok((review, empty_without_memory.unwrap()))
}

#[test]
fn only_the_latest_explicit_review_can_replace_an_unused_approval() {
    for full in [false, true] {
        let f = Fixture::new();
        let dir = f.dir.path();
        if full {
            fs::write(dir.join("full"), "").unwrap();
        }
        let (chat, _) = confirm_side(&f, false);
        let before = snapshot(&f, &chat);
        fs::write(dir.join("missing-codex"), "").unwrap();
        assert_eq!(
            f.catalog().into_iter().filter(|e| f.available(*e)).count(),
            1
        );
        assert_eq!(before.chats.unwrap().review_required, None);
        assert!(!required(&f, BASE, "phone"));
        assert!(required(&f, &chat, "phone"));
        let confirm = |device, review| {
            on_device(
                &f,
                &chat,
                device,
                ChatAction::ConfirmEngine {
                    engine: before.engine,
                    generation: 2,
                    sharing: Sharing::EmptyWithoutMemory,
                    review,
                },
            )
        };
        if full {
            assert_eq!(
                preview(&f, &chat, "phone").unwrap_err(),
                "terminal_input_required"
            );
            fs::write(dir.join("terminal"), "").unwrap();
        }
        let (old, _) = preview(&f, &chat, "phone").unwrap();
        reopen(&f);
        assert!(confirm("phone", old).is_err());
        let (first, _) = preview(&f, &chat, "phone").unwrap();
        let (second, empty) = preview(&f, &chat, "tablet").unwrap();
        assert!(confirm("phone", first).is_err());
        assert!(confirm("phone", second.clone()).is_err());
        f.revoked.store(true, SeqCst);
        assert!(confirm("tablet", second.clone()).is_err());
        f.revoked.store(false, SeqCst);
        if full {
            fs::remove_file(dir.join("terminal")).unwrap();
            assert!(confirm("tablet", second.clone()).is_err());
            fs::write(dir.join("terminal"), "").unwrap();
        }
        assert_eq!(snapshot(&f, &chat).change.revision, before.change.revision);
        confirm("tablet", second.clone()).unwrap();
        assert!(confirm("tablet", second).is_err());
        reopen(&f);
        assert_eq!(f.starts.load(SeqCst), 1);
        assert!(required(&f, &chat, "phone"));
        assert!(!required(&f, &chat, "tablet"));
        let submit = |device| {
            let mut action = next_send("new");
            let ChatAction::SendMessage { generation, .. } = &mut action else {
                panic!()
            };
            *generation = 3;
            on_device(&f, &chat, device, action)
        };
        let revision = snapshot(&f, &chat).change.revision;
        assert_eq!(
            submit("phone").err().as_deref(),
            Some("context_review_required")
        );
        assert_eq!(snapshot(&f, &chat).change.revision, revision);
        let ChatReply::Accepted { turn, .. } = submit("tablet").unwrap() else {
            panic!()
        };
        reopen(&f);
        assert_eq!(fs::read_to_string(dir.join(&turn)).unwrap(), empty);
        assert!(!empty.contains(FACT));
        assert_eq!(snapshot(&f, &chat).state, Some(TurnState::Completed));
        assert!(matches!(submit("tablet"),Ok(ChatReply::Accepted{turn:t,..}) if t==turn));
        reopen(&f);
        assert!(!required(&f, &chat, "phone"));
        assert_eq!(f.starts.load(SeqCst), 2);
    }
}

#[test]
fn abandoning_a_new_review_leaves_the_original_approval_intact() {
    let f = Fixture::new();
    let (chat, approved) = confirm_side(&f, false);
    let (review, _) = preview(&f, &chat, "phone").unwrap();
    assert!(required(&f, &chat, "phone"));
    assert_eq!(next_context(&f, &chat, "original"), approved);
    let s = snapshot(&f, &chat);
    assert!(on_device(
        &f,
        &chat,
        "phone",
        ChatAction::ConfirmEngine {
            engine: s.engine,
            generation: 2,
            sharing: Sharing::Full,
            review
        }
    )
    .is_err());
    assert!(!required(&f, &chat, "phone"));
    assert_eq!(f.starts.load(SeqCst), 2);
}

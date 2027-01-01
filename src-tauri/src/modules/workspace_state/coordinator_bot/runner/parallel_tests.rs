use super::*;

fn wait_for(f: &Arc<Fixture>, chat: &str, turn: &str, state: TurnState) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if snapshot(f, chat).page.records.iter().any(|r| {
            r.turn.as_deref() == Some(turn)
                && matches!(r.item,ChatItem::Turn{state:s,..} if s==state)
        }) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn parallel_engines_b_finishes_before_a_is_released() {
    let f = Fixture::new();
    let a = f.send(false, "left", "hold");
    f.streaming();
    let side = create(&f);
    let b = sent(&f, &side, true, "right", "finish");
    let completed = wait_for(&f, &side, &b, TurnState::Completed);
    let left = snapshot(&f, BASE);
    let right = snapshot(&f, &side);
    let starts = f.starts.load(SeqCst);
    call(
        &f,
        BASE,
        false,
        ChatAction::Stop {
            generation: 1,
            turn: a.clone(),
        },
    )
    .unwrap();
    f.idle();
    assert!(
        completed,
        "B did not finish before A was released: starts={starts}, B state={:?}",
        right.state
    );
    assert_eq!(left.active_turn.as_deref(), Some(a.as_str()));
    assert_eq!(left.change.turn.as_ref(), Some(&a));
    assert!(right.change.turn.is_none());
    assert!(right.change.activity.is_none());
    assert_eq!(right.state, Some(TurnState::Completed));
    assert_eq!(starts, 2);
    assert!(wait_for(&f, BASE, &a, TurnState::Cancelled));
    reopen(&f);
    assert_eq!(snapshot(&f, &side).state, Some(TurnState::Completed));
    let c = f.context(false);
    let spent = journal::spent(&c.workspace, &c.space).unwrap();
    assert_eq!(spent.len(), 2);
    assert_eq!(spent[0].output, 13);
    assert!(spent[0].key.contains(&b));
    assert_eq!(spent[1].output, 7);
    assert!(spent[1].key.contains(&a));
}

pub(super) fn fill_and_create(f: &Arc<Fixture>) -> String {
    let second = create(f);
    sent(f, &second, false, "other", "finish");
    streaming(f, &second);
    let revision = snapshot(f, BASE).chats.unwrap().revision;
    let ChatReply::Located { chat_id } =
        call(f, BASE, false, ChatAction::CreateChat { revision }).unwrap()
    else {
        panic!()
    };
    chat_id
}
fn streaming(f: &Arc<Fixture>, chat: &str) {
    super::super::super::tests::wait_for("independent partial reply", || {
        snapshot(f, chat)
            .page
            .records
            .iter()
            .any(|r| matches!(&r.item,ChatItem::Assistant{text,partial:true,..} if text=="visible"))
    });
}

fn stop(turn: &str) -> ChatAction {
    ChatAction::Stop {
        turn: turn.to_string(),
        generation: 1,
    }
}

#[test]
fn busy_handoff_keeps_both_keys_and_runs_followers_in_acceptance_order() {
    let f = Fixture::new();
    let side = create(&f);
    let a = sent(&f, BASE, false, "a", "hold");
    streaming(&f, BASE);
    let b = sent(&f, &side, true, "b", "hold");
    streaming(&f, &side);
    let before = snapshot(&f, BASE);
    let engine = f
        .catalog()
        .into_iter()
        .find(|e| *e != before.engine)
        .unwrap();
    assert!(
        matches!(call(&f,BASE,false,ChatAction::SelectEngine{engine,generation:1}),Err(e) if e=="turn_busy")
    );
    assert!(matches!(call(&f,&side,false,send("clear","/clear")),Err(e) if e=="turn_busy"));
    assert!(call(&f, BASE, true, stop(&b)).is_err());
    let a2 = sent(&f, BASE, false, "a2", "finish");
    let b2 = sent(&f, &side, true, "b2", "finish");
    let cancel = sent(&f, BASE, false, "cancel", "finish");
    assert_eq!(f.starts.load(SeqCst), 2);
    call(
        &f,
        BASE,
        false,
        ChatAction::HandoffChat {
            target: side.clone(),
            revision: before.chats.unwrap().revision,
        },
    )
    .unwrap();
    assert!(call(&f, BASE, false, stop(&a)).is_err());
    let view = snapshot(&f, &side).chats.unwrap();
    let room = view.items.iter().find(|i| i.id == side).unwrap();
    assert_eq!(room.running, [&b, &a].map(Clone::clone));
    assert_eq!(room.pending, [&a2, &b2, &cancel].map(Clone::clone));
    call(&f, &side, false, stop(&cancel)).unwrap();
    call(&f, &side, false, stop(&a)).unwrap();
    assert!(wait_for(&f, &side, &a, TurnState::Cancelled));
    assert_eq!(snapshot(&f, &side).active_turn.as_ref(), Some(&b));
    assert_eq!(f.starts.load(SeqCst), 2);
    call(&f, &side, true, stop(&b)).unwrap();
    reopen(&f);
    let current = snapshot(&f, &side);
    assert!(!current.read_only);
    let done: Vec<_> = current
        .page
        .records
        .iter()
        .filter(|r| {
            matches!(
                r.item,
                ChatItem::Turn {
                    state: TurnState::Completed,
                    ..
                }
            )
        })
        .map(|r| r.turn.clone().unwrap())
        .collect();
    assert_eq!(done, [a2, b2]);
    assert_eq!(f.starts.load(SeqCst), 4);
    assert!(snapshot(&f, BASE)
        .page
        .records
        .iter()
        .all(|r| r.turn.is_none()));
}

#[test]
fn parallel_crash_waits_for_explicit_continuation_in_each_chat() {
    use super::super::restart_tests;
    let f = Fixture::new();
    if std::env::var("TYLLER_TEST_PHASE").as_deref() == Ok("parallel") {
        let side = create(&f);
        sent(&f, BASE, false, "left", "hold");
        streaming(&f, BASE);
        sent(&f, &side, true, "right", "hold");
        streaming(&f, &side);
        restart_tests::kill_self()
    }
    restart_tests::child(&f, "parallel");
    let left = snapshot(&f, BASE);
    assert_eq!(left.state, Some(TurnState::Uncertain));
    let side = left.chats.unwrap().items[1].id.clone();
    assert_eq!(snapshot(&f, &side).state, Some(TurnState::Uncertain));
    assert_eq!(f.starts.load(SeqCst), 0);
    for chat in [&side, BASE] {
        let view = snapshot(&f, chat);
        let turn = view
            .page
            .records
            .iter()
            .find_map(|r| r.turn.clone())
            .unwrap();
        call(
            &f,
            chat,
            false,
            ChatAction::ContinueReply {
                generation: 1,
                turn: turn.clone(),
            },
        )
        .unwrap();
        assert!(wait_for(&f, chat, &turn, TurnState::Completed));
        reopen(&f);
    }
    let bell = snapshot(&f, "latest").chats.unwrap();
    assert_eq!(bell.notices.len(), 2);
    assert_eq!(f.starts.load(SeqCst), 2);
}

#[test]
fn two_results_survive_reverse_completion_and_reopen() {
    let f = Fixture::new();
    let gate = fs::File::open(f.dir.path().join("fake")).unwrap();
    gate.lock().unwrap();
    let side = create(&f);
    let a = sent(&f, BASE, false, "left", "finish");
    streaming(&f, BASE);
    fs::write(f.dir.path().join("chats"), "").unwrap();
    let b = sent(&f, &side, true, "right", "Second");
    assert!(wait_for(&f, &side, &b, TurnState::Completed));
    assert!(!fs::read_to_string(f.dir.path().join(&b))
        .unwrap()
        .contains("visible"));
    drop(gate);
    reopen(&f);
    let bell = snapshot(&f, "latest").chats.unwrap();
    assert_eq!(bell.notices.len(), 2);
    for (room, records) in bell.notices {
        let record = records.last().unwrap();
        let expected = if room == BASE { &a } else { &b };
        assert_eq!(record.turn.as_ref(), Some(expected));
        assert!(
            matches!(call(&f,BASE,true,ChatAction::LocateTurn{seq:record.seq}),Ok(ChatReply::Located{chat_id}) if chat_id==room)
        );
    }
}

#[test]
fn revoked_browser_loses_only_its_process_and_receipt_while_desktop_keeps_working() {
    for full in [false, true] {
        let f = Fixture::new();
        if full {
            for file in ["full", "terminal"] {
                fs::write(f.dir.path().join(file), "").unwrap();
            }
        }
        let side = create(&f);
        let left = sent(&f, BASE, false, "left", "hold");
        streaming(&f, BASE);
        let right = sent(&f, &side, true, "right", "hold");
        streaming(&f, &side);
        let c = f.context(false);
        let claim = |turn: &str| {
            let key = TurnKey {
                turn: turn.into(),
                space: c.space.clone(),
                generation: 1,
                activation: 1,
            };
            let args = serde_json::json!({"requestId":"duplicate","title":"Report"});
            journal::receipts::once(&c.workspace, &key, "task_create", &args, || {
                Ok(serde_json::json!({"task":1}))
            })
        };
        assert_eq!(claim(&left).unwrap()["task"], 1);
        assert_eq!(claim(&right).unwrap_err(), "request_conflict");
        f.revoked.store(true, SeqCst);
        assert!(wait_for(&f, &side, &right, TurnState::Cancelled));
        assert!(call(&f, &side, true, ChatAction::Snapshot {}).is_err());
        assert_eq!(snapshot(&f, BASE).active_turn.as_ref(), Some(&left));
        assert_eq!(claim(&left).unwrap()["task"], 1);
        call(&f, BASE, false, stop(&left)).unwrap();
        f.idle();
        assert_eq!(f.starts.load(SeqCst), 2);
    }
}

#[test]
fn a_busy_chat_cannot_pin_the_free_slot_or_cancel_an_independent_turn() {
    let f = Fixture::new();
    let side = create(&f);
    let a = sent(&f, BASE, false, "a", "hold");
    streaming(&f, BASE);
    let a2 = sent(&f, BASE, true, "a2", "finish");
    let b = sent(&f, &side, true, "b", "hold");
    streaming(&f, &side);
    assert_eq!(
        snapshot(&f, BASE).chats.unwrap().items[0]
            .pending
            .as_slice(),
        std::slice::from_ref(&a2)
    );
    let mut stale = stop(&a);
    if let ChatAction::Stop { generation, .. } = &mut stale {
        *generation = 2;
    }
    assert!(call(&f, BASE, false, stale).is_err());
    call(&f, BASE, false, stop(&a)).unwrap();
    assert!(wait_for(&f, BASE, &a2, TurnState::Completed));
    let other = snapshot(&f, &side);
    assert_eq!(other.active_turn.as_ref(), Some(&b));
    assert_eq!(other.change.turn.as_ref(), Some(&b));
    call(&f, &side, true, stop(&b)).unwrap();
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 3);
}

fn crash_pair(f: &Arc<Fixture>, merge: bool) -> String {
    use super::super::restart_tests;
    if std::env::var("TYLLER_TEST_PHASE").as_deref() == Ok("pair") {
        let side = create(f);
        for (chat, phone) in [(BASE, false), (side.as_str(), true)] {
            sent(f, chat, phone, chat, "hold");
            streaming(f, chat);
        }
        if merge {
            let revision = snapshot(f, BASE).chats.unwrap().revision;
            call(
                f,
                BASE,
                false,
                ChatAction::HandoffChat {
                    revision,
                    target: side,
                },
            )
            .unwrap();
        }
        restart_tests::kill_self()
    }
    restart_tests::child(f, "pair");
    snapshot(f, BASE).chats.unwrap().items[1].id.clone()
}

#[test]
fn moved_replies_keep_distinct_owner_actions_until_each_has_finished() {
    let f = Fixture::new();
    let side = crash_pair(&f, true);
    let cuts = |id: &str| snapshot(&f, id).chats.unwrap().interruptions.unwrap();
    assert!(cuts(BASE).is_empty());
    let mut pending = cuts(&side);
    assert_eq!(pending.len(), 2);
    let follower = sent(&f, &side, false, "later", "finish");
    while let Some((turn, _, _)) = pending.pop() {
        let resume = |generation| ChatAction::ContinueReply {
            generation,
            turn: turn.clone(),
        };
        assert!(call(&f, BASE, false, resume(1)).is_err());
        assert!(call(&f, &side, false, resume(2)).is_err());
        call(&f, &side, false, resume(1)).unwrap();
        assert!(call(&f, &side, true, resume(1)).is_err());
        assert!(wait_for(&f, &side, &turn, TurnState::Completed));
        reopen(&f);
        assert_eq!(cuts(&side), pending);
    }
    assert!(wait_for(&f, &side, &follower, TurnState::Completed));
    assert_eq!(f.starts.load(SeqCst), 3);
}

#[test]
fn clear_waits_for_the_owner_and_does_not_block_an_independent_chat() {
    let f = Fixture::new();
    let side = crash_pair(&f, false);
    let before = snapshot(&f, &side);
    let turn = before.chats.unwrap().interruptions.unwrap()[0].0.clone();
    assert_eq!(
        call(&f, &side, true, send("clear", "/clear"))
            .err()
            .as_deref(),
        Some("continue_required")
    );
    assert_eq!(snapshot(&f, &side).change.revision, before.change.revision);
    reopen(&f);
    let revision = snapshot(&f, BASE).chats.unwrap().revision;
    let ChatReply::Located { chat_id: third } =
        call(&f, BASE, false, ChatAction::CreateChat { revision }).unwrap()
    else {
        panic!()
    };
    let independent = sent(&f, &third, true, "own", "finish");
    assert!(wait_for(&f, &third, &independent, TurnState::Completed));
    f.idle();
    call(
        &f,
        &side,
        false,
        ChatAction::ContinueReply {
            generation: 1,
            turn: turn.clone(),
        },
    )
    .unwrap();
    assert!(wait_for(&f, &side, &turn, TurnState::Completed));
    reopen(&f);
    call(&f, &side, true, send("clear", "/clear")).unwrap();
    let later = sent(&f, &side, false, "later", "finish");
    assert!(wait_for(&f, &side, &later, TurnState::Completed));
    assert_eq!(f.starts.load(SeqCst), 3);
}

#[test]
fn legacy_clear_marker_releases_the_queue_without_mixing_context() {
    let f = Fixture::new();
    let side = crash_pair(&f, false);
    let turn = snapshot(&f, &side).chats.unwrap().interruptions.unwrap()[0]
        .0
        .clone();
    f.slot
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .route_notice(format!("chat/clear/{side}"), "New conversation".into())
        .unwrap();
    let later = sent(&f, &side, false, "later", "fresh sentence");
    reopen(&f);
    fs::write(f.dir.path().join("chats"), "").unwrap();
    assert_eq!(
        snapshot(&f, &side).chats.unwrap().items[1]
            .pending
            .as_slice(),
        std::slice::from_ref(&later)
    );
    assert_eq!(f.starts.load(SeqCst), 0);
    call(
        &f,
        &side,
        false,
        ChatAction::ContinueReply {
            generation: 1,
            turn: turn.clone(),
        },
    )
    .unwrap();
    assert!(wait_for(&f, &side, &later, TurnState::Completed));
    reopen(&f);
    let extra = |t: &str| fs::read_to_string(f.dir.path().join(t)).unwrap();
    assert!(extra(&turn).contains("hold"));
    assert!(!extra(&turn).contains("fresh sentence"));
    assert!(!extra(&later).contains(&format!("Result {turn}")));
    assert!(snapshot(&f, &side)
        .chats
        .unwrap()
        .interruptions
        .unwrap()
        .is_empty());
    assert_eq!(f.starts.load(SeqCst), 2);
}

#[test]
fn withdrawing_a_waiting_continuation_keeps_both_decisions_and_the_writer() {
    let f = Fixture::new();
    let side = crash_pair(&f, true);
    let view = snapshot(&f, &side);
    let pending = view.chats.unwrap().interruptions.unwrap();
    let engine = f.catalog().into_iter().find(|e| *e != view.engine).unwrap();
    assert_eq!(
        call(
            &f,
            &side,
            false,
            ChatAction::SelectEngine {
                engine,
                generation: 1
            }
        )
        .err()
        .as_deref(),
        Some("continue_required")
    );
    let turn = pending[0].0.clone();
    let resume = || ChatAction::ContinueReply {
        generation: 1,
        turn: turn.clone(),
    };
    {
        let mut guard = f.slot.lock().unwrap();
        let w = guard.as_mut().unwrap();
        let mut send = |action| w.route(Some(side.clone()), &*f, f.context(false), action);
        send(resume()).unwrap();
        send(stop(&turn)).unwrap();
        assert!(!w.blocked);
    }
    reopen(&f);
    assert_eq!(
        snapshot(&f, &side).chats.unwrap().interruptions.unwrap(),
        pending
    );
    let mut guard = f.slot.lock().unwrap();
    let w = guard.as_mut().unwrap();
    w.route(Some(side.clone()), &*f, f.context(false), resume())
        .unwrap();
    w.state(&turn, TurnState::Running, Some("continuing".into()))
        .unwrap();
    w.mark_stopping(&turn).unwrap();
    w.state(&turn, TurnState::Cancelled, None).unwrap();
    drop(guard);
    reopen(&f);
    assert_eq!(
        snapshot(&f, &side).chats.unwrap().interruptions.unwrap(),
        pending[1..]
    );
}

#[test]
fn moved_interruption_keeps_its_decision_across_forget_and_a_clean_destination() {
    for forget in [false, true] {
        let f = Fixture::new();
        let side = crash_pair(&f, false);
        let cut = |room: &str| {
            snapshot(&f, room).chats.unwrap().interruptions.unwrap()[0]
                .0
                .clone()
        };
        let a = cut(BASE);
        let b = cut(&side);
        let resume = |turn: &String| ChatAction::ContinueReply {
            turn: turn.clone(),
            generation: 1,
        };
        let edit = |text: &str| {
            let c = f.context(false);
            let dir = journal::directory(&c.workspace, &c.space).unwrap();
            let revision = memory::Document::load(&dir, "index").unwrap().revision;
            call(
                &f,
                BASE,
                false,
                ChatAction::MemorySave {
                    generation: 1,
                    document: "index".into(),
                    revision,
                    text: text.into(),
                },
            )
            .unwrap();
        };
        edit("Violet727 saved preference");
        if forget {
            edit("");
        }
        fs::write(f.dir.path().join("chats"), "").unwrap();
        call(&f, &side, false, resume(&b)).unwrap();
        f.idle();
        assert!(wait_for(&f, &side, &b, TurnState::Completed));
        call(&f, &side, true, send("clear", "/clear")).unwrap();
        let revision = snapshot(&f, BASE).chats.unwrap().revision;
        call(
            &f,
            BASE,
            false,
            ChatAction::HandoffChat {
                revision,
                target: side.clone(),
            },
        )
        .unwrap();
        let later = sent(&f, &side, true, "later", "future text");
        reopen(&f);
        assert_eq!(cut(&side), a);
        assert!(call(&f, BASE, false, resume(&a)).is_err());
        f.revoked.store(true, SeqCst);
        assert!(call(&f, &side, true, resume(&a)).is_err());
        assert_eq!(f.starts.load(SeqCst), 1);
        f.revoked.store(false, SeqCst);
        call(&f, &side, false, resume(&a)).unwrap();
        assert!(wait_for(&f, &side, &later, TurnState::Completed));
        reopen(&f);
        let extra = |turn: &str| fs::read_to_string(f.dir.path().join(turn)).unwrap();
        assert!(!extra(&a).contains("future text"));
        assert!(!extra(&a).contains(&format!("Result {b}")));
        assert!(!extra(&later).contains(&format!("Result {a}")));
        if forget {
            for t in [&a, &b, &later] {
                assert!(!extra(t).contains("Violet727"));
            }
        }
        assert!(snapshot(&f, &side)
            .chats
            .unwrap()
            .interruptions
            .unwrap()
            .is_empty());
        assert_eq!(f.starts.load(SeqCst), 3);
    }
}

#[test]
fn unavailable_agent_requires_explicit_queue_and_interruption_decisions_before_switch() {
    use super::super::restart_tests;
    let f = Fixture::new();
    if std::env::var("TYLLER_TEST_PHASE").as_deref() == Ok("end") {
        let side = create(&f);
        let a = sent(&f, BASE, false, "a", "hold");
        streaming(&f, BASE);
        sent(&f, &side, true, "b", "hold");
        streaming(&f, &side);
        let revision = snapshot(&f, BASE).chats.unwrap().revision;
        call(
            &f,
            BASE,
            false,
            ChatAction::HandoffChat {
                revision,
                target: side.clone(),
            },
        )
        .unwrap();
        sent(&f, &side, false, "later", "keep my queued message");
        let c = f.context(false);
        let key = TurnKey {
            turn: a,
            space: c.space,
            generation: 1,
            activation: 1,
        };
        let args = serde_json::json!({"requestId":"open","title":"Export"});
        let _ = journal::receipts::dispatch(&c.workspace, &key, "task_create", &args, |_| {
            fs::write(c.workspace.with_extension("issued"), b"once").unwrap();
            restart_tests::kill_self()
        });
        panic!()
    }
    restart_tests::child(&f, "end");
    let current = ChatEngine::Codex;
    let engine = ChatEngine::Claude;
    fs::write(f.dir.path().join(format!("missing-{}", current.id())), "").unwrap();
    let side = snapshot(&f, "latest").chats.unwrap().home;
    let view = || snapshot(&f, &side);
    let cuts = || view().chats.unwrap().interruptions.unwrap();
    let pending = cuts();
    assert_eq!(pending.len(), 2);
    assert!(pending
        .iter()
        .any(|b| b.2.as_deref() == Some("effect_uncertain")));
    assert!(!view().available);
    let queued = view().chats.unwrap().items[1].pending[0].clone();
    let end = |i: usize| ChatAction::EndReply {
        turn: pending[i].0.clone(),
        seq: pending[i].1,
        generation: 1,
    };
    assert!(call(&f, &side, false, end(0)).is_err());
    call(&f, &side, true, stop(&queued)).unwrap();
    reopen(&f);
    assert!(view()
        .page
        .records
        .iter()
        .any(|r| matches!(&r.item,ChatItem::User{text,..} if text=="keep my queued message")));
    assert!(call(
        &f,
        &side,
        false,
        ChatAction::ContinueReply {
            turn: pending[0].0.clone(),
            generation: 1
        }
    )
    .is_err());
    assert!(call(
        &f,
        &side,
        false,
        ChatAction::EndReply {
            turn: pending[0].0.clone(),
            seq: pending[1].1,
            generation: 1
        }
    )
    .is_err());
    assert!(call(&f, BASE, false, end(0)).is_err());
    f.revoked.store(true, SeqCst);
    assert!(call(&f, &side, true, end(0)).is_err());
    f.revoked.store(false, SeqCst);
    fs::write(f.dir.path().join("full"), "").unwrap();
    let phone_access = || {
        let ChatReply::Snapshot { snapshot, .. } =
            call(&f, &side, true, ChatAction::Snapshot {}).unwrap()
        else {
            panic!()
        };
        snapshot.chats.unwrap().end_generation
    };
    assert_eq!(phone_access(), None);
    assert!(call(&f, &side, true, end(0)).is_err());
    call(&f, &side, false, end(0)).unwrap();
    assert!(call(&f, &side, false, end(0)).is_err());
    let pick = || {
        call(
            &f,
            &side,
            false,
            ChatAction::SelectEngine {
                generation: 1,
                engine,
            },
        )
    };
    assert_eq!(pick().err().as_deref(), Some("continue_required"));
    reopen(&f);
    assert_eq!(cuts(), pending[1..]);
    fs::write(f.dir.path().join("terminal"), "").unwrap();
    assert_eq!(phone_access(), Some(1));
    call(&f, &side, true, end(1)).unwrap();
    reopen(&f);
    assert!(cuts().is_empty());
    assert!(view().page.records.iter().any(|r|matches!(&r.item,ChatItem::Turn{state:TurnState::Uncertain,reason,..} if reason.as_deref()==Some("effect_uncertain"))));
    let ChatReply::Preview { review, .. } = pick().unwrap() else {
        panic!()
    };
    call(
        &f,
        &side,
        false,
        ChatAction::ConfirmEngine {
            engine,
            generation: 1,
            review,
            sharing: Sharing::EmptyWithoutMemory,
        },
    )
    .unwrap();
    assert_eq!(f.starts.load(SeqCst), 0);
    fs::write(f.dir.path().join("chats"), "").unwrap();
    let ChatReply::Accepted { turn, .. } =
        call(&f, &side, false, super::collaboration::next_send("fresh")).unwrap()
    else {
        panic!()
    };
    assert!(wait_for(&f, &side, &turn, TurnState::Completed));
    reopen(&f);
    assert!(!fs::read_to_string(f.dir.path().join(turn))
        .unwrap()
        .contains("keep my queued message"));
    assert_eq!(
        fs::read(f.context(false).workspace.with_extension("issued")).unwrap(),
        b"once"
    );
    assert_eq!(f.starts.load(SeqCst), 1);
}

#[test]
fn reactivation_leaves_unavailable_interruptions_for_current_owner_decisions() {
    let f = Fixture::new();
    let side = crash_pair(&f, true);
    reopen(&f);
    fs::remove_file(f.dir.path().join("fake")).unwrap();
    let request = |action| {
        let mut c = f.context(false);
        c.activation = 2;
        dispatch_in(f.slot.clone(), f.clone(), c, action, Some(side.clone()))
    };
    let ChatReply::Snapshot { snapshot, .. } = request(ChatAction::Snapshot {}).unwrap() else {
        panic!()
    };
    assert_eq!(snapshot.change.activation_epoch, 2);
    let list = snapshot.chats.unwrap();
    assert_eq!(list.end_generation, Some(1));
    let cuts = list.interruptions.unwrap();
    assert_eq!(cuts.len(), 2);
    for (turn, seq, _) in cuts {
        request(ChatAction::EndReply {
            turn,
            seq,
            generation: 1,
        })
        .unwrap();
    }
    reopen(&f);
    let ChatReply::Snapshot { snapshot, .. } = request(ChatAction::Snapshot {}).unwrap() else {
        panic!()
    };
    assert!(snapshot.chats.unwrap().interruptions.unwrap().is_empty());
    assert_eq!(f.starts.load(SeqCst), 0);
}

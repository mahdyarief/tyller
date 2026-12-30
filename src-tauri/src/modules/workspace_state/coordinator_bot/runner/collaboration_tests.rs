use super::*;
use serde_json::json;

const FACT: &str = "ORCHID7921";
const PROMPT: &str = "Prepare export";

pub(super) fn capture(job: &Job, dir: &std::path::Path) {
    if !dir.join("collaboration").exists() {
        return;
    }
    fs::write(dir.join(format!("input-{}", job.key.turn)), &job.input).unwrap();
    if job.input != PROMPT || journal::chats::origin(&job.key.turn) != BASE {
        return;
    }
    let c = &job.context;
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let mut args = tyller_control_protocol::bot::validate_task(
        "ask_owner",
        json!({
            "context":"Export ORCHID7921","question":"Settings ORCHID7921?",
            "questions":[
              {"id":"format","question":"Format?","choices":["PDF","CSV"],"multiple":true},
              {"id":"name","question":"Name ORCHID7921?","allowText":true}
            ]
        }),
    )
    .unwrap();
    args["requestId"] = json!("export-group");
    let once = || {
        journal::receipts::once(&c.workspace, &job.key, "ask_owner", &args, || {
            let mut list = task_list::load(&path).unwrap();
            let t = task_list::ask_owner(&mut list, &args, Default::default(), 2).unwrap();
            fs::write(&path, task_list::encode_list(&list).unwrap()).unwrap();
            Ok(json!({"task": t.id, "revision": t.revision, "question":args["question"]}))
        })
    };
    let first = once().unwrap();
    assert_eq!(once().unwrap()["task"], first["task"]);
}

fn memory_edit(f: &Arc<Fixture>, chat: &str, text: &str) {
    let c = f.context(false);
    let dir = journal::directory(&c.workspace, &c.space).unwrap();
    let revision = memory::Document::load(&dir, "index").unwrap().revision;
    call(
        f,
        chat,
        false,
        ChatAction::MemorySave {
            generation: 1,
            document: "index".into(),
            text: text.into(),
            revision,
        },
    )
    .unwrap();
}

#[test]
fn grouped_handoff_delivers_once_and_forget_filters_the_bound_turn_after_restart() {
    for full in [false, true] {
        let f = Fixture::new();
        for file in ["mcp", "chats", "collaboration"] {
            fs::write(f.dir.path().join(file), "").unwrap();
        }
        if full {
            for file in ["full", "terminal"] {
                fs::write(f.dir.path().join(file), "").unwrap();
            }
        }
        let dest = create(&f);
        let c = f.context(false);
        let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
        let source = sent(&f, BASE, false, "first", PROMPT);
        f.idle();
        let read = || {
            let list = task_list::load(&path).unwrap();
            let mut pending = list.tasks.into_iter().filter(|t| t.decision.is_some());
            let task = pending.next().unwrap();
            assert!(pending.next().is_none());
            task
        };
        let task = read();
        let revision = task.decision.unwrap().revision;
        let action = |part| {
            let req: ChatRequest = serde_json::from_value(json!({
                "spaceId":c.space.id,"activationEpoch":c.activation,"action":{
                "kind":"answerTask","task":task.id,"revision":task.revision,"text":"","close":false,"part":part}
            })).unwrap();
            super::super::super::super::validate(&req).unwrap();
            req.action
        };
        let name = || {
            action(
                json!({"id":"name","revision":revision,"selected":[],"text":"Ledger ORCHID7921"}),
            )
        };
        let format = || action(json!({"id":"format","revision":revision,"selected":["CSV","PDF"]}));
        let stale =
            action(json!({"id":"format","generation":7,"revision":revision,"selected":["CSV"]}));
        assert!(call(&f, BASE, false, stale).is_err());
        assert_eq!(read().decision.unwrap().remaining(), 2);
        assert!(call(&f, &dest, true, name()).is_err());
        assert!(matches!(
            call(&f, BASE, true, name()).unwrap(),
            ChatReply::Changed { .. }
        ));
        assert_eq!(read().decision.unwrap().remaining(), 1);
        assert_eq!(f.starts.load(SeqCst), 1);
        let second = sent(&f, &dest, true, "second", PROMPT);
        f.idle();
        assert_ne!(second, source);
        assert_eq!(snapshot(&f, &dest).state, Some(TurnState::Completed));
        memory_edit(&f, BASE, FACT);
        memory_edit(&f, BASE, "");
        let chats = snapshot(&f, BASE).chats.unwrap();
        call(
            &f,
            BASE,
            false,
            ChatAction::HandoffChat {
                revision: chats.revision,
                target: dest.clone(),
            },
        )
        .unwrap();
        reopen(&f);
        assert!(call(&f, BASE, true, format()).is_err());
        assert!(call(&f, &dest, true, name()).is_err());
        let ChatReply::Accepted { turn, request } = f.call(false, format()) else {
            panic!()
        };
        assert_eq!(request, format!("answer/{}/{revision}", task.id));
        f.idle();
        reopen(&f);
        assert!(call(&f, &dest, true, format()).is_err());
        assert_eq!(read().decision.unwrap().remaining(), 0);
        let target = snapshot(&f, &dest);
        let records: Vec<_> = target
            .page
            .records
            .iter()
            .filter(|r| r.request.as_ref() == Some(&request))
            .collect();
        // One durable admission writes the owner's message and its queue state together.
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|r| r.turn.as_ref() == Some(&turn)));
        assert!(matches!(records[0].item, ChatItem::User { .. }));
        assert!(matches!(
            records[1].item,
            ChatItem::Turn {
                state: TurnState::Queued,
                ..
            }
        ));
        assert_eq!(records[1].seq, records[0].seq + 1);
        assert_eq!(
            target
                .page
                .records
                .iter()
                .filter(|r| r.turn.as_ref() == Some(&turn)
                    && matches!(r.item, ChatItem::Assistant { .. }))
                .count(),
            1
        );
        assert!(
            matches!(&records[0].item,ChatItem::User{text,..} if text.contains("Ledger ORCHID7921"))
        );
        assert!(snapshot(&f, BASE)
            .page
            .records
            .iter()
            .all(|r| r.turn.as_ref() != Some(&turn)));
        let input = fs::read_to_string(f.dir.path().join(format!("input-{turn}"))).unwrap();
        for word in ["Ledger", "CSV", "PDF"] {
            assert_eq!(input.matches(word).count(), 1);
        }
        assert!(!input.contains(FACT));
        assert!(!fs::read_to_string(f.dir.path().join(&turn))
            .unwrap()
            .contains(FACT));
        assert_eq!(f.starts.load(SeqCst), 3);
    }
}

#[test]
fn activity_finds_an_answer_image_in_the_archived_chat_after_handoff() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let f = Fixture::new();
    fs::write(f.dir.path().join("chats"), "").unwrap();
    let source = create(&f);
    sent(&f, &source, false, "first", "Ask before export");
    f.idle();
    let c = f.context(true);
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let task = || task_list::load(&path).unwrap().tasks.remove(0);
    let original = task();
    let mut png = vec![];
    png::Encoder::new(&mut png, 1, 1)
        .write_header()
        .unwrap()
        .write_image_data(&[0])
        .unwrap();
    let data = STANDARD.encode(&png);
    let ChatReply::ImageAdded { id } = call(
        &f,
        &source,
        true,
        ChatAction::AddImage {
            generation: 1,
            data: data.clone(),
        },
    )
    .unwrap() else {
        panic!()
    };
    let reply = call(
        &f,
        &source,
        true,
        ChatAction::AnswerTask(TaskAnswer {
            task: original.id,
            revision: original.revision,
            text: "Attached".into(),
            images: vec![id.clone()],
            choice_revision: Some(0),
            ..Default::default()
        }),
    )
    .unwrap();
    let ChatReply::Accepted { turn, request } = reply else {
        panic!()
    };
    f.idle();
    let revision = snapshot(&f, &source).chats.unwrap().revision;
    call(
        &f,
        &source,
        false,
        ChatAction::HandoffChat {
            revision,
            target: BASE.into(),
        },
    )
    .unwrap();
    reopen(&f);
    let mut activity = TaskActivity {
        task: original.id,
        entries: task().history,
        earlier: false,
        sources: vec![],
    };
    activity.link_messages(&c);
    assert_eq!(activity.sources.len(), 1);
    let link = &activity.sources[0];
    assert_eq!(link.turn, turn);
    let ChatReply::Located { chat_id } = call(
        &f,
        BASE,
        true,
        ChatAction::LocateMessage {
            turn: turn.clone(),
            seq: link.seq,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(chat_id, source);
    let ChatReply::Page { page } = call(
        &f,
        &source,
        true,
        ChatAction::Page {
            before: link.seq + 1,
        },
    )
    .unwrap() else {
        panic!()
    };
    let row = page.records.last().unwrap();
    assert_eq!(row.request.as_ref(), Some(&request));
    assert_eq!(row.seq, link.seq);
    let read = || ChatAction::ReadImage {
        turn: turn.clone(),
        id: id.clone(),
    };
    assert!(call(&f, BASE, true, read()).is_err());
    assert!(matches!(call(&f,&source,true,read()),Ok(ChatReply::Image{data:d,..}) if d==data));
    f.revoked.store(true, SeqCst);
    assert!(call(&f, &source, true, read()).is_err());
    assert_eq!(f.starts.load(SeqCst), 2);
}

fn confirm_side(f: &Arc<Fixture>, forget: bool) -> (String, String) {
    fs::write(f.dir.path().join("chats"), "").unwrap();
    let side = create(f);
    if forget {
        memory_edit(f, &side, FACT);
    }
    sent(f, &side, false, "side", FACT);
    f.idle();
    let engine = f
        .catalog()
        .into_iter()
        .find(|e| *e != snapshot(f, &side).engine)
        .unwrap();
    let ChatReply::Preview {
        review,
        without_notes,
        ..
    } = call(
        f,
        &side,
        false,
        ChatAction::SelectEngine {
            generation: 1,
            engine,
        },
    )
    .unwrap()
    else {
        panic!()
    };
    assert!(without_notes.contains(FACT));
    call(
        f,
        &side,
        false,
        ChatAction::ConfirmEngine {
            engine,
            generation: 1,
            review,
            sharing: Sharing::WithoutNotes,
        },
    )
    .unwrap();
    (side, without_notes)
}

pub(super) fn next_send(key: &str) -> ChatAction {
    let mut a = send(key, "follow up");
    if let ChatAction::SendMessage { generation, .. } = &mut a {
        *generation = 2;
    }
    a
}

fn next_context(f: &Arc<Fixture>, room: &str, key: &str) -> String {
    let ChatReply::Accepted { turn, .. } = call(f, room, room == BASE, next_send(key)).unwrap()
    else {
        panic!()
    };
    f.idle();
    fs::read_to_string(f.dir.path().join(&turn)).unwrap()
}

#[test]
fn approved_preview_survives_another_room_and_is_rebuilt_exactly_once() {
    for restart in [false, true] {
        let f = Fixture::new();
        let (side, preview) = confirm_side(&f, false);
        let mut clear = send("clear", "/clear");
        if let ChatAction::SendMessage { generation, .. } = &mut clear {
            *generation = 2;
        }
        call(&f, BASE, true, clear).unwrap();
        assert!(!next_context(&f, BASE, "elsewhere").contains(FACT));
        if restart {
            reopen(&f);
        }
        let view = snapshot(&f, &side);
        assert_eq!(view.change.generation, 2);
        assert!(view
            .page
            .records
            .iter()
            .all(|r| !r.source.starts_with("handover/")));
        assert_eq!(next_context(&f, &side, "first"), preview);
        reopen(&f);
        assert!(!next_context(&f, &side, "second").contains(FACT));
        assert_eq!(f.starts.load(SeqCst), 4);
    }
}

#[test]
fn a_cancelled_send_does_not_consume_the_approved_context() {
    let f = Fixture::new();
    let (side, preview) = confirm_side(&f, false);
    {
        // Hold admission under the same writer lock until the owner cancels.
        let mut guard = f.slot.lock().unwrap();
        let w = guard.as_mut().unwrap();
        let ChatReply::Accepted { turn, .. } = w
            .route(
                Some(side.clone()),
                &*f,
                f.context(true),
                next_send("cancel"),
            )
            .unwrap()
            .0
        else {
            panic!()
        };
        w.route(
            Some(side.clone()),
            &*f,
            f.context(false),
            ChatAction::Stop {
                turn,
                generation: 2,
            },
        )
        .unwrap();
    }
    reopen(&f);
    assert_eq!(next_context(&f, &side, "real"), preview);
    assert_eq!(f.starts.load(SeqCst), 2);
}

#[test]
fn archived_or_forgotten_previews_cannot_cross_the_new_boundary() {
    for forget in [false, true] {
        let f = Fixture::new();
        let (side, _) = confirm_side(&f, forget);
        if forget {
            let c = f.context(false);
            let dir = journal::directory(&c.workspace, &c.space).unwrap();
            let revision = memory::Document::load(&dir, "index").unwrap().revision;
            call(
                &f,
                BASE,
                false,
                ChatAction::MemorySave {
                    generation: 2,
                    document: "index".into(),
                    text: String::new(),
                    revision,
                },
            )
            .unwrap();
        } else {
            let revision = snapshot(&f, &side).chats.unwrap().revision;
            call(
                &f,
                &side,
                false,
                ChatAction::HandoffChat {
                    revision,
                    target: BASE.into(),
                },
            )
            .unwrap();
        }
        reopen(&f);
        if forget {
            let ChatReply::Accepted { turn, .. } =
                call(&f, &side, false, next_send("old")).unwrap()
            else {
                panic!()
            };
            f.idle();
            assert!(!f.dir.path().join(turn).exists());
            reopen(&f);
        }
        let dest = if forget { side.as_str() } else { BASE };
        assert!(!next_context(&f, dest, "fresh").contains(FACT));
    }
}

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
        assert!(snapshot(&f,&side).page.records.iter().any(|r|r.turn.as_ref()==Some(&turn)&&matches!(&r.item,ChatItem::Turn{state:TurnState::Failed,reason,..}if reason.as_deref()==Some("engine_spawn_failed"))));
        fs::write(f.dir.path().join("chats"), "").unwrap();
        assert!(!next_context(&f, BASE, "other").contains(FACT));
        call(&f, &side, true, next_send("another")).unwrap();
        reopen(&f);
        assert_eq!(f.starts.load(SeqCst), 3);
        assert_eq!(next_context(&f, &side, "retry"), preview);
        reopen(&f);
        assert!(!next_context(&f, &side, "later").contains(FACT));
    }
}

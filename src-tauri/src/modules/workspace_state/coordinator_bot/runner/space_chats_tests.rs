use super::*;
use engine::{EngineEvent, Outcome};
use journal::chats::BASE;
use std::collections::VecDeque;

struct Script(VecDeque<EngineEvent>);
impl Stream for Script {
    fn next(&mut self, _: Duration) -> Result<Option<EngineEvent>, String> {
        Ok(self.0.pop_front())
    }
    fn cancel(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        Ok(())
    }
}
pub(super) fn intercept(job: &Job, dir: &std::path::Path) -> Option<Box<dyn Stream>> {
    if !dir.join("chats").exists() {
        return None;
    }
    collaboration::capture(job, dir);
    if job.input == "Ask before export" {
        let c = &job.context;
        let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
        let args = serde_json::json!({"requestId":"fmt","context":"Export","question":"Format?","choices":["PDF","CSV"]});
        journal::receipts::once(&c.workspace, &job.key, "ask_owner", &args, || {
            let mut list = task_list::TaskList::new();
            let task = task_list::ask_owner(&mut list, &args, Default::default(), 1).unwrap();
            fs::write(path, task_list::encode_list(&list).unwrap()).unwrap();
            Ok(serde_json::json!({"task":task.id,"revision":task.revision,"question":"Format?"}))
        })
        .unwrap();
    }
    let request = job.key.turn.clone();
    fs::write(dir.join(&request), &job.extra).unwrap();
    Some(Box::new(Script(VecDeque::from([
        EngineEvent::Started {
            thread: "thread".into(),
            turn: "turn".into(),
        },
        EngineEvent::Tool("Write"),
        EngineEvent::FinalText {
            item: "a".into(),
            text: format!("Result {request}"),
        },
        EngineEvent::Ended(Outcome::Completed),
    ]))))
}

fn call(
    f: &Arc<Fixture>,
    chat: &str,
    browser: bool,
    action: ChatAction,
) -> Result<ChatReply, String> {
    dispatch_in(
        f.slot.clone(),
        f.clone(),
        f.context(browser),
        action,
        Some(chat.into()),
    )
}
fn snapshot(f: &Arc<Fixture>, id: &str) -> ChatSnapshot {
    let ChatReply::Snapshot { snapshot, .. } = call(f, id, false, ChatAction::Snapshot {}).unwrap()
    else {
        panic!()
    };
    *snapshot
}
fn create(f: &Arc<Fixture>) -> String {
    let ChatReply::Located { chat_id } =
        call(f, BASE, false, ChatAction::CreateChat { revision: 0 }).unwrap()
    else {
        panic!()
    };
    chat_id
}
fn send(key: &str, text: &str) -> ChatAction {
    ChatAction::SendMessage {
        images: vec![],
        request: key.into(),
        generation: 1,
        choice_revision: None,
        text: text.into(),
    }
}
fn sent(f: &Arc<Fixture>, id: &str, browser: bool, key: &str, text: &str) -> String {
    let ChatReply::Accepted { turn, .. } = call(f, id, browser, send(key, text)).unwrap() else {
        panic!()
    };
    turn
}
fn reopen(f: &Arc<Fixture>) {
    f.idle();
    *f.slot.lock().unwrap() = None;
}

#[test]
fn independent_turns_same_title_receipts_context_and_restart() {
    for full in [false, true] {
        let f = Fixture::new();
        for file in ["mcp", "chats"] {
            fs::write(f.dir.path().join(file), "").unwrap();
        }
        if full {
            for file in ["full", "terminal"] {
                fs::write(f.dir.path().join(file), "").unwrap();
            }
        }
        let side = create(&f);
        let a = sent(&f, BASE, false, "desktop", "Fix export");
        f.idle();
        let b = sent(&f, &side, true, "phone", "Fix export");
        f.idle();
        assert_ne!(a, b);
        assert!(!fs::read_to_string(f.dir.path().join(&b))
            .unwrap()
            .contains(&a));
        assert_eq!(sent(&f, &side, true, "phone", "Fix export"), b);
        assert!(call(&f, BASE, false, send("phone", "Fix export")).is_err());
        reopen(&f);
        let left = snapshot(&f, BASE);
        let right = snapshot(&f, &side);
        assert_eq!(left.state, Some(TurnState::Completed));
        assert_eq!(right.state, Some(TurnState::Completed));
        assert!(left
            .page
            .records
            .iter()
            .all(|r| r.turn.as_ref() != Some(&b)));
        assert!(right
            .page
            .records
            .iter()
            .all(|r| r.turn.as_ref() != Some(&a)));
        let routes = right.chats.unwrap();
        let mut work = context::Work {
            tasks: vec![
                serde_json::json!({"id":1,"attempt":{"runId":"left"}}),
                serde_json::json!({"id":2,"attempt":{"runId":"right"}}),
            ],
            workers: serde_json::json!([{"runId":"left"},{"runId":"right"}]),
            ..Default::default()
        };
        Writer::task_work(
            &f.slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .journal
                .routes()
                .unwrap(),
            &side,
            &mut work,
        );
        assert_eq!(work.workers, serde_json::json!([{"runId":"right"}]));
        assert_eq!(routes.tasks.get("2"), Some(&side));
        assert!(!routes.tasks.contains_key("1"));
        assert_eq!(f.starts.load(SeqCst), 2);
        let c = f.context(false);
        let list = task_list::load(
            &task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap(),
        )
        .unwrap();
        assert_eq!(list.tasks.len(), 2);
        assert_eq!(list.tasks[0].title, list.tasks[1].title);
        let ChatReply::Search { hits, .. } = call(
            &f,
            &side,
            true,
            ChatAction::Search {
                query: a.clone(),
                before: None,
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(hits.is_empty());
        let step = sent(&f, &side, true, "follow", "Fix export again");
        f.idle();
        let prompt = fs::read_to_string(f.dir.path().join(step)).unwrap();
        assert!(prompt.contains(&b));
        assert!(!prompt.contains(&a));
    }
}

#[test]
fn second_device_queues_while_streaming_and_cannot_stop_another_chat() {
    let f = Fixture::new();
    let gate = fs::File::open(f.dir.path().join("fake")).unwrap();
    gate.lock().unwrap();
    let turn = f.send(false, "one", "finish");
    f.streaming();
    let side = parallel::fill_and_create(&f);
    let second = sent(&f, &side, true, "two", "finish");
    let view = snapshot(&f, &side);
    assert!(view.active_turn.is_none());
    assert_eq!(view.state, Some(TurnState::Queued));
    assert!(!view
        .page
        .records
        .iter()
        .any(|r| r.turn.as_ref() == Some(&turn)));
    assert!(call(
        &f,
        &side,
        true,
        ChatAction::Stop {
            generation: 1,
            turn: turn.clone()
        }
    )
    .is_err());
    assert_eq!(f.starts.load(SeqCst), 2);
    drop(gate);
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 3);
    for (chat, own) in [(BASE, turn), (side.as_str(), second)] {
        let view = snapshot(&f, chat);
        assert_eq!(view.state, Some(TurnState::Completed));
        assert_eq!(
            view.page
                .records
                .iter()
                .filter(|r| matches!(r.item, ChatItem::Assistant { .. })
                    && r.turn.as_ref() == Some(&own))
                .count(),
            1
        );
    }
}

#[test]
fn handoff_while_streaming_replays_once_preserves_older_archive_and_locates_messages() {
    let f = Fixture::new();
    let prior = f.send(false, "old", "finish");
    f.idle();
    let gate = fs::File::open(f.dir.path().join("fake")).unwrap();
    gate.lock().unwrap();
    let live = f.send(false, "live", "finish");
    f.streaming();
    let side = create(&f);
    let revision = snapshot(&f, BASE).chats.unwrap().revision;
    let edit = || ChatAction::HandoffChat {
        revision,
        target: side.clone(),
    };
    assert!(call(
        &f,
        BASE,
        false,
        ChatAction::HandoffChat {
            revision,
            target: "foreign".into()
        }
    )
    .is_err());
    call(&f, BASE, false, edit()).unwrap();
    assert!(call(&f, BASE, true, edit()).is_err());
    assert!(call(&f, BASE, true, send("late", "finish")).is_err());
    assert_eq!(snapshot(&f, &side).active_turn, Some(live.clone()));
    drop(gate);
    reopen(&f);
    let archive = snapshot(&f, BASE);
    let current = snapshot(&f, &side);
    assert!(archive.read_only);
    assert_eq!(current.chats.unwrap().home, side);
    assert_eq!(current.state, Some(TurnState::Completed));
    let user = archive
        .page
        .records
        .iter()
        .find(|r| r.turn.as_ref() == Some(&prior))
        .unwrap();
    let locate = |turn: String| ChatAction::LocateMessage {
        turn,
        seq: user.seq,
    };
    assert!(
        matches!(call(&f,&side,true,locate(prior)).unwrap(),ChatReply::Located{chat_id} if chat_id==BASE)
    );
    assert!(call(&f, &side, true, locate(live.clone())).is_err());
    assert!(archive
        .page
        .records
        .iter()
        .all(|r| r.turn.as_ref() != Some(&live)));
    assert_eq!(
        current
            .page
            .records
            .iter()
            .filter(
                |r| r.turn.as_ref() == Some(&live) && matches!(r.item, ChatItem::Assistant { .. })
            )
            .count(),
        1
    );
    assert_eq!(f.starts.load(SeqCst), 2);
}

#[test]
fn b_finishes_while_a_awaits_owner_then_handoff_recovers_one_answer() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("chats"), "").unwrap();
    let a = create(&f);
    let first = sent(&f, &a, false, "a", "Ask before export");
    f.idle();
    let c = f.context(false);
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let decision = || task_list::load(&path).unwrap().tasks.remove(0);
    let task = decision();
    assert_eq!(task.status, task_list::Status::NeedsYou);
    let answer = || {
        ChatAction::AnswerTask(TaskAnswer {
            task: task.id,
            revision: task.revision,
            text: "CSV".into(),
            close: false,
            ..Default::default()
        })
    };
    assert!(call(&f, BASE, true, answer()).is_err());
    let second = sent(&f, BASE, true, "b", "Fix display");
    f.idle();
    assert_eq!(snapshot(&f, BASE).state, Some(TurnState::Completed));
    assert_eq!(decision().status, task_list::Status::NeedsYou);
    assert_eq!(decision().revision, task.revision);
    assert!(!fs::read_to_string(f.dir.path().join(&second))
        .unwrap()
        .contains(&first));
    let chats = snapshot(&f, &a).chats.unwrap();
    assert_eq!(chats.tasks.get(&task.id.to_string()), Some(&a));
    call(
        &f,
        &a,
        false,
        ChatAction::HandoffChat {
            revision: chats.revision,
            target: BASE.into(),
        },
    )
    .unwrap();
    reopen(&f);
    assert!(call(&f, &a, false, answer()).is_err());
    call(&f, BASE, true, answer()).unwrap();
    f.idle();
    assert!(call(&f, BASE, false, answer()).is_err());
    reopen(&f);
    assert_eq!(f.starts.load(SeqCst), 3);
    assert_eq!(
        snapshot(&f, BASE)
            .page
            .records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::Assistant { .. }))
            .count(),
        2
    );
    assert_eq!(
        snapshot(&f, &a)
            .page
            .records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::Assistant { .. }))
            .count(),
        1
    );
}

#[test]
fn clear_engine_preview_bell_and_stale_generation_stay_scoped() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("chats"), "").unwrap();
    let side = create(&f);
    sent(&f, BASE, false, "a", "Private base project");
    f.idle();
    sent(&f, &side, true, "b", "Private side project");
    f.idle();
    let latest = snapshot(&f, "latest");
    assert_eq!(latest.chats.unwrap().current, side);
    let seq = latest
        .page
        .records
        .iter()
        .rev()
        .find(|r| matches!(r.item, ChatItem::Turn { .. }))
        .unwrap()
        .seq;
    assert!(
        matches!(call(&f,BASE,true,ChatAction::LocateTurn{seq}).unwrap(),ChatReply::Located{chat_id} if chat_id==side)
    );
    assert!(call(&f, "latest", true, send("x", "wrong")).is_err());
    call(&f, BASE, false, send("clear", "/clear")).unwrap();
    let engine = f
        .catalog()
        .into_iter()
        .find(|e| *e != latest.engine)
        .unwrap();
    let ChatReply::Preview {
        review,
        without_notes,
        ..
    } = call(
        &f,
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
    assert!(without_notes.contains("Private side project"));
    assert!(!without_notes.contains("Private base project"));
    let confirm = || ChatAction::ConfirmEngine {
        engine,
        generation: 1,
        review: review.clone(),
        sharing: Sharing::WithoutNotes,
    };
    assert!(call(&f, BASE, false, confirm()).is_err());
    call(&f, &side, false, confirm()).unwrap();
    assert!(call(&f, &side, true, send("old", "obsolete")).is_err());
    let mut next = send("next", "Continue here");
    if let ChatAction::SendMessage { generation, .. } = &mut next {
        *generation = 2;
    }
    let ChatReply::Accepted { turn, .. } = call(&f, &side, false, next).unwrap() else {
        panic!()
    };
    f.idle();
    let prompt = fs::read_to_string(f.dir.path().join(turn)).unwrap();
    assert!(prompt.contains("Private side project"));
    assert!(!prompt.contains("Private base project"));
    reopen(&f);
    assert!(snapshot(&f, BASE)
        .page
        .records
        .iter()
        .any(|r| matches!(r.item, ChatItem::NewConversation)));
    assert!(!snapshot(&f, &side)
        .page
        .records
        .iter()
        .any(|r| matches!(r.item, ChatItem::NewConversation)));
}

#[test]
fn queued_device_loses_authority_after_move_and_cannot_run_in_new_space() {
    let f = Fixture::new();
    let gate = fs::File::open(f.dir.path().join("fake")).unwrap();
    gate.lock().unwrap();
    f.send(false, "hold", "finish");
    f.streaming();
    let side = parallel::fill_and_create(&f);
    let waiting = sent(&f, &side, true, "from-device", "finish");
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
    f.revoked.store(true, SeqCst);
    drop(gate);
    reopen(&f);
    assert_eq!(f.starts.load(SeqCst), 2);
    assert!(snapshot(&f, BASE)
        .page
        .records
        .iter()
        .any(|r| r.turn.as_ref() == Some(&waiting)
            && matches!(
                r.item,
                ChatItem::Turn {
                    state: TurnState::Cancelled,
                    ..
                }
            )));
    let other = Fixture::new();
    assert!(call(&other, &side, false, send("other", "finish")).is_err());
    assert_eq!(other.starts.load(SeqCst), 0);
}

#[path = "collaboration_tests.rs"]
mod collaboration;
#[path = "parallel_tests.rs"]
mod parallel;

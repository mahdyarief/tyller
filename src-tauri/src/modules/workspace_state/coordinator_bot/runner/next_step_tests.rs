use super::super::next_step::{split, MARKER};
use super::*;
use crate::modules::workspace_state::task_list::{self, TaskList};

struct Chat {
    _dir: tempfile::TempDir,
    c: Box<dyn Fn() -> Context>,
    slot: Slot,
    host: Arc<Fake>,
}

impl Chat {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let c = move || Context {
            workspace: workspace.clone(),
            ..context()
        };
        let chat = Self {
            slot: Arc::new(Mutex::new(Some(
                Writer::open(&c(), journal::open(&c().workspace, &c().space).unwrap()).unwrap(),
            ))),
            c: Box::new(c),
            host: Arc::default(),
            _dir: dir,
        };
        chat.tasks(1);
        chat
    }
    /// One task, number 1, at this revision.
    fn tasks(&self, revision: u64) {
        let c = (self.c)();
        let mut list = TaskList::new();
        task_list::create(&mut list, "Release", "", 1).unwrap();
        list.tasks[0].revision = revision;
        let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
        std::fs::write(path, task_list::encode_list(&list).unwrap()).unwrap();
    }
    fn send(&self, request: &str, text: &str, generation: u64) -> Result<String, String> {
        let action = ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: request.into(),
            text: text.into(),
            generation,
        };
        let reply = dispatch_slot(self.slot.clone(), self.host.clone(), (self.c)(), action)?;
        idle(&self.slot);
        let ChatReply::Accepted { turn, .. } = reply else {
            panic!()
        };
        Ok(turn)
    }
    /// A turn that ends with this reply.
    fn reply(&self, key: &str, text: &str, outcome: Outcome) -> String {
        let event = Event::FinalText {
            item: "a".into(),
            text: text.into(),
        };
        *self.host.script.lock().unwrap() = Some((vec![event].into(), outcome));
        self.send(key, "what is next?", 1).unwrap()
    }
    fn records(&self) -> Vec<ChatRecord> {
        let guard = self.slot.lock().unwrap();
        guard.as_ref().unwrap().journal.page(None).unwrap().records
    }
    fn offer(&self, turn: &str) -> Option<serde_json::Value> {
        self.records().iter().rev().find_map(|r| match &r.item {
            ChatItem::EffectEnded {
                receipt: Some(receipt),
                ..
            } if r.turn.as_deref() == Some(turn) => serde_json::from_str(receipt).ok(),
            _ => None,
        })
    }
    fn users(&self) -> usize {
        self.records()
            .iter()
            .filter(|r| matches!(r.item, ChatItem::User { .. }))
            .count()
    }
}

const GOOD: &str = "Done.\n\n[[next-step]] {\"task\":1,\"request\":\"Run the <b>tests</b>\"}";
const ASK: &str = "Run the <b>tests</b>";

#[test]
fn the_prompt_names_the_marker_the_host_reads() {
    let policy = context::Policy {
        mcp: true,
        ..Default::default()
    };
    let text = context::empty(&policy, "");
    let example = text.lines().find(|l| l.starts_with(MARKER)).unwrap();
    let (_, offer) = split(example, false);
    assert!(serde_json::from_str::<serde_json::Value>(offer.unwrap()).is_ok());
}

#[test]
fn only_the_last_line_is_an_offer_and_streaming_never_shows_it() {
    assert_eq!(
        split(GOOD, false),
        (
            "Done.",
            Some(" {\"task\":1,\"request\":\"Run the <b>tests</b>\"}")
        )
    );
    for text in [
        "Plain prose.",
        "```\n[[next-step]] {\"task\":1,\"request\":\"x\"}\n```",
        "Use [[next-step]] {\"task\":1,\"request\":\"x\"}",
    ] {
        assert_eq!(split(text, false), (text, None));
    }
    for end in "Done.\n\n".len() + 1..=GOOD.len() {
        assert_eq!(split(&GOOD[..end], true).0, "Done.", "{}", &GOOD[..end]);
    }
    assert_eq!(split("Done.\n[1]", true).0, "Done.\n[1]");
}

#[test]
fn a_finished_reply_binds_its_offer_and_hides_the_line() {
    let chat = Chat::new();
    chat.tasks(4);
    let turn = chat.reply("a", GOOD, Outcome::Completed);
    let next = &chat.offer(&turn).unwrap()["next"];
    assert_eq!(
        *next,
        serde_json::json!({"space":"space","activation":1,"generation":1,"turn":turn,
            "task":1,"revision":4,"request":ASK})
    );
    assert!(chat.records().iter().all(
        |r| !matches!(&r.item, ChatItem::Assistant { text, .. } if text.contains("next-step"))
    ));
}

#[test]
fn an_invalid_or_unfinished_offer_is_never_recorded() {
    let long = "x".repeat(501);
    for request in [
        "",
        "/clear",
        "a\\u202eb",
        "two\\nlines",
        "use sk-abcdefghij",
        &long,
    ] {
        let chat = Chat::new();
        let text = format!("Done.\n[[next-step]] {{\"task\":1,\"request\":\"{request}\"}}");
        let turn = chat.reply("a", &text, Outcome::Completed);
        assert!(chat.offer(&turn).is_none(), "{request}");
    }
    for line in [
        "{\"task\":9,\"request\":\"x\"}",
        "{\"request\":\"x\"}",
        "{\"task\":1,\"request\":\"x\",\"run\":\"rm\"}",
        "Run the tests",
    ] {
        let chat = Chat::new();
        let turn = chat.reply(
            "a",
            &format!("Done.\n[[next-step]] {line}"),
            Outcome::Completed,
        );
        assert!(chat.offer(&turn).is_none(), "{line}");
    }
    let chat = Chat::new();
    let turn = chat.reply("a", GOOD, Outcome::Failed("engine_failed".into()));
    assert!(chat.offer(&turn).is_none());
}

#[test]
fn doing_it_twice_is_one_owner_message() {
    let chat = Chat::new();
    let turn = chat.reply("a", GOOD, Outcome::Completed);
    let key = format!("next/{turn}");
    *chat.host.script.lock().unwrap() = Some((VecDeque::new(), Outcome::Completed));
    let sent = chat.send(&key, ASK, 1).unwrap();
    assert_ne!(sent, turn);
    assert_eq!(chat.users(), 2);
    let record = chat
        .records()
        .into_iter()
        .rev()
        .find(|r| r.turn.as_ref() == Some(&sent) && matches!(r.item, ChatItem::User { .. }));
    assert_eq!(record.unwrap().source, "desktop");
    // The task has moved on since, but this message is already accepted.
    chat.tasks(2);
    assert_eq!(chat.send(&key, ASK, 1).unwrap(), sent);
    assert_eq!(chat.users(), 2);
}

#[test]
fn a_changed_scope_refuses_the_offer() {
    let refused = |change: &dyn Fn(&Chat), text: &str, generation: u64| {
        let chat = Chat::new();
        let turn = chat.reply("a", GOOD, Outcome::Completed);
        change(&chat);
        let before = chat.users();
        let result = chat.send(&format!("next/{turn}"), text, generation);
        assert_eq!(result, Err(STALE.into()));
        assert_eq!(chat.users(), before);
    };
    refused(&|_| (), "Delete everything", 1);
    refused(&|_| (), ASK, 2);
    refused(&|chat| chat.tasks(2), ASK, 1);
    refused(&|chat| chat.host.revoked.store(true, SeqCst), ASK, 1);
    refused(
        &|chat| drop(chat.reply("b", "Newer.", Outcome::Completed)),
        ASK,
        1,
    );
    refused(
        &|chat| {
            let mut guard = chat.slot.lock().unwrap();
            let w = guard.as_mut().unwrap();
            w.new_conversation(&(chat.c)()).unwrap();
        },
        ASK,
        1,
    );
    // An offer of another Space is not in this journal.
    let turn = Chat::new().reply("a", GOOD, Outcome::Completed);
    assert!(Chat::new().send(&format!("next/{turn}"), ASK, 1).is_err());
}

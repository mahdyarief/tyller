//! The chat Coordinator has no terminal: its tokens come from its own chat.
use super::super::super::coordinator_bot::{
    journal::{open, Durability, Message},
    ChatEngine, ChatItem, ChatRecord, ReplyStats, SpaceKey, TurnKey, TurnState,
};
use super::*;
use serde_json::{json, Value};

struct Chat {
    dir: tempfile::TempDir,
    space: SpaceKey,
}

impl Chat {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let space = SpaceKey {
            id: "sp-a".into(),
            root: root.to_str().unwrap().into(),
        };
        Self { dir, space }
    }

    fn workspace(&self) -> PathBuf {
        self.dir.path().join("workspace.json")
    }

    /// One reply, saved the way its header reads it.
    fn reply(&self, turn: &str, model: Option<&str>, [output, input, cached, total]: [u32; 4]) {
        let mut chat = open(&self.workspace(), &self.space).unwrap();
        let key = TurnKey {
            space: self.space.clone(),
            activation: 1,
            generation: chat.recover().unwrap().generation,
            turn: turn.into(),
        };
        let message = Message {
            text: "hello",
            images: &[],
            caller: None,
        };
        chat.submit(turn, message, &key, "desktop", ChatEngine::Codex, model)
            .unwrap();
        let stats = ReplyStats {
            output,
            input: Some(input),
            cached: Some(cached),
            total: Some(total),
            model_ms: None,
        };
        for (state, stats) in [
            (TurnState::Running, None),
            (TurnState::Completed, Some(stats)),
        ] {
            let record = ChatRecord {
                version: 1,
                seq: 0,
                timestamp_ms: 0,
                revision: 0,
                turn: Some(turn.into()),
                request: None,
                source: "bot".into(),
                engine: ChatEngine::Codex,
                model: model.map(String::from),
                item: ChatItem::Turn {
                    state,
                    stats,
                    context: None,
                    reason: None,
                },
            };
            chat.append(record, Durability::Sync).unwrap();
        }
    }

    fn ledger(&self, action: &str) -> Value {
        // Two steps in one millisecond would have no order.
        std::thread::sleep(std::time::Duration::from_millis(3));
        // Not change_time(): other tests push that shared clock ahead of the chat's.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let value = crate::modules::agent_usage::execute_in(
            &self.dir.path().join("home"),
            &ledger_path(&self.workspace(), &self.space.id, &self.space.root).unwrap(),
            Path::new(&self.space.root),
            vec![],
            action,
            now,
        );
        std::thread::sleep(std::time::Duration::from_millis(3));
        value
    }

    fn rows(&self) -> Vec<Value> {
        record_replies(&self.workspace(), &self.space).unwrap();
        self.ledger("read")["rows"].as_array().unwrap().clone()
    }
}

#[test]
fn coordinator_replies_are_recorded_once_with_the_tokens_of_their_header() {
    let chat = Chat::new();
    // Written before anything recorded them, as in a chat from an older version.
    chat.reply("one", Some("gpt-6.3-astra"), [300, 86_000, 80_000, 86_300]);
    chat.reply("two", None, [900, 159_000, 0, 159_900]);
    let rows = chat.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let total = |row: &Value| {
        ["input", "output", "cacheRead", "cacheWrite"]
            .iter()
            .map(|name| row[name].as_u64().unwrap())
            .sum::<u64>()
    };
    assert_eq!(
        rows.iter().map(total).collect::<Vec<_>>(),
        [86_300, 159_900]
    );
    for row in &rows {
        assert_eq!(row["provider"], "codex");
        assert_eq!(row["workerName"], "Coordinator");
        assert_eq!(row["worker"], "coordinator");
    }
    assert!(rows[0]["estimatedCostMicros"].is_u64());
    // The engine's own default model has no name, so no price either.
    assert_eq!(rows[1]["estimatedCostMicros"], json!(null));
    assert_eq!(chat.rows().len(), 2, "a second read counts nothing twice");
}

#[test]
fn coordinator_replies_follow_stop_and_clear() {
    let chat = Chat::new();
    let reply = |turn| chat.reply(turn, None, [1, 2, 0, 3]);
    chat.ledger("enable");
    reply("one");
    assert_eq!(chat.rows().len(), 1);
    chat.ledger("disable");
    reply("two");
    assert_eq!(chat.rows().len(), 1, "stopped");
    chat.ledger("enable");
    reply("three");
    assert_eq!(
        chat.rows().len(),
        2,
        "what was spent while stopped stays out"
    );
    chat.ledger("clear");
    assert_eq!(chat.rows().len(), 0, "cleared rows do not come back");
    reply("four");
    assert_eq!(chat.rows().len(), 1);
}

#[test]
fn a_space_without_a_chat_gets_none() {
    let chat = Chat::new();
    assert!(chat.rows().is_empty());
    let made = std::fs::read_dir(chat.dir.path()).unwrap().flatten();
    let names: Vec<_> = made.map(|e| e.file_name()).collect();
    assert!(
        !names
            .iter()
            .any(|n| n.to_string_lossy().starts_with("coordinator-")),
        "{names:?}"
    );
}

#[test]
fn a_worker_in_its_own_worktree_is_recorded() {
    for provider in ["claude", "codex"] {
        let mut rig = Rig::new(provider);
        let worktree = rig.dir.join("home/.tyller/worktrees/project/t1");
        std::fs::create_dir_all(&worktree).unwrap();
        rig.workers = super::super::super::worker_host::tests::working_in(
            &rig.spaces[0],
            1,
            worktree.to_str().unwrap(),
        );
        let log = |rig: &mut Rig, at| {
            let root = std::mem::replace(&mut rig.root, worktree.clone());
            rig.log(S1, at, 100);
            rig.root = root;
        };
        let changes = rig.set(1, Some(S1), 5);
        rig.record(changes);
        log(&mut rig, 10);
        let rows = rig.run(0, "refresh", 20)["rows"].clone();
        assert_eq!(rows.as_array().unwrap().len(), 1, "{provider}: {rows}");
        assert_eq!(rows[0]["input"], 100, "{provider}");
        // What is still unread when the worker is gone is read from its folder too.
        log(&mut rig, 30);
        let changes = rig.set(1, None, 40);
        rig.workers = Workers::default();
        rig.record(changes);
        let rows = rig.run(0, "refresh", 50)["rows"].clone();
        assert_eq!(rows.as_array().unwrap().len(), 2, "{provider}: {rows}");
        let _ = std::fs::remove_dir_all(&rig.dir);
    }
}

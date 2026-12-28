use super::*;
use std::{fs, io::Write};
use TurnState::*;
mod history;
struct Fixture {
    _dir: tempfile::TempDir,
    workspace: PathBuf,
    key: TurnKey,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            workspace: dir.path().join("workspace.json"),
            _dir: dir,
            key: TurnKey {
                space: SpaceKey {
                    id: "space".into(),
                    root: "/root-a".into(),
                },
                activation: 1,
                generation: 1,
                turn: "one".into(),
            },
        }
    }
    fn open(&self) -> Box<dyn Journal> {
        open(&self.workspace, &self.key.space).unwrap()
    }
    fn dir(&self) -> PathBuf {
        directory(&self.workspace, &self.key.space).unwrap()
    }
    fn segment(&self) -> PathBuf {
        self.dir().join("0000000000000000.jsonl")
    }
    fn send(&self, j: &mut dyn Journal, text: &str) -> Result<Receipt, String> {
        j.accept(
            "request",
            text,
            &self.key,
            "desktop",
            ChatEngine::Codex,
            None,
        )
    }
    fn running(&self) -> Box<dyn Journal> {
        let mut j = self.open();
        self.send(&mut *j, "hello").unwrap();
        append(&mut *j, state(Running));
        j
    }
}
fn record(item: ChatItem) -> ChatRecord {
    ChatRecord {
        version: 0,
        seq: 0,
        timestamp_ms: 0,
        revision: 0,
        turn: Some("one".into()),
        request: None,
        source: "host".into(),
        engine: ChatEngine::Codex,
        model: None,
        item,
    }
}
fn append(j: &mut dyn Journal, item: ChatItem) -> u64 {
    j.append(record(item), Durability::Sync).unwrap()
}
fn state(state: TurnState) -> ChatItem {
    ChatItem::Turn {
        state,
        reason: None,
    }
}
fn answer(text: &str, partial: bool) -> ChatItem {
    ChatItem::Assistant {
        batch: None,
        text: text.into(),
        partial,
        truncated: false,
    }
}

#[test]
fn concurrent_keys_and_restart() {
    let f = Fixture::new();
    let mut handles = Vec::new();
    for n in 0..8 {
        let mut j = f.open();
        let mut key = f.key.clone();
        key.turn = n.to_string();
        handles.push(std::thread::spawn(move || {
            j.accept(
                "request",
                if n % 2 == 0 { "a" } else { "b" },
                &key,
                "desktop",
                ChatEngine::Codex,
                None,
            )
        }));
    }
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok: Vec<_> = results.iter().flatten().collect();
    assert_eq!(ok.len(), 4);
    assert_eq!(ok.iter().filter(|r| !r.duplicate).count(), 1);
    assert!(ok.iter().all(|r| r.turn == ok[0].turn && r.seq == 1));
    let mut j = f.open();
    let text = if results[0].is_ok() { "a" } else { "b" };
    let receipt = f.send(&mut *j, text).unwrap();
    assert!(receipt.duplicate);
    assert_eq!(receipt.turn, ok[0].turn);
    assert_eq!(j.recover().unwrap().queued, [receipt.turn]);
    assert_eq!(j.page(None).unwrap().records.len(), 2);
}

#[test]
fn escaped_unicode_and_bounded_pages() {
    let f = Fixture::new();
    let mut j = f.open();
    let input = "\u{1}界\n\\\"a".repeat(INPUT_BYTES / 8);
    assert_eq!(input.len(), INPUT_BYTES);
    assert!(f.send(&mut *j, &format!("{input}a")).is_err());
    f.send(&mut *j, &input).unwrap();
    append(&mut *j, state(Running));
    let output = "界\0".repeat(100_000);
    append(&mut *j, answer(&output, false));
    append(&mut *j, state(Completed));
    drop(j);
    let j = f.open();
    let mut pages = Vec::new();
    let mut before = None;
    loop {
        let page = j.page(before).unwrap();
        assert!(serde_json::to_vec(&page).unwrap().len() <= PAGE_BYTES);
        before = page.next_before;
        pages.push(page.records);
        if before.is_none() {
            break;
        }
    }
    assert!(pages.len() > 1);
    let mut user = String::new();
    let mut assistant = String::new();
    for r in pages.into_iter().rev().flatten() {
        match r.item {
            ChatItem::User { text, .. } => user += &text,
            ChatItem::Assistant { text, .. } => assistant += &text,
            _ => {}
        }
    }
    assert_eq!(user, input);
    assert_eq!(assistant, output);
    assert!(fs::read_to_string(f.segment())
        .unwrap()
        .lines()
        .all(|l| l.len() < RECORD_BYTES));
}

#[test]
fn rotation_compacts_deltas_and_preserves_decisions() {
    let f = Fixture::new();
    let mut j = f.running();
    append(&mut *j, answer("first", true));
    append(&mut *j, answer(" second", true));
    let decision = append(
        &mut *j,
        ChatItem::Tool {
            name: "status".into(),
            summary: "denied".into(),
            allowed: false,
        },
    );
    assert!(j
        .append(
            record(ChatItem::Worker {
                run: "run".into(),
                task: None,
                summary: "x".repeat(TOOL_BYTES + 1)
            }),
            Durability::Sync
        )
        .is_err());
    for _ in 0..60 {
        append(&mut *j, answer("ok", false));
    }
    assert_eq!(j.page(None).unwrap().records.len(), 50);
    append(&mut *j, answer(&"z".repeat(SEGMENT_BYTES), false));
    let rev = append(&mut *j, state(Completed));
    drop(j);
    assert!(f.dir().join("0000000000000001.jsonl").exists());
    let j = f.open();
    assert!(matches!(
        j.read(decision).unwrap().unwrap().item,
        ChatItem::Tool { allowed: false, .. }
    ));
    let mut cursor = None;
    let mut prev = rev + 1;
    let mut total = 0;
    let mut partial = String::new();
    loop {
        let page = j.page(cursor).unwrap();
        for r in page.records.into_iter().rev() {
            assert!(r.seq < prev);
            prev = r.seq;
            if let ChatItem::Assistant {
                text, partial: p, ..
            } = r.item
            {
                if p {
                    partial = text
                } else {
                    total += text.len()
                }
            }
        }
        cursor = page.next_before;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(partial, "first second");
    assert_eq!(total, SEGMENT_BYTES + 120);
    assert_eq!(prev, 1);
}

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
fn disk_full_blocks_acknowledgement() {
    let f = Fixture::new();
    let mut disk = Disk::open(&f.dir()).unwrap();
    disk.full = true;
    disk.bytes = WARN_BYTES;
    let mut j = Handle(Arc::new(Slot::from(Ok(Mutex::new(Writer {
        space: f.key.space.clone(),
        disk,
        index: Index {
            generation: 1,
            ..Default::default()
        },
        read_only: false,
    })))));
    assert!(j.snapshot(1).unwrap().storage_warning);
    assert!(f.send(&mut j, "hello").is_err());
    assert!(j.recover().unwrap().read_only);
    assert!(j.page(None).unwrap().records.is_empty());
}

#[test]
fn isolated_private_notes_and_removal() {
    let f = Fixture::new();
    let mut j = f.open();
    let mut other = f.key.space.clone();
    other.root = "/root-b".into();
    f.send(&mut *j, "hello").unwrap();
    let b = open(&f.workspace, &other).unwrap();
    assert!(b.page(None).unwrap().records.is_empty());
    assert!(remove(&f.workspace, &f.key.space).is_err());
    let notes = f.dir().join("MEMORY.md");
    assert!(notes.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [f.dir(), notes, f.segment()] {
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
    }
    drop(j);
    remove(&f.workspace, &f.key.space).unwrap();
    assert!(!f.dir().exists());
    assert!(directory(&f.workspace, &other).unwrap().exists());
}

#[test]
fn missing_complete_line_is_corruption() {
    let f = Fixture::new();
    let mut j = f.running();
    append(&mut *j, answer("lost", true));
    append(&mut *j, state(Completed));
    drop(j);
    let data = fs::read_to_string(f.segment()).unwrap();
    let kept: String = data
        .split_inclusive('\n')
        .filter(|line| !line.contains("lost"))
        .collect();
    fs::write(f.segment(), kept).unwrap();
    assert!(f.open().snapshot(1).unwrap().read_only);
}

#[test]
fn archive_is_explicit_and_independent() {
    let f = Fixture::new();
    let mut j = f.open();
    f.send(&mut *j, "token = getToken()").unwrap();
    fs::write(f.dir().join("notes.md"), "approved").unwrap();
    let archive = archive(&f.workspace, &f.key.space, f.workspace.parent().unwrap()).unwrap();
    assert_eq!(
        fs::read(archive.join("0000000000000000.jsonl")).unwrap(),
        fs::read(f.segment()).unwrap()
    );
    assert_eq!(
        fs::read_to_string(archive.join("notes.md")).unwrap(),
        "approved"
    );
    assert!(!archive.join("writer.lock").exists());
    assert_eq!(j.page(None).unwrap().records.len(), 2);
}

#[test]
fn durable_tool_claim_prevents_duplicate_after_restart() {
    use serde_json::json;
    let ops = "task_create agent_spawn agent_assign task_update ask_owner";
    for op in ops.split_whitespace() {
        for interrupted in [true, false] {
            let f = Fixture::new();
            let j = f.running();
            let args = json!({"requestId":"tool-id","title":"private brief","revision":1});
            let receipt = json!({"task":1,"status":"created","revision":2});
            let effect = f._dir.path().join("effects");
            let first = std::panic::catch_unwind(|| {
                receipts::once(&f.workspace, &f.key, op, &args, || {
                    fs::write(&effect, "started").unwrap();
                    if interrupted {
                        panic!("host terminated after dispatch")
                    }
                    Ok(receipt.clone())
                })
            });
            assert_eq!(first.is_err(), interrupted);
            assert!(effect.exists());
            drop(j);
            let mut reopened = f.open();
            assert_eq!(reopened.page(None).unwrap().records.iter().any(|r|
                matches!(&r.item, ChatItem::Turn { reason: Some(reason), .. } if reason == "effect_uncertain")
            ), interrupted);
            let key = TurnKey {
                turn: "two".into(),
                ..f.key.clone()
            };
            reopened
                .accept("next", "retry", &key, "desktop", ChatEngine::Codex, None)
                .unwrap();
            let mut running = record(state(Running));
            running.turn = Some(key.turn.clone());
            reopened.append(running, Durability::Sync).unwrap();
            let replay = receipts::once(&f.workspace, &key, op, &args, || {
                panic!("duplicate dispatch")
            });
            if interrupted {
                assert_eq!(replay.unwrap_err(), "effect_uncertain");
            } else {
                assert_eq!(replay.unwrap(), receipt);
            }
            if op != "task_update" {
                let bad = json!({"requestId":"tool-id","title":"changed"});
                let conflict = receipts::once(&f.workspace, &key, op, &bad, || panic!());
                assert_eq!(conflict.unwrap_err(), "request_conflict");
            }
            let log = fs::read_to_string(f.segment()).unwrap();
            assert!(!log.contains("private brief"));
        }
    }
}

#[test]
fn metadata_does_not_read_history() {
    let f = Fixture::new();
    let j = f.running();
    let snapshot = j.snapshot(7).unwrap();
    fs::write(f.segment(), b"").unwrap();
    assert!(j.page(None).is_err());
    let (engine, change) = j.metadata(7).unwrap();
    assert_eq!(engine, snapshot.engine);
    assert_eq!(change.activation_epoch, 7);
    assert_eq!(change.revision, snapshot.change.revision);
    assert_eq!(change.generation, snapshot.change.generation);
}
mod images;

#[cfg(target_os = "linux")]
#[test]
fn restart_probe_writer_killed_mid_turn() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;
    let f = Fixture::new();
    if let Some(path) = std::env::var_os("TYLLER_TEST_RESTART_WORKSPACE") {
        let mut child = f;
        child.workspace = path.into();
        let mut j = child.running();
        append(
            &mut *j,
            ChatItem::EffectStarted {
                operation: "codex_turn".into(),
            },
        );
        append(&mut *j, answer("visible", true));
        Command::new("/bin/kill")
            .args(["-9", &std::process::id().to_string()])
            .status()
            .unwrap();
        panic!("writer survived");
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env("TYLLER_TEST_RESTART_WORKSPACE", &f.workspace)
        .env("TMPDIR", f._dir.path())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9));
    for _ in 0..2 {
        let mut j = f.open();
        assert_eq!(j.recover().unwrap().uncertain, ["one"]);
        assert!(f.send(&mut *j, "hello").unwrap().duplicate);
        let page = j.page(None).unwrap();
        assert_eq!(
            page.records
                .iter()
                .filter(|r| matches!(
                    r.item,
                    ChatItem::Turn {
                        state: Uncertain,
                        ..
                    }
                ))
                .count(),
            1
        );
        assert!(page.records.iter().any(
            |r| matches!(&r.item, ChatItem::Assistant {text, partial:true,..} if text=="visible")
        ));
    }
}

#[test]
fn restart_distinguishes_pending_approval_from_an_open_file_action() {
    for phase in ["review", "starting", "finished"] {
        let f = Fixture::new();
        let mut j = f.running();
        for stage in ["review", "starting", "finished"] {
            let mut r = record(ChatItem::Tool {
                name: "file_write".into(),
                summary: "Replace src/demo.rs".into(),
                allowed: stage != "review",
            });
            r.request = Some(format!("{stage}/a"));
            r.source = "tool".into();
            j.append(r, Durability::Sync).unwrap();
            if stage == phase {
                break;
            }
        }
        drop(j);
        let j = f.open();
        let cut = j.interruption().unwrap().unwrap();
        assert_eq!(cut.automatic, phase != "review");
        let saved = j.saved("one").unwrap().unwrap();
        assert!(saved.origin.is_none());
        if phase == "starting" {
            assert_eq!(saved.effects, ["file_write Replace src/demo.rs"]);
        } else {
            assert!(saved.effects.is_empty());
        }
    }
}

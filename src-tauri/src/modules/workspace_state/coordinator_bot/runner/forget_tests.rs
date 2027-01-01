use super::*;
use memory::review::{record, runs, Pair, Run, Why};
use memory::Document;

const NOTE: &str = "Monthly totals are exported as PDF files";
const OLDER: &str = "Monthly totals are exported as CSV files";
const OTHER: &str = "The warehouse opens at seven";
const EARLIER: &str = "The warehouse opens at eight";

fn dir(p: &Path) -> std::path::PathBuf {
    let c = fresh(p);
    journal::directory(&c.workspace, &c.space).unwrap()
}
/// Every byte of memory: the notes, the topics, the tidy runs and its state.
fn memory_bytes(p: &Path) -> String {
    let dir = dir(p);
    let names = [
        "MEMORY.md",
        "SOUL.md",
        "memory-tidy.json",
        "memory-state.json",
        "memory-recall.json",
    ];
    let mut files: Vec<_> = names.map(|name| dir.join(name)).into();
    if let Ok(topics) = std::fs::read_dir(dir.join("memory")) {
        files.extend(topics.map(|e| e.unwrap().path()));
    }
    let read = |file: &std::path::PathBuf| std::fs::read_to_string(file).unwrap_or_default();
    files.iter().map(read).collect::<String>().to_lowercase()
}
/// The chat, the reminders and everything else that is no memory, byte by byte.
fn rest(p: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let files = std::fs::read_dir(dir(p)).unwrap().map(|e| e.unwrap());
    files
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| (e.file_name().into_string().unwrap(), e.path()))
        // Windows refuses to read the lock of the open journal.
        .filter(|(name, _)| !name.to_lowercase().starts_with("memory") && name != "writer.lock")
        .map(|(name, path)| (name, std::fs::read(path).unwrap()))
        .collect()
}
/// Nothing changed or went. The chat only got new lines at its end.
fn untouched(before: &std::collections::BTreeMap<String, Vec<u8>>, p: &Path) {
    let after = rest(p);
    for (name, bytes) in before {
        if name.ends_with(".jsonl") {
            assert!(after[name].starts_with(bytes), "{name}");
        } else if name != "index.json" {
            assert_eq!(&after[name], bytes, "{name}");
        }
    }
}
fn tidied(older: &str, newer: &str, why: Why) -> (Pair, Why) {
    let line = |day: u8, text: &str| format!("- 2026-01-{day:02} {text}");
    let (older, newer) = (line(1, older), line(9, newer));
    (Pair { older, newer }, why)
}
fn run(id: &str, gone: Vec<(Pair, Why)>) -> Run {
    Run {
        id: id.into(),
        at: 1,
        engine: ChatEngine::Codex,
        model: None,
        result: "Read".into(),
        gone,
        undone: false,
    }
}
fn save(w: &mut Writer, h: &Fake, p: &Path, text: &str) {
    let revision = Document::load(&dir(p), "index").unwrap().revision;
    let save = ChatAction::MemorySave {
        generation: w.change.generation,
        document: "index".into(),
        text: text.into(),
        revision,
    };
    w.apply(h, fresh(p), save).unwrap();
}
fn undo(w: &mut Writer, h: &Fake, p: &Path, token: &str) -> Result<(), String> {
    let undo = ChatAction::MemoryUndo {
        generation: w.change.generation,
        undo: token.into(),
    };
    w.apply(h, fresh(p), undo).map(|_| ())
}
fn says(w: &mut Writer, turn: &str, text: &str, partial: bool) {
    let item = ChatItem::Assistant {
        batch: Some(1),
        text: text.into(),
        partial,
        truncated: false,
        shape: None,
    };
    w.append(Some(turn), item, Durability::Sync).unwrap();
}
fn undos(w: &Writer) -> Vec<String> {
    let rows = w.journal.page(None).unwrap().records.into_iter();
    let undo = |r: ChatRecord| match r.item {
        ChatItem::MemoryUpdated { undo, .. } if !undo.is_empty() => Some(undo),
        _ => None,
    };
    rows.filter_map(undo).collect()
}

#[test]
fn a_forgotten_note_is_in_no_memory_file_and_no_undo_brings_it_back() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    let j = start(&mut w, &h, p, "a", "Set up the notes");
    let topic = format!("# Exports\n{NOTE}\nKeep three copies");
    call(&mut w, "write", json!({"document":"exports","text":topic})).unwrap();
    finish(&mut w, j);
    save(&mut w, &h, p, &[NOTE, OTHER, OLDER, EARLIER].join("\n"));
    let gone = |w: &mut Writer, id: &str, older: &str, newer: &str| {
        let text = Document::load(&dir(p), "index").unwrap().text;
        let line = |note: &str| text.lines().find(|l| l.ends_with(note)).unwrap().to_owned();
        let pair = Pair {
            older: line(older),
            newer: line(newer),
        };
        w.tidy_notes(run(id, vec![]), vec![(pair, Why::Replaced)])
            .unwrap();
    };
    gone(&mut w, "tidy-2", OLDER, NOTE);
    gone(&mut w, "tidy-3", EARLIER, OTHER);
    for words in ["exported as pdf", "exported as csv"] {
        assert!(memory_bytes(p).contains(words));
    }
    let j = start(&mut w, &h, p, "b", &format!("Forget that {NOTE}"));
    call(&mut w, "forget", json!({"fact":NOTE})).unwrap();
    finish(&mut w, j);
    let check = || {
        let all = memory_bytes(p);
        for words in ["exported", "as pdf", "as csv"] {
            assert!(!all.contains(words), "{words}");
        }
        assert!(all.contains("keep three copies") && all.contains("warehouse"));
        assert!(runs(&dir(p)).unwrap()[0].gone.is_empty());
    };
    check();
    drop(w);
    let mut w = reopen(p);
    for token in ["tidy-2", ""] {
        assert!(undo(&mut w, &h, p, token).is_err());
    }
    // Another run keeps its undo.
    undo(&mut w, &h, p, "tidy-3").unwrap();
    assert!(memory_bytes(p).contains("opens at eight"));
    check();
}

#[test]
fn the_chat_and_all_else_outside_memory_stay_as_they_were() {
    // Also for a note of one word, which stands in many places.
    for note in [NOTE, "indigo"] {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let h = Fake::default();
        let mut w = reopen(p);
        let j = start(
            &mut w,
            &h,
            p,
            "a",
            &format!("Remember: {note}. Is {note} right?"),
        );
        call(&mut w, "remember", json!({"fact":note})).unwrap();
        says(&mut w, &j.key.turn, &format!("Yes, {note} it is"), true);
        says(&mut w, &j.key.turn, &format!("Yes, {note} it is."), false);
        finish(&mut w, j);
        let closed = Closure {
            task: 3,
            revision: 2,
            title: note.into(),
            result: format!("Done. {note}"),
            links: vec![],
            verdict: None,
            report: None,
            decision: Some(format!("How? {note}")),
            follow_up: None,
        };
        w.append(None, ChatItem::Closed(closed), Durability::Sync)
            .unwrap();
        let state = format!(r#"{{"tasks":{{"3":"{note}"}}}}"#);
        std::fs::write(dir(p).join("other.json"), state).unwrap();
        w.wake.save(&w).unwrap();
        let (before, page) = (rest(p), w.journal.page(None).unwrap().records);
        assert!(before.keys().any(|name| name == "wake.json"));

        let j = start(&mut w, &h, p, "b", "Forget that note");
        call(&mut w, "forget", json!({"fact":note})).unwrap();
        says(&mut w, &j.key.turn, &format!("Removed: {note}"), false);
        finish(&mut w, j);
        untouched(&before, p);
        assert!(!memory_bytes(p).contains(&note.to_lowercase()));
        drop(w);
        let mut w = reopen(p);
        untouched(&before, p);
        let after = w.journal.page(None).unwrap().records;
        assert_eq!(json!(after[..page.len()]), json!(page));
        // The owner still finds it. The agents get no chat from before the forget.
        let ChatReply::Search { hits, .. } = w.journal.search(note, None).unwrap() else {
            panic!()
        };
        assert!(hits.len() >= 4);
        let j = start(&mut w, &h, p, "c", "Hello");
        assert!(!j.extra.contains(note));
        finish(&mut w, j);
    }
}

#[test]
fn the_bot_cannot_add_a_forgotten_note_again_unless_the_owner_asks() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    save(&mut w, &h, p, &format!("{NOTE}\n{OTHER}"));
    let j = start(&mut w, &h, p, "a", &format!("Forget that {NOTE}"));
    call(&mut w, "forget", json!({"fact":NOTE})).unwrap();
    let again = NOTE.to_uppercase() + "!";
    let refused = |w: &mut Writer| {
        let topic = json!({"document":"exports","text":format!("# Exports\n- {again}")});
        for (op, args) in [
            ("remember", json!({"fact":again})),
            ("update", json!({"previous":OTHER,"fact":again})),
            ("write", topic),
        ] {
            assert_eq!(call(w, op, args).unwrap_err(), "memory_forgotten", "{op}");
        }
        assert!(!memory_bytes(p).contains("exported"));
    };
    refused(&mut w);
    finish(&mut w, j);
    drop(w);
    // It holds after a restart. Other notes are free.
    let mut w = reopen(p);
    let j = start(&mut w, &h, p, "b", "Tidy up my notes, please");
    refused(&mut w);
    call(&mut w, "remember", json!({"fact":"Ship on Friday"})).unwrap();
    finish(&mut w, j);
    let j = start(
        &mut w,
        &h,
        p,
        "c",
        "Remember that totals are exported as PDF files",
    );
    call(&mut w, "remember", json!({"fact":NOTE})).unwrap();
    finish(&mut w, j);
    // Wanted again, so it is a note like any other. The owner may also type it.
    let j = start(&mut w, &h, p, "d", "Go on");
    call(&mut w, "update", json!({"previous":NOTE,"fact":OLDER})).unwrap();
    call(&mut w, "forget", json!({"fact":OLDER})).unwrap();
    finish(&mut w, j);
    save(&mut w, &h, p, OLDER);
    assert!(memory_bytes(p).contains("as csv"));
}

#[test]
fn a_note_deleted_in_the_editor_has_no_undo_and_a_corrected_one_has() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    save(&mut w, &h, p, &format!("{NOTE}\n{OTHER}"));
    save(&mut w, &h, p, &format!("{OLDER}\n{OTHER}"));
    let token = undos(&w).pop().unwrap();
    undo(&mut w, &h, p, &token).unwrap();
    let kept = undos(&w).len();
    // One line out and an unrelated one in is no correction.
    save(&mut w, &h, p, &format!("{NOTE}\nShip on Friday"));
    assert_eq!(undos(&w).len(), kept);
    assert!(!memory_bytes(p).contains("warehouse"));
    assert!(memory_bytes(p).contains("exported as pdf"));
}

#[test]
fn a_note_that_only_a_record_still_holds_can_be_forgotten() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    save(&mut w, &h, p, OTHER);
    let pairs = vec![
        tidied(NOTE, OTHER, Why::Same),
        tidied(OLDER, "Else", Why::Same),
    ];
    record(&dir(p), run("tidy-1", pairs)).unwrap();
    let j = start(&mut w, &h, p, "a", "Forget the PDF note");
    assert!(call(&mut w, "forget", json!({"fact":"Never saved"})).is_err());
    call(&mut w, "forget", json!({"fact":NOTE})).unwrap();
    assert!(!memory_bytes(p).contains("as pdf") && memory_bytes(p).contains("as csv"));
    // The turn can go on with its tools.
    call(&mut w, "remember", json!({"fact":"Ship on Friday"})).unwrap();
    finish(&mut w, j);
    // Nobody can read a damaged record, so it goes as a whole.
    std::fs::write(dir(p).join("memory-tidy.json"), format!("{{ {OLDER}")).unwrap();
    save(&mut w, &h, p, "Ship on Friday");
    assert!(!memory_bytes(p).contains("as csv"));
}

#[cfg(unix)]
#[test]
fn recall_copy_is_filtered_before_matching_and_offsets_after_restart() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    let note = "Orchid7921 amber lantern";
    let copy = "ORCHID7921   Amber lantern";
    let j = start(&mut w, &h, p, "a", note);
    call(&mut w, "remember", json!({"fact":note})).unwrap();
    call(
        &mut w,
        "write",
        json!({"document":"exports","text":format!("Keep this. Example: {copy}. Keep that.")}),
    )
    .unwrap();
    finish(&mut w, j);
    let closure = |task| Closure {
        task,
        revision: 1,
        title: format!("Export {copy}"),
        result: format!("Success {}{note}. Retain 27", "x ".repeat(800)),
        links: vec![],
        verdict: None,
        report: None,
        decision: Some(format!("Approved {copy}")),
        follow_up: None,
    };
    w.append(None, ChatItem::Closed(closure(8)), Durability::Sync)
        .unwrap();
    let j = start(&mut w, &h, p, "b", "Forget it");
    assert!(w
        .history(json!({"closed":true,"query":"orchid7921"}))
        .unwrap()["messages"][0]
        .is_object());
    call(&mut w, "forget", json!({"fact":note})).unwrap();
    finish(&mut w, j);
    w.append(None, ChatItem::Closed(closure(9)), Durability::Sync)
        .unwrap();
    let j = start(&mut w, &h, p, "c", "Keep track");
    says(&mut w, &j.key.turn, &format!("Status: {copy}"), false);
    finish(&mut w, j);
    let before = rest(p);
    drop(w);
    let mut w = reopen(p);
    let j = start(&mut w, &h, p, "d", "Report");
    for closed in [true, false] {
        let history = |args| w.history(args).unwrap()["messages"].clone();
        assert_eq!(
            history(json!({"closed":closed,"query":"orchid7921"})),
            json!([])
        );
        let query = if closed { "retain" } else { "status" };
        let hit = history(json!({"closed":closed,"query":query}));
        if closed {
            assert_eq!(hit.as_array().unwrap().len(), 2);
            let old = history(json!({"closed":true,"seq":hit[1]["seq"],"offset":5}));
            assert!(old[0]["text"].as_str().unwrap().contains("Retain 27"));
            assert!(!old.to_string().to_lowercase().contains("orchid7921"));
        }
        let row = history(json!({"closed":closed,"seq":hit[0]["seq"]}));
        assert!(row[0]["text"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains(query));
        assert!(!row.to_string().to_lowercase().contains("orchid7921"));
    }
    assert!(!j.extra.to_lowercase().contains("orchid7921"));
    let bytes = memory_bytes(p);
    assert!(!bytes.contains("orchid7921"));
    assert!(bytes.contains("keep this") && bytes.contains("keep that"));
    untouched(&before, p);
}

#[test]
fn recall_retains_first_and_last_of_101_removals() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    let notes = (0..101).map(|n| format!("lilac{n:04}")).collect::<Vec<_>>();
    save(&mut w, &h, p, &notes.join("\n"));
    let writes = std::time::Instant::now();
    for i in 1..=notes.len() {
        save(&mut w, &h, p, &notes[i..].join("\n"));
    }
    eprintln!(
        "101 memory removals with persistence: {:?}",
        writes.elapsed()
    );
    assert!(!memory_bytes(p).contains("lilac"));
    drop(w);
    let mut w = reopen(p);
    let _j = start(&mut w, &h, p, "a", "Status");
    for fact in [&notes[0], &notes[100]] {
        assert_eq!(
            call(&mut w, "remember", json!({"fact":fact})).unwrap_err(),
            "memory_forgotten"
        );
    }
}

#[test]
fn recall_projection_covers_comments_questions_workers_and_another_space() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let h = Fake::default();
    let mut w = reopen(p);
    let note = "Mauve342 orange";
    let copy = "Keep: MAUVE342   orange, version two";
    save(&mut w, &h, p, note);
    save(&mut w, &h, p, "");
    let row = json!({"title":note, "comment":copy, "decision":{"questions":[{"question":note, "answer":{"text":copy}}]}, "status":"needs_you"});
    let mut work = context::Work {
        tasks: vec![row.clone()],
        follow: vec![json!({"summary":copy})],
        workers: json!([{"report":copy}]),
        ..Default::default()
    };
    w.memory.sanitize_work(&mut work);
    let copy = json!([work.tasks, work.workers, work.follow]).to_string();
    assert!(!copy.to_lowercase().contains("mauve342"));
    assert!(copy.contains("version two") && copy.contains("needs_you"));
    assert_eq!(row["title"], note);
    let c = fresh(p);
    let mut other = c.space.clone();
    other.id.push('x');
    assert_eq!(other.recall(&c.workspace).unwrap().redact(note), note);
    let mut original = row.clone();
    c.space.recall(&c.workspace).unwrap().project(&mut original);
    assert_eq!(original, json!(work.tasks[0]));
    let j = start(&mut w, &h, p, "a", "Report");
    assert_eq!(
        call(
            &mut w,
            "remember",
            json!({"fact":"Example: Mauve342 orange."})
        )
        .unwrap_err(),
        "memory_forgotten"
    );
    call(&mut w, "remember", json!({"fact":"Mauve342 oranges"})).unwrap();
    finish(&mut w, j);
    let ChatReply::Preview { review, full, .. } =
        w.preview(&h, &c, ChatEngine::Claude, None).unwrap()
    else {
        panic!()
    };
    assert!(full.contains("Mauve342 oranges"));
    w.confirm(&h, &c, ChatEngine::Claude, &review, Sharing::Full)
        .unwrap();
    let j = start(&mut w, &h, p, "b", "Continue");
    assert!(j.extra.contains("Mauve342 oranges"));
    assert_ne!(w.memory.redact(note), note);
}

#[test]
fn recall_filters_goal_and_open_title_in_preview_and_next_engine() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    save(&mut w, &h, p, "open ticket\nAster192");
    save(&mut w, &h, p, "");
    w.new_conversation(&fresh(p)).unwrap();
    let j = start(&mut w, &h, p, "a", "Go ahead with Aster192");
    assert!(!j.extra.contains("open ticket"));
    finish(&mut w, j);
    let ChatReply::Preview {
        review,
        full,
        without_notes,
        ..
    } = w.preview(&h, &fresh(p), ChatEngine::Claude, None).unwrap()
    else {
        panic!()
    };
    for text in [&full, &without_notes] {
        assert!(!text.contains("Aster192") && !text.contains("open ticket"));
        assert!(text.contains("Go ahead"));
    }
    w.confirm(&h, &fresh(p), ChatEngine::Claude, &review, Sharing::Full)
        .unwrap();
    let j = start(&mut w, &h, p, "b", "Continue");
    assert_eq!(j.extra, full);
}

#[path = "recall_input_tests.rs"]
mod input;

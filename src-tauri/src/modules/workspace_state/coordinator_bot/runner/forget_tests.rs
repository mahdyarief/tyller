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
/// Every byte that is stored for the Space.
fn stored(at: &Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all += &stored(&path);
        } else {
            all += &String::from_utf8_lossy(&std::fs::read(&path).unwrap());
        }
    }
    all.to_lowercase()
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
fn a_forgotten_note_is_in_no_stored_record_and_no_undo_brings_it_back() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    let j = start(&mut w, &h, p, "a", &format!("Please note: {NOTE}. Thanks"));
    call(&mut w, "remember", json!({"fact":OLDER})).unwrap();
    call(&mut w, "remember", json!({"fact":NOTE})).unwrap();
    call(&mut w, "remember", json!({"fact":OTHER})).unwrap();
    call(&mut w, "remember", json!({"fact":EARLIER})).unwrap();
    let topic = format!("# Exports\n{NOTE}\nKeep three copies");
    call(&mut w, "write", json!({"document":"exports","text":topic})).unwrap();
    // A reply that came in pieces, with the note across two of them.
    says(&mut w, &j.key.turn, "Noted: monthly totals are exp", true);
    says(&mut w, &j.key.turn, "orted as PDF files.", true);
    says(&mut w, &j.key.turn, &format!("Noted: {NOTE}."), false);
    let request = w.journal.page(None).unwrap().records[0].clone();
    finish(&mut w, j);
    let closed = Closure {
        task: 3,
        revision: 2,
        title: NOTE.into(),
        result: format!("Done. {NOTE}"),
        links: vec![],
        verdict: Some(format!("{NOTE}, checked")),
        report: None,
        decision: Some(format!("How? {NOTE}")),
        follow_up: None,
    };
    w.append(None, ChatItem::Closed(closed), Durability::Sync)
        .unwrap();
    w.tidy_notes(run("tidy-1", vec![]), vec![]).unwrap();
    // One run took only older words of the note away, the other also something else.
    save(
        &mut w,
        &h,
        p,
        &format!("{NOTE}\n{OTHER}\n{OLDER}\n{EARLIER}"),
    );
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
    assert_eq!(
        undos(&w).iter().filter(|u| u.starts_with("tidy-")).count(),
        2
    );
    for words in ["exported as pdf", "exported as csv"] {
        assert!(stored(&dir(p)).contains(words));
    }

    let j = start(&mut w, &h, p, "b", &format!("Forget that {NOTE}"));
    says(
        &mut w,
        &j.key.turn,
        "Forgetting monthly totals are ex",
        true,
    );
    call(&mut w, "forget", json!({"fact":NOTE})).unwrap();
    says(&mut w, &j.key.turn, "ported as PDF files", true);
    says(&mut w, &j.key.turn, &format!("Forgotten: {NOTE}"), false);
    finish(&mut w, j);

    let check = |w: &Writer| {
        let all = stored(&dir(p));
        for words in [
            "exported as pdf",
            "exported as csv",
            "are exported",
            "ported as",
        ] {
            assert!(!all.contains(words), "{words}");
        }
        assert!(all.contains("keep three copies") && all.contains("noted: "));
        assert!(!undos(w).contains(&"tidy-2".to_owned()));
        assert!(runs(&dir(p)).unwrap()[1].gone.is_empty());
        let ChatReply::Search { hits, .. } = w.journal.search("totals", None).unwrap() else {
            panic!()
        };
        assert!(hits.is_empty());
    };
    check(&w);
    drop(w);
    // The journal is whole, also after a restart, and can go on.
    let mut w = reopen(p);
    check(&w);
    let same = w.journal.page(None).unwrap().records[0].clone();
    assert_eq!((same.seq, same.turn), (request.seq, request.turn));
    for token in ["tidy-2", ""] {
        assert!(undo(&mut w, &h, p, token).is_err());
    }
    let j = start(&mut w, &h, p, "c", "What about exports?");
    assert!(!j.extra.to_lowercase().contains("totals are"));
    finish(&mut w, j);
    // Another run keeps its undo.
    undo(&mut w, &h, p, "tidy-3").unwrap();
    assert!(stored(&dir(p).join("memory")).contains("copies"));
    let notes = Document::load(&dir(p), "index").unwrap().text;
    assert!(notes.contains(EARLIER) && notes.contains(OTHER));
    check(&w);
}

#[test]
fn a_note_deleted_in_the_editor_goes_too_and_a_corrected_one_keeps_its_undo() {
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
    assert!(!stored(&dir(p)).contains("warehouse opens"));
    assert!(stored(&dir(p)).contains("exported as pdf"));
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
    assert!(!stored(&dir(p)).contains("as pdf") && stored(&dir(p)).contains("as csv"));
    // The turn can go on with its tools.
    call(&mut w, "remember", json!({"fact":"Ship on Friday"})).unwrap();
    finish(&mut w, j);
    // Nobody can read a damaged record, so it goes as a whole.
    std::fs::write(dir(p).join("memory-tidy.json"), format!("{{ {OLDER}")).unwrap();
    save(&mut w, &h, p, "Ship on Friday");
    assert!(!stored(&dir(p)).contains("as csv"));
}

#[test]
fn a_forget_that_fails_keeps_the_note_to_forget_again() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    save(&mut w, &h, p, &format!("{NOTE}\n{OTHER}"));
    let first = dir(p).join(format!("{:016}.jsonl", 0));
    let good = std::fs::read(&first).unwrap();
    std::fs::write(&first, b"damaged\n").unwrap();
    let j = |w: &mut Writer| {
        let doc = Document::load(&dir(p), "index").unwrap();
        w.document(
            &fresh(p),
            ChatAction::MemorySave {
                generation: 1,
                document: "index".into(),
                text: OTHER.into(),
                revision: doc.revision,
            },
        )
    };
    assert!(j(&mut w).is_err());
    assert!(Document::load(&dir(p), "index")
        .unwrap()
        .text
        .contains(NOTE));
    std::fs::write(&first, good).unwrap();
    j(&mut w).unwrap();
    assert!(!stored(&dir(p)).contains("exported"));
}

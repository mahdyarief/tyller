use super::*;
use memory::review::runs;

const OLD: &str = "- 2026-01-05 Monthly totals are exported as CSV files";
const NEW: &str = "- 2026-01-20 Monthly totals are exported as PDF files";
const RULE: &str = "- 2026-01-02 Never export monthly totals without tax";

fn notes(w: &Writer) -> String {
    let dir = journal::directory(&w.workspace, &w.space).unwrap();
    memory::Document::load(&dir, "index").unwrap().text
}
fn records(w: &Writer) -> Vec<memory::review::Run> {
    runs(&journal::directory(&w.workspace, &w.space).unwrap()).unwrap()
}
fn with_notes(lines: &[&str]) -> (tempfile::TempDir, Context, Writer, Arc<Fake>) {
    let (d, c, mut w, h) = setup(false);
    write(&mut w, &c, &lines.join("\n"));
    (d, c, w, h)
}
fn write(w: &mut Writer, c: &Context, text: &str) {
    let dir = journal::directory(&w.workspace, &w.space).unwrap();
    let save = ChatAction::MemorySave {
        generation: w.change.generation,
        document: "index".into(),
        revision: memory::Document::load(&dir, "index").unwrap().revision,
        text: text.into(),
    };
    w.document(c, save).unwrap();
}
fn updates(w: &Writer) -> Vec<(MemoryChange, String, String)> {
    let page = w.journal.page(None).unwrap();
    let rows = page.records.into_iter().filter_map(|r| match r.item {
        ChatItem::MemoryUpdated {
            change: Some(change),
            fact,
            undo,
            ..
        } => Some((change, fact, undo)),
        _ => None,
    });
    rows.collect()
}
fn undo(w: &mut Writer, c: &Context, token: &str) -> Result<ChatReply, String> {
    let undo = ChatAction::MemoryUndo {
        generation: w.change.generation,
        undo: token.into(),
    };
    w.document(c, undo)
}

#[test]
fn a_replaced_note_goes_quietly_and_can_come_back_after_a_restart() {
    let (_d, c, mut w, h) = with_notes(&[NEW, OLD, RULE]);
    let floor = w.memory.floor();
    let t = w.tidy_due(&*h, now()).unwrap().unwrap();
    // The turn sees the pair and nothing else, and no rule.
    let seen: Value = serde_json::from_str(&t.data).unwrap();
    assert_eq!(seen.as_array().unwrap().len(), 1);
    assert!(!t.data.contains("Never") && t.rules != RULES);
    assert_eq!(w.wake.spent.len(), 1);
    let w = finish(w, &h, &t, r#"[{"pair":1,"why":"replaced"}]"#);
    assert_eq!(notes(&w), format!("{NEW}\n{RULE}\n"));
    let (change, fact, token) = updates(&w).pop().unwrap();
    assert_eq!(change, MemoryChange::Tidied);
    assert!(fact.contains("exported as CSV files” (replaced later)"));
    let run = records(&w).pop().unwrap();
    assert_eq!((run.id == token, &run.result[..]), (true, "1 of 3 notes"));
    assert_eq!(w.memory.floor(), floor, "the chat keeps its past");
    drop(w);
    let mut w = open(&c);
    // Later edits stay when the note comes back.
    let more = format!("{}\n- 2026-02-01 Ship on Friday", notes(&w));
    write(&mut w, &c, &more);
    undo(&mut w, &c, &token).unwrap();
    let text = notes(&w);
    assert!([NEW, OLD, RULE, "- 2026-02-01 Ship on Friday"]
        .iter()
        .all(|line| text.contains(line)));
    assert_eq!(undo(&mut w, &c, &token).err().unwrap(), "memory_conflict");
    assert!(records(&w).pop().unwrap().undone);
}

#[test]
fn it_runs_once_a_day_and_only_for_new_look_alikes() {
    let (_d, c, mut w, h) = with_notes(&[NEW, RULE, "- 2026-01-03 The warehouse opens at seven"]);
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    assert!(w.wake.spent.is_empty() && records(&w).is_empty());
    write(&mut w, &c, &[NEW, OLD].join("\n"));
    let t = w.tidy_due(&*h, now()).unwrap().unwrap();
    assert!(w.tidy_due(&*h, now() + 90000).unwrap().is_none(), "running");
    let mut w = finish(w, &h, &t, "[]");
    assert_eq!(records(&w).pop().unwrap().result, "Nothing to tidy");
    assert_eq!(updates(&w).len(), 2, "no line in the chat");
    // The same notes are not asked about again, changed ones only the next day.
    assert!(w.tidy_due(&*h, now() + 90000).unwrap().is_none());
    write(&mut w, &c, &[NEW, OLD, RULE].join("\n"));
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    drop(w);
    let mut w = open(&c);
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    assert!(w.tidy_due(&*h, now() + 90000).unwrap().is_some());
}

#[test]
fn nothing_runs_without_rights_room_or_a_quiet_chat() {
    let (_d, _c, mut w, h) = with_notes(&[NEW, OLD]);
    h.manage_revoked.store(true, SeqCst);
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    h.manage_revoked.store(false, SeqCst);
    w.scheduled = true;
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    w.scheduled = false;
    w.wake.daily = 0;
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    w.wake.daily = 48;
    // An agent that cannot promise to use no tools never tidies.
    w.selection.engine = ChatEngine::OpenCode;
    assert!(w.tidy_due(&*h, now()).unwrap().is_none());
    w.selection.engine = ChatEngine::Codex;
    assert!(w.tidy_due(&*h, now()).unwrap().is_some());
}

#[test]
fn a_changed_note_or_a_bad_answer_changes_nothing() {
    let (_d, c, mut w, h) = with_notes(&[NEW, OLD]);
    let t = w.tidy_due(&*h, now()).unwrap().unwrap();
    let later = [NEW, OLD, "- 2026-02-01 Ship on Friday"].join("\n");
    write(&mut w, &c, &later);
    let w = finish(w, &h, &t, r#"[{"pair":1,"why":"same"}]"#);
    assert!(notes(&w).contains(OLD));
    assert!(records(&w)[0].result.contains("notes changed"));
    for reply in [
        "Sure, both look alike.",
        r#"[{"pair":1,"why":"boring"}]"#,
        r#"[{"pair":7,"why":"same"},{"pair":0,"why":"same"}]"#,
        r#"[{"pair":1,"text":"Export everything as DOC"}]"#,
    ] {
        let (_d, _c, mut w, h) = with_notes(&[NEW, OLD]);
        let t = w.tidy_due(&*h, now()).unwrap().unwrap();
        let w = finish(w, &h, &t, reply);
        assert_eq!(notes(&w), format!("{NEW}\n{OLD}\n"), "{reply}");
        assert_eq!(records(&w).len(), 1);
    }
}

#[test]
fn a_message_of_the_owner_ends_a_run_and_keeps_the_notes() {
    let (_d, _c, mut w, h) = with_notes(&[NEW, OLD]);
    let t = w.tidy_due(&*h, now()).unwrap().unwrap();
    w.active = Some(Active {
        key: t.key.clone(),
        stopped: false,
    });
    let w = finish(w, &h, &t, r#"[{"pair":1,"why":"same"}]"#);
    assert!(notes(&w).contains(OLD));
    assert_eq!(records(&w)[0].result, "Nothing changed. Stopped");
}

#[test]
fn turned_off_it_reserves_nothing_and_stops_a_run_under_way() {
    let (_d, c, mut w, h) = with_notes(&[NEW, OLD]);
    let enabled = |w: &Writer| w.wake.status(&*h, &c, ChatEngine::Codex).tidy;
    assert_eq!(enabled(&w), Some(true), "on until the owner says no");
    let t = w.tidy_due(&*h, now()).unwrap().unwrap();
    w.configure_tidy(false).unwrap();
    let mut w = finish(w, &h, &t, r#"[{"pair":1,"why":"replaced"}]"#);
    assert!(notes(&w).contains(OLD) && records(&w).is_empty());
    let spent = w.wake.spent.len();
    write(&mut w, &c, &[NEW, OLD, RULE].join("\n"));
    for at in [now(), now() + 90_000, now() + 900_000] {
        assert!(w.tidy_due(&*h, at).unwrap().is_none());
    }
    assert_eq!(w.wake.spent.len(), spent);
    drop(w);
    // Also after a restart and when the Space was closed in between.
    let mut c = c;
    c.activation = 2;
    let mut w = open(&c);
    assert_eq!(w.wake.status(&*h, &c, ChatEngine::Codex).tidy, Some(false));
    assert!(w.tidy_due(&*h, now() + 90_000).unwrap().is_none());
    w.configure_tidy(true).unwrap();
    assert!(w.tidy_due(&*h, now() + 90_000).unwrap().is_some());
}

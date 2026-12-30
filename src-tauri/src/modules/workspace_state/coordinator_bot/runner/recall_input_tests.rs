use super::*;

#[test]
fn recall_bound_comments_decisions_quotes_and_automatic_input_keep_the_owner_archive() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    let note = "violet272 map";
    save(&mut w, &h, p, note);
    save(&mut w, &h, p, "");
    let quote =
        format!("> Replying to the earlier message from Coordinator:\n> {note}\n\nKeep this");
    let mut j = start(&mut w, &h, p, "a", &quote);
    assert!(j.input.contains("Keep this") && !j.input.contains(note));
    let page = w.journal.page(None).unwrap();
    assert!(page
        .records
        .iter()
        .any(|r| matches!(&r.item,ChatItem::User{text,..} if text==&quote)));
    for label in ["Comment", "My answer"] {
        j.input = format!("Task #5 ({note})\nQuestion: {note}\n{label}: {note} keep independent");
        w.memory.begin(&mut j, &h, String::new(), true);
        assert!(!j.input.contains(note));
        assert!(j.input.contains("keep independent"));
    }
    j.automatic = true;
    j.input = format!("Review {note}");
    w.memory.begin(&mut j, &h, String::new(), false);
    assert!(!j.input.contains(note));
    j.automatic = false;
    j.input = format!("Remember {note}");
    w.memory.begin(&mut j, &h, String::new(), false);
    assert!(j.input.contains(note));
}

#[test]
fn recall_a_tidy_record_cannot_restore_a_longer_line_containing_the_note() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let h = Fake::default();
    let mut w = reopen(p);
    save(&mut w, &h, p, &format!("{NOTE}\n{OTHER}"));
    let pair = tidied(&format!("Example {NOTE} every month"), OTHER, Why::Same);
    record(&dir(p), run("tidy-8", vec![pair])).unwrap();
    save(&mut w, &h, p, OTHER);
    drop(w);
    let mut w = reopen(p);
    assert!(undo(&mut w, &h, p, "tidy-8").is_err());
    assert!(!memory_bytes(p).contains("monthly totals"));
    assert!(memory_bytes(p).contains("warehouse"));
}

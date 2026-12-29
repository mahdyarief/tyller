use super::super::tests::{idle, setup_with, wait_for};
use super::*;
use engine::{EngineEvent as Event, Outcome};

#[test]
fn work_is_told_from_questions() {
    for (request, reply, edited, expected) in [
        ("Fix the login bug", "Done.", false, true),
        ("Tolong perbaiki login", "Selesai.", false, true),
        ("Can you fix the parser?", "Sure.", false, true),
        ("the header looks odd", "I'll look into it.", false, true),
        ("ログインを直して", "はい", true, true),
        ("How do I fix the parser?", "I'll explain.", false, false),
        ("Apa yang berubah?", "Tidak ada.", false, false),
        ("Is the build green?", "Yes.", false, false),
        ("thanks", "You're welcome.", false, false),
        (
            "the header looks odd",
            "It uses the old font.",
            false,
            false,
        ),
    ] {
        assert_eq!(accepted(request, reply, edited), expected, "{request}");
    }
    assert!(edits("Edit") && edits("file_write") && !edits("Shell") && !edits("Read"));
}

fn end(slot: &Slot, turn: &str) -> (TurnState, Option<String>) {
    let guard = slot.lock().unwrap();
    let page = guard.as_ref().unwrap().journal.page(None).unwrap();
    page.records
        .into_iter()
        .rev()
        .filter(|r| r.turn.as_deref() == Some(turn))
        .find_map(|r| match r.item {
            ChatItem::Turn { state, reason, .. } => Some((state, reason)),
            _ => None,
        })
        .unwrap()
}

fn text(text: &str) -> Event {
    Event::FinalText {
        item: "a".into(),
        text: text.into(),
    }
}

#[test]
fn a_finished_reply_without_a_task_is_marked_and_a_question_is_not() {
    for (request, events, reason) in [
        ("fix the bug", vec![text("Done.")], Some("untracked")),
        (
            "make it blue",
            vec![Event::Tool("Edit"), text("Done.")],
            Some("untracked"),
        ),
        ("what is this?", vec![text("A parser.")], None),
    ] {
        let (slot, send) = setup_with(events, Outcome::Completed);
        let turn = send(request);
        idle(&slot);
        let expected = (TurnState::Completed, reason.map(str::to_owned));
        assert_eq!(end(&slot, &turn), expected, "{request}");
        // The same message again is the same turn, so there is one mark.
        assert_eq!(send(request), turn);
        idle(&slot);
        assert_eq!(end(&slot, &turn), expected);
    }
}

#[test]
fn a_receipt_binds_the_turn_to_its_task_across_pages() {
    let (slot, send) = setup_with(vec![], Outcome::Interrupted);
    let turn = send("fix the bug");
    wait_for("turn to end", || {
        !slot.lock().unwrap().as_ref().unwrap().scheduled
    });
    let mut guard = slot.lock().unwrap();
    let w = guard.as_mut().unwrap();
    let receipt = |success, receipt: &str| ChatItem::EffectEnded {
        receipt: Some(receipt.into()),
        operation: "agent_spawn".into(),
        success,
    };
    for item in [receipt(false, r#"{"task":7}"#), receipt(true, "{}")] {
        w.append(Some(&turn), item, Durability::Sync).unwrap();
        assert_eq!(w.task_of(&turn, 1).unwrap(), None);
    }
    w.append(
        Some("other"),
        receipt(true, r#"{"task":7}"#),
        Durability::Sync,
    )
    .unwrap();
    assert_eq!(w.task_of(&turn, 1).unwrap(), None);
    w.append(
        Some(&turn),
        receipt(true, r#"{"task":7}"#),
        Durability::Sync,
    )
    .unwrap();
    assert_eq!(w.task_of(&turn, 1).unwrap(), Some(7));
}

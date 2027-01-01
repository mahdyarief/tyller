use super::super::tests::{idle, setup_with};
use super::output::settle;
use super::*;

fn say(item: &str, text: &str) -> Event {
    Event::FinalText {
        item: item.into(),
        text: text.into(),
    }
}
fn part(item: &str, text: &str) -> Event {
    Event::Delta {
        item: item.into(),
        text: text.into(),
    }
}
fn tool(id: &str) -> Event {
    Event::Step {
        id: Some(id.into()),
        label: "Read",
    }
}
fn phase(item: &str, answer: bool) -> Event {
    Event::Phase {
        item: item.into(),
        answer,
    }
}
fn cut(text: &str, range: ReplyRange) -> String {
    let units: Vec<_> = text.encode_utf16().collect();
    String::from_utf16(&units[range.start as usize..range.end as usize]).unwrap()
}
/// The final answer, or None when it is marked as missing.
fn answer(events: Vec<Event>) -> Option<String> {
    let (text, shape) = settle(events);
    shape
        .expect("a shape")
        .answer
        .map(|range| cut(&text, range))
}

#[test]
fn the_answer_is_all_prose_after_the_last_tool() {
    let events = vec![
        say("a", "Cek dulu 🌴"),
        tool("1"),
        say("b", "Lanjut"),
        tool("2"),
        say("c", "Hasil é"),
        say("d", "- rinci"),
    ];
    let (text, shape) = settle(events);
    let shape = shape.unwrap();
    assert_eq!(cut(&text, shape.answer.unwrap()), "Hasil é\n\n- rinci");
    assert_eq!((shape.version, shape.total), (1, 2));
    let before = |i: usize| {
        let at = shape.steps[i].at;
        cut(&text, ReplyRange { start: 0, end: at })
    };
    assert_eq!(before(0), "Cek dulu 🌴\n\n");
    assert_eq!(before(1), "Cek dulu 🌴\n\nLanjut\n\n");
}

#[test]
fn an_explicit_final_phase_wins_over_the_order() {
    let trace = |last: Vec<Event>| {
        let mut events = vec![say("a", "Looking"), phase("a", false), tool("1")];
        events.extend(last);
        answer(events)
    };
    let both = || {
        vec![
            say("b", "Almost"),
            phase("b", false),
            say("c", "Done"),
            phase("c", true),
        ]
    };
    assert_eq!(trace(both()).unwrap(), "Done");
    let mut late = both();
    late.push(tool("2"));
    assert_eq!(trace(late).unwrap(), "Done");
    // Commentary alone after a tool is not an answer.
    assert_eq!(trace(vec![say("b", "Almost"), phase("b", false)]), None);
    // Without a tool the two phases still separate.
    let mut only = both();
    only.retain(|e| !matches!(e, Event::Step { .. }));
    assert_eq!(answer(only).unwrap(), "Done");
}

#[test]
fn a_reply_of_text_alone_stays_whole() {
    assert!(settle([say("a", "One"), say("b", "Two")]).1.is_none());
    assert!(settle([say("a", "One"), phase("a", false)]).1.is_none());
    assert!(settle([say("a", "One"), phase("a", true)]).1.is_none());
    assert!(settle([]).1.is_none());
}

#[test]
fn a_turn_that_ends_on_a_tool_has_no_answer() {
    assert_eq!(answer(vec![say("a", "Checking"), tool("1")]), None);
    assert_eq!(answer(vec![tool("1"), say("a", " \n")]), None);
    assert_eq!(answer(vec![tool("1")]), None);
}

#[test]
fn a_call_counts_once_however_often_it_is_reported() {
    let (_, shape) = settle([
        Event::Step {
            id: Some("1".into()),
            label: "tool",
        },
        tool("2"),
        tool("1"),
        say("a", "Done"),
        tool("2"),
        tool("1"),
    ]);
    let shape = shape.unwrap();
    assert_eq!(shape.total, 2);
    assert!(shape.steps.iter().all(|step| step.label == "Read"));
    assert!(shape.answer.is_some());
}

#[test]
fn an_unclear_order_leaves_the_text_alone() {
    let grown = [part("a", "Hel"), tool("1"), part("a", "lo")];
    let (text, shape) = settle(grown);
    assert_eq!((text.as_str(), shape), ("Hello", None));
    assert!(settle([part("a", "Hel"), tool("1"), say("a", "Hello")])
        .1
        .is_none());
    assert!(settle([part("a", "Hi"), tool("1"), say("a", "Hi")])
        .1
        .is_some());
    let unnamed = Event::Step {
        id: None,
        label: "Read",
    };
    assert!(settle([unnamed, say("a", "Done")]).1.is_none());
}

#[test]
fn redaction_and_long_text_drop_the_shape() {
    // The secret is whole only once its parts are joined.
    let events = [
        tool("1"),
        part("a", "key sk-abcd"),
        part("a", "efghijkl end"),
    ];
    let (text, shape) = settle(events);
    assert!(text.contains("withheld") && !text.contains("efghij"));
    assert!(shape.is_none());
    let long = "x".repeat(RECORD_BYTES + 1);
    assert!(settle([tool("1"), say("a", &long)]).1.is_none());
}

#[test]
fn many_steps_are_counted_but_not_all_listed() {
    let mut events: Vec<_> = (0..100).map(|n| tool(&n.to_string())).collect();
    events.push(say("a", "Done"));
    let shape = settle(events).1.unwrap();
    assert_eq!((shape.total, shape.steps.len()), (100, ReplyShape::STEPS));
    let events = (0..2000).map(|n| tool(&n.to_string()));
    assert!(settle(events).1.is_none());
}

#[test]
fn a_next_step_line_is_never_part_of_the_answer() {
    let offer = "[[next-step]] {\"task\":1,\"request\":\"Go\"}";
    let last = format!("Done\n{offer}");
    let events = vec![say("a", "Checking"), tool("1"), say("b", &last)];
    assert_eq!(answer(events).unwrap(), "Done");
    let events = vec![say("a", "Checking"), tool("1"), say("b", offer)];
    assert_eq!(answer(events), None);
}

fn saved(slot: &Slot) -> Vec<(String, bool, Option<ReplyShape>)> {
    let guard = slot.lock().unwrap();
    let page = guard.as_ref().unwrap().journal.page(None).unwrap();
    let rows = page.records.into_iter();
    rows.filter_map(|r| match r.item {
        ChatItem::Assistant {
            text,
            partial,
            shape,
            ..
        } => Some((text, partial, shape)),
        _ => None,
    })
    .collect()
}

#[test]
fn only_a_completed_reply_is_saved_with_its_shape() {
    for (outcome, complete) in [
        (Outcome::Completed, true),
        (Outcome::Failed("incomplete_reply".into()), false),
    ] {
        let (slot, send) = setup_with(vec![tool("1"), say("a", "Done")], outcome);
        send("what is this?");
        idle(&slot);
        let rows = saved(&slot);
        assert!(!rows.is_empty());
        for (_, partial, shape) in &rows {
            assert_eq!(shape.is_some(), !partial);
        }
        assert_eq!(rows.iter().any(|row| row.2.is_some()), complete);
    }
}

#[test]
fn tools_without_a_word_save_an_empty_reply_without_an_answer() {
    let (slot, send) = setup_with(vec![tool("1")], Outcome::Completed);
    send("what is this?");
    idle(&slot);
    let (text, partial, shape) = saved(&slot).pop().unwrap();
    assert_eq!((text.as_str(), partial), ("", false));
    let shape = shape.unwrap();
    assert_eq!((shape.total, shape.answer), (1, None));
}

#[test]
fn a_note_saved_after_the_answer_does_not_fold_it_away() {
    let note = || Event::Step {
        id: Some("n".into()),
        label: "memory_remember",
    };
    let events = |last: Vec<Event>| {
        let mut events = vec![say("a", "Checking"), tool("1"), say("b", "Fixed"), note()];
        events.extend(last);
        events
    };
    assert_eq!(answer(events(vec![])).unwrap(), "Fixed");
    let both = answer(events(vec![say("c", "Noted")])).unwrap();
    assert_eq!(both, "Fixed\n\nNoted");
    // Any other step after the words means they can still be progress.
    assert_eq!(answer(events(vec![tool("2")])), None);
}

#[test]
fn a_silence_marker_never_reaches_the_chat() {
    let events = vec![say("a", "Checking"), tool("1"), say("b", "NO_REPLY")];
    let (text, shape) = settle(events);
    assert_eq!(text.trim(), "Checking");
    assert_eq!(shape.unwrap().answer, None);
    let events = vec![say("a", "NO_REPLY"), tool("1"), say("b", "Done")];
    assert_eq!(answer(events).unwrap(), "Done");
    let mut output = Output::default();
    for (chunk, seen) in [
        ("Closed.\n", "Closed.\n"),
        ("NO_R", "Closed."),
        ("EPLY", "Closed."),
    ] {
        output.update("a".into(), chunk.into(), false).unwrap();
        assert_eq!(output.visible_text(true), seen);
    }
}

#[test]
fn a_message_of_the_owner_without_an_answer_still_fails() {
    let end = Outcome::Failed(delivery_policy::NO_ANSWER.into());
    let (slot, send) = setup_with(vec![say("a", "Looking"), phase("a", false)], end);
    send("what is this?");
    idle(&slot);
    let guard = slot.lock().unwrap();
    let page = guard.as_ref().unwrap().journal.page(None).unwrap();
    assert!(page.records.iter().any(|r| matches!(&r.item,
        ChatItem::Turn { state: TurnState::Failed, reason: Some(reason), .. } if reason == "incomplete_reply")));
}

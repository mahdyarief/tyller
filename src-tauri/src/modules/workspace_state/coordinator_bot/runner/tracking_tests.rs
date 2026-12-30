use super::super::tests::{idle, setup_tracking, setup_with, wait_for};
use super::*;
use engine::{EngineEvent as Event, Outcome};

fn did(tools: &[&str]) -> Work {
    let mut work = Work::default();
    tools.iter().for_each(|tool| work.tool(tool));
    work
}

#[test]
fn work_is_told_from_questions() {
    for (request, reply, tools, expected) in [
        ("Fix the login bug", "Done.", &["Shell"][..], true),
        ("Tolong perbaiki login", "Selesai.", &["tool"], true),
        ("Can you fix the parser?", "Sure.", &["Read"], true),
        (
            "the header looks odd",
            "I'll look into it.",
            &["Read"],
            true,
        ),
        ("ログインを直して", "はい", &["Edit"], true),
        ("How do I fix it?", "Fixed.", &["Edit"], true),
        // Nothing ran, or only the Coordinator's own books were read.
        ("Fix the login bug", "Which one?", &[], false),
        ("Update your memory", "Saved.", &["memory_update"], false),
        ("Check the request", "Read.", &["request_status"], false),
        ("Create a mind map", "Done.", &["mindmap_create"], false),
        (
            "How do I fix the parser?",
            "I'll explain.",
            &["Read"],
            false,
        ),
        ("Show me the test results", "Green.", &["Shell"], false),
        ("Apa yang berubah?", "Tidak ada.", &["Shell"], false),
        ("Is the build green?", "Yes.", &["Shell"], false),
        ("thanks", "You're welcome.", &[], false),
        ("the header looks odd", "It is old.", &["Read"], false),
    ] {
        let work = did(tools);
        assert_eq!(
            accepted(request, reply, &work, false, false),
            expected,
            "{request}"
        );
    }
    assert!(accepted("Fix the login bug", "", &did(&[]), true, false));
    // Nothing ran, but the request names its task.
    let said = |text| accepted(text, "Tyller refused access.", &did(&[]), false, true);
    assert!(said("verify #14 and close it") && !said("what is #14 about?"));
    assert!(!accepted("Is it green?", "", &did(&[]), true, false));
}

/// The answer of the fake host. The words of the request choose it.
pub(in super::super) fn track(request: &str, named: &[u64]) -> Result<u32, String> {
    if let [task] = named {
        return Ok(*task as u32);
    }
    match request {
        "fix when full" => Err("queue_full".into()),
        "fix without rights" => Err("not granted".into()),
        "fix on a bad disk" => Err("/private/path".into()),
        _ => Ok(12),
    }
}

fn text(text: &str) -> Event {
    Event::FinalText {
        item: "a".into(),
        text: text.into(),
    }
}

#[test]
fn the_host_tracks_finished_work_once_and_says_why_it_could_not() {
    let shell = || vec![Event::Tool("Shell"), text("Done.")];
    for (request, tools, events, expected) in [
        (
            "fix the bug",
            true,
            shell(),
            Some(r#"{"auto":true,"task":12}"#),
        ),
        (
            "make it blue",
            true,
            vec![Event::Tool("Edit"), text("Done.")],
            Some(r#"{"auto":true,"task":12}"#),
        ),
        (
            "fix when full",
            true,
            shell(),
            Some(r#"{"untracked":"queue_full"}"#),
        ),
        (
            "fix without rights",
            true,
            shell(),
            Some(r#"{"untracked":"not_granted"}"#),
        ),
        (
            "fix on a bad disk",
            true,
            shell(),
            Some(r#"{"untracked":"unavailable"}"#),
        ),
        ("what is this?", true, shell(), None),
        // A request about a task stays on that task.
        (
            "Verify #14 and close it, review it first",
            true,
            shell(),
            Some(r#"{"auto":true,"task":14}"#),
        ),
        // The person turned tasks off for this Space.
        ("fix the bug", false, shell(), None),
    ] {
        let (slot, send) = setup_tracking(tools, events, Outcome::Completed);
        send(request);
        idle(&slot);
        // The same message again is the same turn.
        send(request);
        idle(&slot);
        let guard = slot.lock().unwrap();
        let page = guard.as_ref().unwrap().journal.page(None).unwrap();
        let found: Vec<_> = page
            .records
            .iter()
            .filter_map(|r| match &r.item {
                ChatItem::EffectEnded {
                    operation, receipt, ..
                } if operation == OPERATION => receipt.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(found, Vec::from_iter(expected), "{request}");
        let last = page.records.iter().rev().find_map(|r| match &r.item {
            ChatItem::Turn { state, reason, .. } => Some((*state, reason.clone())),
            _ => None,
        });
        assert_eq!(last, Some((TurnState::Completed, None)));
    }
}

#[test]
fn a_receipt_binds_the_turn_to_its_task_across_pages() {
    let (slot, send) = setup_with(vec![], Outcome::Interrupted);
    let turn = send("fix the bug");
    wait_for("turn to end", || {
        slot.lock().unwrap().as_ref().unwrap().scheduled == 0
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

#[test]
fn a_refused_call_still_names_the_task_the_turn_was_about() {
    let (slot, send) = setup_with(vec![], Outcome::Interrupted);
    let turn = send("lanjut P2");
    wait_for("turn to end", || {
        slot.lock().unwrap().as_ref().unwrap().scheduled == 0
    });
    let mut guard = slot.lock().unwrap();
    let w = guard.as_mut().unwrap();
    for (operation, expected) in [
        ("agent_spawn worker p2", None),
        ("task_create child of task #3", None),
        ("agent_assign task #8", Some(8)),
    ] {
        let item = ChatItem::EffectEnded {
            operation: operation.into(),
            success: false,
            receipt: None,
        };
        w.append(Some(&turn), item, Durability::Sync).unwrap();
        assert_eq!(w.find_task(&turn, 1, named_task).unwrap(), expected);
        assert_eq!(w.task_of(&turn, 1).unwrap(), None);
    }
}

#[test]
fn the_words_of_a_request_name_its_task() {
    for (request, expected) in [
        ("verify #14 and close it", &[14][..]),
        ("Tolong cek tugas 14.", &[14][..]),
        ("Is task #14 done? Close #14.", &[14][..]),
        ("merge #14 into #15", &[14, 15]),
        ("fix PR #14", &[]),
        ("review pull request #14", &[]),
        ("add 14 rows", &[]),
        ("fix the login", &[]),
    ] {
        assert_eq!(mentioned(request), expected, "{request}");
    }
}

/// The chat page tests write and read the same message.
#[test]
fn a_reply_carries_a_short_quote_that_is_not_the_persons_request() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../../web/src/features/orchestration/coordinator-chat/replyQuote.fixture.json"
    ))
    .unwrap();
    let (sent, typed) = (
        fixture["sent"].as_str().unwrap(),
        fixture["typed"].as_str().unwrap(),
    );
    assert_eq!(own_words(sent), typed);
    // The quote names a task and asks for work. The person did not.
    assert_eq!(mentioned(sent), [14]);
    assert_eq!(about("reply/t/9/id", sent), None);
    assert_eq!(about("reply/t/9/id", &format!("{sent} on #7")), Some(7));

    let (slot, send) = setup_with(vec![], Outcome::Completed);
    let turn = send(sent);
    idle(&slot);
    let guard = slot.lock().unwrap();
    let w = guard.as_ref().unwrap();
    let page = w.journal.page(None).unwrap();
    let record = page
        .records
        .iter()
        .find(|r| matches!(r.item, ChatItem::User { .. }))
        .unwrap();
    assert_eq!(
        w.request_text(record, &turn).unwrap().as_deref(),
        Some(typed)
    );
}

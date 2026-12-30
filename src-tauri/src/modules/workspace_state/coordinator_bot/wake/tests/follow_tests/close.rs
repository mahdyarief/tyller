//! Closing waits for what is still promised, and leaves one entry.
use super::*;
use crate::modules::github::GithubState;
use closing::HoldKind;

fn holds(w: &Writer) -> Vec<HoldKind> {
    w.wake.holds().into_iter().map(|hold| hold.kind).collect()
}
fn closed(task: u32) -> ChatItem {
    ChatItem::Closed(Closure {
        task,
        revision: 4,
        title: "Export".into(),
        result: "4 files, checksums match. Not checked: Windows".into(),
        links: vec!["https://github.com/o/r/pull/12".into()],
        verdict: None,
        report: None,
        decision: None,
        follow_up: None,
    })
}
fn write(w: &mut Writer, item: ChatItem) -> Result<(), String> {
    let record = ChatRecord {
        version: 1,
        seq: 0,
        timestamp_ms: 0,
        revision: 0,
        turn: None,
        request: None,
        source: "worker".into(),
        engine: ChatEngine::Codex,
        model: None,
        item,
    };
    w.journal
        .append(record, journal::Durability::Sync)
        .map(|_| ())
}

#[test]
fn a_reminder_and_an_open_pull_request_hold_until_they_end() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    assert!(holds(&w).is_empty());
    let at = now();
    let mut remind = Reminding {
        task: 5,
        revision: 1,
        due: at + 60,
        reason: "Check CI".into(),
    };
    w.set_reminder(&*h, &c, remind.clone(), at).unwrap();
    let read = |w: &mut Writer, state| {
        let ask = PullAsk {
            task: 5,
            link: "https://github.com/o/r/pull/12".into(),
        };
        let seen = pr::Seen {
            number: 12,
            state,
            head: "a".into(),
            checks: None,
        };
        w.note_pull(&*h, &c, ask, seen, at).unwrap();
    };
    read(&mut w, GithubState::Open);
    assert_eq!(holds(&w), [HoldKind::Reminder, HoldKind::Pull(12)]);
    assert!(HoldKind::Pull(12)
        .reason()
        .starts_with("task_held: pull request #12"));
    let told = serde_json::json!(w.wake.open_ends()).to_string();
    for part in [
        "Check CI",
        "\"dueInMinutes\":1",
        "\"pullRequest\":12",
        "\"state\":\"open\"",
    ] {
        assert!(told.contains(part), "{part} in {told}");
    }
    // The task list asks through a copy that the turn cannot hold back.
    let slot = Arc::new(Mutex::new(Some(w)));
    chat_state::note(&slot, 1);
    let held =
        |task, dropped| chat_state::held(&c.space.id, 1, task, dropped, true).unwrap_or_default();
    assert!(held(5, false).contains("a reminder is still set"));
    assert!(held(5, true).contains("#12") && held(6, false).is_empty());
    assert!(chat_state::pull_open(&c.space.id, 5) && !chat_state::pull_open(&c.space.id, 6));
    let mut w = slot.lock().unwrap().take().unwrap();
    // A canceled wait and a merge leave nothing to wait for.
    remind.due = 0;
    w.set_reminder(&*h, &c, remind, at).unwrap();
    read(&mut w, GithubState::Merged);
    assert!(holds(&w).is_empty());
}

#[test]
fn closing_ends_the_reminder_and_stays_searchable_after_a_restart() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let at = now();
    let remind = Reminding {
        task: 5,
        revision: 1,
        due: at + 60,
        reason: "Check CI".into(),
    };
    w.set_reminder(&*h, &c, remind, at).unwrap();
    write(&mut w, closed(5)).unwrap();
    assert!(write(&mut w, closed(0)).is_err(), "an entry names its task");
    assert!(w.hear_promises().unwrap());
    assert!(holds(&w).is_empty() && !w.remind(&*h, at + 60).unwrap());
    drop(w);
    let w = open(&c);
    for words in ["checksums", "pull/12", "export"] {
        let ChatReply::Search { hits, .. } = w.journal.search(words, None).unwrap() else {
            panic!()
        };
        assert_eq!(hits.len(), 1, "{words}");
        assert_eq!(hits[0].who, "Closed task");
    }
    let records = w.since(0).unwrap();
    let memory = |r: &ChatRecord| matches!(r.item, ChatItem::MemoryUpdated { .. });
    assert!(!records.iter().any(memory), "a result is no memory");
}

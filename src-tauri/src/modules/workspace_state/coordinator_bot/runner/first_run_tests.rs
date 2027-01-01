use super::*;

const FIRST: &str = "This is the first turn in this Space.";

fn space() -> (tempfile::TempDir, Fake) {
    let h = Fake::default();
    h.no_work.store(true, SeqCst);
    (tempfile::tempdir().unwrap(), h)
}

#[test]
fn only_the_first_answered_turn_is_first_also_after_a_restart() {
    let (d, h) = space();
    let mut w = reopen(d.path());
    let j = start(&mut w, &h, d.path(), "a", "hello");
    assert_eq!(j.extra.matches(FIRST).count(), 1);
    // The provider was not connected, so nobody was greeted yet.
    w.state(
        &j.key.turn,
        TurnState::Failed,
        Some("login_required".into()),
    )
    .unwrap();
    w.active = None;
    drop(w);
    let mut w = reopen(d.path());
    let j = start(&mut w, &h, d.path(), "b", "hello again");
    assert!(j.extra.contains(FIRST));
    finish(&mut w, j);
    let j = start(&mut w, &h, d.path(), "c", "hello");
    assert!(!j.extra.contains(FIRST));
    finish(&mut w, j);
    w.new_conversation(&fresh(d.path())).unwrap();
    drop(w);
    let mut w = reopen(d.path());
    let j = start(&mut w, &h, d.path(), "d", "hello");
    assert!(
        !j.extra.contains(FIRST),
        "a new conversation is no new Space"
    );
}

#[test]
fn work_or_notes_from_elsewhere_take_the_place_of_a_greeting() {
    let (d, h) = space();
    h.no_work.store(false, SeqCst);
    let mut w = reopen(d.path());
    let j = start(&mut w, &h, d.path(), "a", "hello");
    assert!(!j.extra.contains(FIRST), "imported tasks");

    let (d, h) = space();
    let mut w = reopen(d.path());
    let save = ChatAction::MemorySave {
        generation: w.change.generation,
        document: "index".into(),
        revision: memory::Document::load(&memory::dir(&fresh(d.path())).unwrap(), "index")
            .unwrap()
            .revision,
        text: "Prefer short answers".into(),
    };
    w.document(&fresh(d.path()), save).unwrap();
    let j = start(&mut w, &h, d.path(), "a", "hello");
    assert!(!j.extra.contains(FIRST), "notes");
}

#[test]
fn a_choice_of_agent_before_the_first_message_keeps_it_first() {
    let (d, h) = space();
    let mut w = reopen(d.path());
    let c = fresh(d.path());
    let ChatReply::Preview { review, .. } = w.preview(&h, &c, ChatEngine::Claude, None).unwrap()
    else {
        panic!()
    };
    w.confirm(&h, &c, ChatEngine::Claude, &review, Sharing::Full)
        .unwrap();
    let j = start(&mut w, &h, d.path(), "a", "hello");
    assert!(j.engine == ChatEngine::Claude && j.extra.contains(FIRST));
}

#[test]
fn a_turn_nobody_typed_never_greets() {
    let (d, h) = space();
    let mut w = reopen(d.path());
    let mut j = start(&mut w, &h, d.path(), "a", "hello");
    for flag in [
        |j: &mut Job| j.automatic = true,
        |j: &mut Job| j.restored = true,
    ] {
        flag(&mut j);
        assert!(w.first_run(&j, &h, "").unwrap().is_none());
        (j.automatic, j.restored) = (false, false);
    }
    assert!(w.first_run(&j, &h, "").unwrap().is_some());
}

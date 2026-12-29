//! Work that nobody does is named on the next ordinary turn, once for each change.
use super::*;

/// What the next question of the owner carries about stalled work.
fn asked(w: &mut Writer, c: &Context, h: &Arc<Fake>, n: u32) -> bool {
    let action = ChatAction::SendMessage {
        images: vec![],
        choice_revision: None,
        generation: w.change.generation,
        request: format!("status-{n}"),
        text: "Where do things stand? Just status.".into(),
    };
    let person = Principal::from(c).context(w);
    w.apply(&**h, person, action).unwrap();
    let mut job = w.queue.pop_front().unwrap();
    w.prepare(&**h, &mut job).unwrap();
    job.extra.contains(r#"\"stalled\":true"#)
}
fn row(change: serde_json::Value) -> serde_json::Value {
    let mut row = json!({"id":5,"title":"Filter fix","status":"waiting","setBy":"tyller","revision":3,
        "next":"coordinator","missing":"result","attempt":{"state":"unknown"}});
    let fields = change.as_object().unwrap().clone();
    row.as_object_mut().unwrap().extend(fields);
    row
}

#[test]
fn a_closed_terminal_is_named_once_and_nothing_starts() {
    let (_dir, c, mut w, h) = setup(false);
    let set = |change| *h.tasks.lock().unwrap() = vec![row(change)];
    set(json!({}));
    assert!(asked(&mut w, &c, &h, 1));
    assert!(!asked(&mut w, &c, &h, 2), "the same facts again");
    let saved = open(&c).wake.stalled;
    assert_eq!(saved.get(&5), Some(&3), "also after a restart");
    set(json!({"revision":4}));
    assert!(asked(&mut w, &c, &h, 3), "it changed");
    assert_eq!(h.starts.load(SeqCst), 0);
    assert!(w.queue.is_empty() && w.wake.spent.is_empty());
}

#[test]
fn a_task_with_someone_or_something_to_wait_for_is_not_stalled() {
    let (_dir, c, mut w, h) = setup(false);
    for fine in [
        json!({"next":"worker"}),
        json!({"next":"owner"}),
        json!({"status":"planned"}),
        json!({"setBy":"agent"}),
        json!({"setBy":"person"}),
        json!({"status":"in_progress","snoozedHours":3}),
    ] {
        assert!(w.wake.stalled(&[row(fine.clone())]).is_empty(), "{fine}");
    }
    let work = [row(json!({"status":"in_progress","setBy":"agent"}))];
    let told = w.wake.stalled(&work);
    // What the host does not know stays unknown.
    assert_eq!(
        told,
        [json!({"task":5,"stalled":true,"lastWorker":"unknown"})]
    );
    w.wake.stalled.clear();
    task(&h, 1, 0);
    let at = now();
    let remind = Reminding {
        task: 5,
        revision: 1,
        due: at + 60,
        reason: "Check CI".into(),
    };
    w.set_reminder(&*h, &c, remind, at).unwrap();
    assert!(w.wake.stalled(&work).is_empty(), "a reminder comes");
}

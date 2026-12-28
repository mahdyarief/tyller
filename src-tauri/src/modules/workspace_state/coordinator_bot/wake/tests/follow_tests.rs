use super::*;
fn event(w: &mut Writer, c: &Context, kind: &str, permit: bool) {
    let mut events = events::Inbox::default();
    let owner = Owner::Bot(c.space.clone(), c.activation);
    if permit {
        delegation::approved(&c.workspace, Some(&owner), 5, "run", Some(&c.caller), false);
    }
    events.push(
        "run",
        Some(5),
        format!(
            "Oak · {kind} · example {}",
            w.journal.page(None).unwrap().records.len()
        ),
    );
    events
        .take(&c.workspace, &owner)
        .unwrap()
        .append(&mut *w.journal)
        .unwrap();
}
#[test]
fn delegated_events_scope_and_charge_once_even_on_replay() {
    for kind in ["done", "failed", "question", "exited"] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, kind, true);
        w.delegated(&*h).unwrap();
        assert_eq!(w.queue.len(), 1);
        assert_eq!(w.queue[0].review, Some((5, "run".into())));
        assert!(w.queue[0].input.contains("example"));
        w = run(w, &h);
        assert_eq!(w.wake.spent.len(), 1);
        drop(w);
        let mut recovered = open(&c);
        recovered.delegated(&*h).unwrap();
        assert!(recovered.queue.is_empty());
        if kind != "question" {
            event(&mut recovered, &c, kind, false);
            recovered.delegated(&*h).unwrap();
            assert!(recovered.queue.is_empty());
        }
    }
}
#[test]
fn no_spend_for_unattached_stopped_disabled_revoked_or_capped() {
    for reason in ["manual", "off", "stopped", "revoked", "budget"] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, "done", reason != "manual");
        match reason {
            "off" => {
                w.configure_follow(false).unwrap();
                drop(w);
                w = open(&c);
            }
            "stopped" => {
                delegation::stopped(&c.workspace, c.space.clone(), c.activation, "run").unwrap()
            }
            "revoked" => h.manage_revoked.store(true, SeqCst),
            "budget" => w.wake.spent = vec![now(); 12],
            _ => (),
        }
        w.delegated(&*h).unwrap();
        assert!(w.queue.is_empty(), "{reason}");
        assert_eq!(
            w.wake.follow.status().pending.is_empty(),
            matches!(reason, "manual" | "stopped")
        );
    }
}
#[test]
fn restart_after_mark_requires_explicit_continuation() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    w.delegated(&*h).unwrap();
    drop(w);
    let mut w = open(&c);
    w.delegated(&*h).unwrap();
    assert!(w.queue.is_empty());
    let review = &w.wake.follow.status().pending[0];
    assert!(!review.reviewing);
    w.continue_worker(&*h, c, 5, review.seq).unwrap();
    assert!(!w.queue[0].automatic);
}
#[test]
fn user_turn_first_then_three_questions_before_pause() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let manual = Principal::from(&c).context(&w);
    w.apply(
        &*h,
        manual,
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "manual".into(),
            text: "hello".into(),
            generation: w.change.generation,
        },
    )
    .unwrap();
    event(&mut w, &c, "question", true);
    w.delegated(&*h).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert!(!w.queue[0].automatic);
    w = run(w, &h);
    for n in 0..3 {
        if n > 0 {
            event(&mut w, &c, "question", false);
        }
        w.delegated(&*h).unwrap();
        assert_eq!(w.queue.len(), 1);
        w = run(w, &h);
    }
    event(&mut w, &c, "question", false);
    w.delegated(&*h).unwrap();
    assert!(w.queue.is_empty());
    assert!(w.wake.follow.status().pending[0].paused);
}

#[test]
fn prior_worker_with_reused_handle_cannot_trigger_another_task() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", false);
    let owner = Owner::Bot(c.space.clone(), c.activation);
    delegation::approved(&c.workspace, Some(&owner), 6, "run", Some(&c.caller), false);
    w.delegated(&*h).unwrap();
    assert!(w.queue.is_empty());
    assert!(w.wake.follow.status().pending.is_empty());
}

#[test]
fn always_allow_requires_a_recorded_manager_and_rechecks_rights() {
    for mode in ["missing", "manager", "revoked"] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        if mode != "missing" {
            delegation::setting(&c.workspace, c.space.clone(), c.activation, Some(&c.caller))
                .unwrap();
        }
        let owner = Owner::Bot(c.space.clone(), c.activation);
        delegation::approved(&c.workspace, Some(&owner), 5, "run", None, true);
        event(&mut w, &c, "done", false);
        h.manage_revoked.store(mode == "revoked", SeqCst);
        w.delegated(&*h).unwrap();
        assert_eq!(w.queue.len(), usize::from(mode == "manager"));
    }
}

#[test]
fn explicit_wake_and_delegated_review_do_not_double_charge() {
    let (_dir, c, mut w, h) = setup(true);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    w.delegated(&*h).unwrap();
    assert!(w.queue.is_empty());
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.queue.len(), 1);
    w = run(w, &h);
    w.configure(&*h, &c, manage(false)).unwrap();
    w.delegated(&*h).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(w.wake.spent.len(), 1);
}

#[test]
fn two_workers_report_during_owner_turn_and_each_get_one_review() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    h.tasks
        .lock()
        .unwrap()
        .push(json!({"id":6,"revision":1,"title":"Second","status":"planned"}));
    let owner = Owner::Bot(c.space.clone(), c.activation);
    for (id, name) in [(5, "oak"), (6, "elm")] {
        delegation::approved(&c.workspace, Some(&owner), id, name, Some(&c.caller), false);
    }
    w.apply(
        &*h,
        Principal::from(&c).context(&w),
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "manual".into(),
            text: "next task".into(),
            generation: w.change.generation,
        },
    )
    .unwrap();
    let mut inbox = events::Inbox::default();
    inbox.push("oak", Some(5), "Oak · done · first".into());
    inbox.push("elm", Some(6), "Elm · failed · second".into());
    inbox
        .take(&c.workspace, &owner)
        .unwrap()
        .append(&mut *w.journal)
        .unwrap();
    w.delegated(&*h).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert!(!w.queue[0].automatic);
    w = run(w, &h);
    let mut reviewed = vec![];
    for _ in 0..2 {
        w.delegated(&*h).unwrap();
        assert_eq!(w.queue.len(), 1);
        reviewed.push(w.queue[0].review.clone().unwrap().0);
        w = run(w, &h);
    }
    reviewed.sort();
    assert_eq!(reviewed, [5, 6]);
    w.delegated(&*h).unwrap();
    assert!(w.queue.is_empty());
    assert!(w.wake.follow.status().pending.is_empty());
    assert_eq!(h.starts.load(SeqCst), 3);
}

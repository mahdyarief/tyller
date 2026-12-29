use super::*;
mod check_back;
mod close;
mod outstanding;
mod owner;
mod pull;
mod quiet;
mod reminder;
mod scenario;
mod stalled;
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
/// The owner is asked only when no review will go on with lost work.
#[test]
fn work_lost_in_a_restart_is_reviewed_again_and_never_left_alone() {
    use crate::modules::workspace_state::task_list::{LOST_EVENT, LOST_NOTE};
    let lose = |w: &mut Writer, c: &Context, h: &Fake| {
        *h.tasks.lock().unwrap() = vec![json!({"id":5,"revision":2,"personRevision":0,
            "title":"Test","status":"waiting","note":LOST_NOTE,"next":"coordinator"})];
        let owner = Owner::Bot(c.space.clone(), c.activation);
        let mut events = events::Inbox::default();
        events.push("run", Some(5), format!("Oak · exited · {LOST_EVENT}"));
        let batch = events.take(&c.workspace, &owner).unwrap();
        batch.append(&mut *w.journal).unwrap();
    };
    for grouped in [false, true] {
        let (_dir, c, mut w, h) = setup(grouped);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        w.look_again(&*h, false).unwrap();
        w = run(w, &h);
        lose(&mut w, &c, &h);
        w.look_again(&*h, true).unwrap();
        assert_eq!(w.queue.len(), 1, "the same worker is reviewed again");
        assert!(w.unattended(&*h).is_empty());
        w = run(w, &h);
        // This engine decided nothing.
        w.look_again(&*h, false).unwrap();
        assert!(w.queue.is_empty());
        assert_eq!(w.unattended(&*h), [5]);
    }
    let (_dir, c, mut w, h) = setup(false);
    event(&mut w, &c, "progress", true);
    w.configure_follow(false).unwrap();
    lose(&mut w, &c, &h);
    w.look_again(&*h, false).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(w.unattended(&*h), [5], "reviews are off");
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
    // The fourth report says why it waits and has one manual review.
    let held = w.wake.follow.status().pending.remove(0);
    let why = Some("Three automatic reviews left it open");
    assert!(held.paused && held.reason.as_deref() == why);
    let again = |w: &mut Writer| {
        let person = Principal::from(&c).context(w);
        w.continue_worker(&*h, person, 5, held.seq)
    };
    again(&mut w).unwrap();
    assert!(!w.queue[0].automatic && again(&mut w).is_err());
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
fn default_start_is_reviewed_as_the_desktop_and_rechecks_rights() {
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
        assert_eq!(w.queue.len(), usize::from(mode != "revoked"), "{mode}");
        if let Some(job) = w.queue.front() {
            assert!(job.automatic);
            assert!(matches!(&job.context.caller, Caller::Desktop(l) if l == "main"));
        }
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
    // Both replies were prose only, so both reports stay with the person.
    assert_eq!(w.wake.follow.status().pending.len(), 2);
    assert_eq!(h.starts.load(SeqCst), 3);
}

/// Runs the queued turn as the driver does, with at most one tool receipt.
fn turn(w: &mut Writer, c: &Context, tool: Option<(&str, serde_json::Value)>, end: TurnState) {
    let key = w.queue.pop_front().unwrap().key;
    w.state(&key.turn, TurnState::Running, None).unwrap();
    w.active = Some(Active {
        key: key.clone(),
        stopped: false,
    });
    if let Some((op, result)) = tool {
        receipt(w, c, &key.turn, op, result);
    }
    w.state(&key.turn, end, None).unwrap();
    w.active = None;
}
fn receipt(w: &mut Writer, c: &Context, turn: &str, op: &str, result: serde_json::Value) {
    let key = TurnKey {
        space: c.space.clone(),
        activation: c.activation,
        generation: w.change.generation,
        turn: turn.into(),
    };
    let request = w.journal.page(None).unwrap().records.len();
    let args = json!({"requestId":request.to_string(),"revision":request});
    journal::receipts::once(&c.workspace, &key, op, &args, || Ok(result)).unwrap();
}
fn pending(w: &Writer) -> usize {
    w.wake.follow.status().pending.len()
}
fn hire(c: &Context, run: &str) {
    let owner = Owner::Bot(c.space.clone(), c.activation);
    delegation::approved(&c.workspace, Some(&owner), 5, run, Some(&c.caller), false);
}
/// One pass of the scheduler.
fn pass(w: &mut Writer, h: &Arc<Fake>) {
    if w.wake.watching() {
        w.reconcile(&**h, false).unwrap();
    } else {
        w.delegated(&**h).unwrap();
    }
}

#[test]
fn only_a_matching_receipt_closes_a_report_in_both_modes() {
    let done = json!({"task":5,"revision":2,"status":"done"});
    let asked = json!({"task":5,"revision":2,"status":"needs_you","question":"Which one?"});
    let sent = json!({"status":"delivered","runId":"run"});
    for grouped in [false, true] {
        for (tool, open) in [
            (None, 1),
            (Some(("task_update", done.clone())), 0),
            (Some(("ask_owner", asked.clone())), 0),
            (Some(("task_update", asked.clone())), 0),
            (Some(("task_send", sent.clone())), 0),
            (Some(("task_update", json!({"task":6,"status":"done"}))), 1),
            (
                Some(("task_update", json!({"task":5,"status":"in_progress"}))),
                1,
            ),
            (
                Some(("task_send", json!({"status":"delivered","runId":"other"}))),
                1,
            ),
            (
                Some((
                    "agent_spawn",
                    json!({"task":5,"proposalId":"p","status":"pending_review"}),
                )),
                1,
            ),
        ] {
            let (_dir, c, mut w, h) = setup(grouped);
            task(&h, 1, 0);
            event(&mut w, &c, "done", true);
            pass(&mut w, &h);
            assert_eq!(w.queue.len(), 1);
            assert!(w.wake.follow.status().pending[0].reviewing);
            let label = format!("{grouped} {tool:?}");
            turn(&mut w, &c, tool, TurnState::Completed);
            assert_eq!(pending(&w), open, "{label}");
            // An unresolved report never starts another turn by itself.
            for _ in 0..3 {
                pass(&mut w, &h);
                assert!(w.queue.is_empty(), "{label}");
            }
            assert_eq!(w.wake.spent.len(), 1);
            drop(w);
            assert_eq!(pending(&open_after(&c, &h)), open, "{label}");
        }
    }
}
fn open_after(c: &Context, h: &Arc<Fake>) -> Writer {
    let mut w = open(c);
    pass(&mut w, h);
    assert!(w.queue.is_empty());
    w
}

#[test]
fn a_started_worker_is_the_follow_up_but_a_waiting_proposal_is_not() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "failed", true);
    pass(&mut w, &h);
    let proposal = json!({"task":5,"proposalId":"p","status":"pending_review"});
    turn(
        &mut w,
        &c,
        Some(("agent_spawn", proposal)),
        TurnState::Completed,
    );
    pass(&mut w, &h);
    assert_eq!(pending(&w), 1);
    hire(&c, "second");
    pass(&mut w, &h);
    assert_eq!(pending(&w), 0);
    assert!(w.queue.is_empty());
}

#[test]
fn a_corrected_report_after_a_follow_up_is_new_evidence() {
    for grouped in [false, true] {
        let (_dir, c, mut w, h) = setup(grouped);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        let sent = json!({"status":"delivered","runId":"run"});
        turn(&mut w, &c, Some(("task_send", sent)), TurnState::Completed);
        // The follow-up waits for the worker.
        pass(&mut w, &h);
        assert!(w.queue.is_empty());
        event(&mut w, &c, "done", false);
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), 1);
        let done = json!({"task":5,"revision":2,"status":"done"});
        turn(
            &mut w,
            &c,
            Some(("task_update", done)),
            TurnState::Completed,
        );
        assert_eq!(pending(&w), 0);
        // The worker leaves after its finished report.
        event(&mut w, &c, "exited", false);
        pass(&mut w, &h);
        assert!(w.queue.is_empty());
        assert_eq!(w.wake.spent.len(), 2);
    }
}

#[test]
fn grouped_reviews_stop_after_three_and_leave_a_manual_review() {
    let (_dir, c, mut w, h) = setup(true);
    task(&h, 1, 0);
    for n in 0..5 {
        event(&mut w, &c, "question", n == 0);
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), usize::from(n < 3), "{n}");
        if n < 3 {
            turn(&mut w, &c, None, TurnState::Completed);
        }
    }
    let review = &w.wake.follow.status().pending[0];
    assert!(review.paused && !review.reviewing);
    let seq = review.seq;
    let person = Principal::from(&c).context(&w);
    w.continue_worker(&*h, person, 5, seq).unwrap();
    assert!(!w.queue[0].automatic);
    turn(&mut w, &c, None, TurnState::Completed);
    assert_eq!(w.wake.spent.len(), 3);
}

#[test]
fn a_mode_change_never_reviews_one_report_twice_or_drops_it() {
    // Received while automatic turns are paused, then turned off.
    let (_dir, c, mut w, h) = setup(true);
    task(&h, 1, 0);
    w.wake.paused = Some("Login required".into());
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    assert_eq!(pending(&w), 1);
    w.configure(&*h, &c, manage(false)).unwrap();
    pass(&mut w, &h);
    assert!(w.queue.is_empty());
    assert_eq!(pending(&w), 1);
    // Resumed instead, it gets its one turn.
    let (_dir, c, mut w, h) = setup(true);
    task(&h, 1, 0);
    w.wake.paused = Some("Login required".into());
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    w.configure(&*h, &c, manage(true)).unwrap();
    pass(&mut w, &h);
    assert_eq!(w.queue.len(), 1);
    turn(&mut w, &c, None, TurnState::Completed);
    // Already offered in one mode, it stays manual in the other.
    w.configure(&*h, &c, manage(false)).unwrap();
    pass(&mut w, &h);
    w.configure(&*h, &c, manage(true)).unwrap();
    pass(&mut w, &h);
    assert!(w.queue.is_empty());
    assert_eq!(pending(&w), 1);
}

#[test]
fn missing_tools_or_budget_keep_a_grouped_report_visible() {
    for reason in ["tools", "budget"] {
        let (_dir, c, mut w, h) = setup(true);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        if reason == "tools" {
            h.unavailable.store(true, SeqCst);
        } else {
            w.wake.spent = vec![now(); 12];
        }
        pass(&mut w, &h);
        assert!(w.queue.is_empty() && w.wake.paused.is_some());
        let spent = w.wake.spent.len();
        let w = open_after(&c, &h);
        assert_eq!(pending(&w), 1, "{reason}");
        assert_eq!(w.wake.spent.len(), spent);
    }
}

#[test]
fn a_restart_before_launch_repeats_a_grouped_review_once() {
    let (_dir, c, mut w, h) = setup(true);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    assert_eq!(w.queue.len(), 1);
    drop(w);
    let mut w = open(&c);
    assert_eq!(pending(&w), 1);
    pass(&mut w, &h);
    assert_eq!(w.queue.len(), 1);
    turn(&mut w, &c, None, TurnState::Completed);
    pass(&mut w, &h);
    assert!(w.queue.is_empty());
    assert_eq!(w.wake.spent.len(), 1);
}

#[test]
fn stop_closes_a_report_but_a_failure_or_lost_right_does_not() {
    for (end, person, open) in [
        (TurnState::Cancelled, true, 0),
        (TurnState::Cancelled, false, 1),
        (TurnState::Failed, false, 1),
        (TurnState::Uncertain, false, 1),
    ] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, "question", true);
        pass(&mut w, &h);
        let key = w.queue.pop_front().unwrap().key;
        w.state(&key.turn, TurnState::Running, None).unwrap();
        if person {
            w.mark_stopping(&key.turn).unwrap();
        }
        w.state(&key.turn, end, None).unwrap();
        assert_eq!(pending(&w), open, "{end:?} {person}");
        // A stopped task stays quiet. Any other gets a review for new evidence.
        if end != TurnState::Uncertain {
            event(&mut w, &c, "question", false);
            pass(&mut w, &h);
            assert_eq!(w.queue.len(), open);
        }
    }
    // Stop also works before the review starts.
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    let stop = ChatAction::Stop {
        turn: w.queue[0].key.turn.clone(),
        generation: w.change.generation,
    };
    let person = Principal::from(&c).context(&w);
    w.apply(&*h, person, stop).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(pending(&w), 0);
}

#[test]
fn a_task_closed_by_the_person_needs_no_review() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    turn(&mut w, &c, None, TurnState::Completed);
    assert_eq!(pending(&w), 1);
    h.tasks.lock().unwrap().clear();
    pass(&mut w, &h);
    assert_eq!(pending(&w), 0);
}

#[test]
fn both_review_modes_name_only_their_tasks_and_say_the_review_rule_once() {
    for grouped in [false, true] {
        let (_dir, c, mut w, h) = setup(grouped);
        task(&h, 1, 0);
        h.tasks
            .lock()
            .unwrap()
            .push(json!({"id":6,"revision":1,"personRevision":0,"title":"Unrelated"}));
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        let job = &w.queue[0];
        assert_eq!(job.input.matches(context::REPORT_REVIEW).count(), 1);
        let scope = if grouped {
            "tasks [5]"
        } else {
            "Task to review: {"
        };
        assert!(job.input.contains(scope));
        assert!(!job.input.contains("Unrelated"));
        // The chat shows the short line, not the instructions.
        let ChatItem::User { text, .. } = w.journal.read(job.seq).unwrap().unwrap().item else {
            panic!("no message");
        };
        assert!(!text.contains("doneMeans"));
    }
}

#[test]
fn a_waiting_question_survives_unrelated_work_and_repeated_reports() {
    for grouped in [false, true] {
        let (_dir, c, mut w, h) = setup(grouped);
        *h.tasks.lock().unwrap() = [5, 6]
            .map(|id| json!({"id":id,"revision":1,"personRevision":0,"title":"Test"}))
            .into();
        let owner = Owner::Bot(c.space.clone(), c.activation);
        for (id, name) in [(5, "oak"), (6, "elm")] {
            delegation::approved(&c.workspace, Some(&owner), id, name, Some(&c.caller), false);
        }
        let say = |w: &mut Writer, run: &str, id: u32| {
            let mut inbox = events::Inbox::default();
            inbox.push(run, Some(id), format!("{run} · done · result"));
            let batch = inbox.take(&c.workspace, &owner).unwrap();
            batch.append(&mut *w.journal).unwrap();
        };
        say(&mut w, "oak", 5);
        pass(&mut w, &h);
        let asked = json!({"task":5,"status":"needs_you","question":"Which one?"});
        turn(&mut w, &c, Some(("ask_owner", asked)), TurnState::Completed);
        assert_eq!(pending(&w), 0);
        // The same report again is no new evidence and silence is no answer.
        say(&mut w, "oak", 5);
        pass(&mut w, &h);
        assert!(w.queue.is_empty(), "{grouped}");
        // Another task finishes meanwhile and is reviewed alone.
        say(&mut w, "elm", 6);
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), 1);
        let open = w.wake.follow.status().pending;
        assert_eq!(open.len(), 1);
        assert!(open[0].task == 6 && open[0].reviewing);
        let done = json!({"task":6,"status":"done"});
        turn(
            &mut w,
            &c,
            Some(("task_update", done)),
            TurnState::Completed,
        );
        assert_eq!(pending(&open_after(&c, &h)), 0);
        assert_eq!(w.wake.spent.len(), 2);
    }
}

#[test]
fn a_queued_review_keeps_its_instructions_once_after_a_restart() {
    for mode in ["single", "manual", "grouped"] {
        let (_dir, c, mut w, h) = setup(mode == "grouped");
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        if mode == "manual" {
            turn(&mut w, &c, None, TurnState::Completed);
            let seq = w.wake.follow.status().pending[0].seq;
            let person = Principal::from(&c).context(&w);
            w.continue_worker(&*h, person, 5, seq).unwrap();
        }
        let before = w.queue[0].input.clone();
        drop(w);
        let mut w = open(&c);
        for _ in 0..2 {
            w.restore_jobs(&*h).unwrap();
        }
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), 1, "{mode}");
        let input = &w.queue[0].input;
        assert_eq!(
            input.matches(context::REPORT_REVIEW).count(),
            1,
            "{mode}: {input}"
        );
        if mode != "grouped" {
            assert_eq!(*input, before);
        }
        // One launch, one charge, and no second turn for the same report.
        let mut w = run(w, &h);
        pass(&mut w, &h);
        assert!(w.queue.is_empty(), "{mode}");
        assert_eq!(h.starts.load(SeqCst), 1);
        assert_eq!(w.wake.spent.len(), 1);
    }
}

#[test]
fn a_restart_drops_a_queued_review_of_a_closed_task() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    drop(w);
    h.tasks.lock().unwrap().clear();
    let mut w = open(&c);
    w.restore_jobs(&*h).unwrap();
    assert!(w.queue.is_empty());
    pass(&mut w, &h);
    assert_eq!(pending(&w), 0);
}

/// A worker the host started by the default, with no saved setting.
fn default_report(w: &mut Writer, c: &Context, kind: &str) {
    let owner = Owner::Bot(c.space.clone(), c.activation);
    delegation::approved(&c.workspace, Some(&owner), 5, "run", None, true);
    event(w, c, kind, false);
}
fn card(w: &Writer, h: &Arc<Fake>, c: &Context) -> FollowReview {
    let status = w.wake.status(&**h, c, w.selection.engine);
    status.follow.unwrap().pending.remove(0)
}

#[test]
fn nothing_saved_reviews_by_default_and_says_what_stops_it() {
    // A first report in a Space with no wake file, also after a restart.
    for restart in [false, true] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        assert!(!path(&c.workspace, &c.space).unwrap().exists());
        default_report(&mut w, &c, "done");
        if restart {
            drop(w);
            w = open(&c);
        }
        w.observe(&*h).unwrap();
        assert!(card(&w, &h, &c).waiting);
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), 1);
        assert!(card(&w, &h, &c).reviewing);
        turn(&mut w, &c, None, TurnState::Completed);
        assert_eq!(w.wake.spent.len(), 1);
        let left = card(&w, &h, &c);
        assert!(!left.waiting && left.reason.is_some());
    }
    for (stop, reason) in [
        ("off", follow::OFF),
        ("limit", "Hourly limit reached"),
        (
            "tools",
            "The Coordinator agent or its task tools are unavailable",
        ),
        ("rights", "No permission for an automatic review"),
    ] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        match stop {
            "off" => {
                w.configure_follow(false).unwrap();
            }
            "limit" => w.wake.spent = vec![now(); 12],
            "tools" => h.unavailable.store(true, SeqCst),
            _ => h.manage_revoked.store(true, SeqCst),
        }
        default_report(&mut w, &c, "done");
        pass(&mut w, &h);
        assert!(w.queue.is_empty(), "{stop}");
        w = open_after(&c, &h);
        let review = card(&w, &h, &c);
        assert!(!review.waiting);
        let shown = review.reason.unwrap();
        assert!(shown.starts_with(reason), "{shown}");
        // Only a limit has a known end.
        assert_eq!(shown.contains("room again in about"), stop == "limit");
        let told = notices(&w);
        assert_eq!(
            told.len(),
            usize::from(stop != "off") + usize::from(stop == "off") * 2
        );
        assert!(told[0].contains(reason) && told[0].ends_with("to review it now"));
        assert_eq!(w.wake.spent.len(), if stop == "limit" { 12 } else { 0 });
    }
}

#[test]
fn a_saved_automatic_mode_shows_its_pause_on_the_report() {
    let (_dir, c, mut w, h) = setup(true);
    task(&h, 1, 0);
    w.wake.spent = vec![now(); 12];
    default_report(&mut w, &c, "done");
    pass(&mut w, &h);
    let review = card(&w, &h, &c);
    assert!(!review.waiting && w.queue.is_empty());
    assert_eq!(review.reason.as_deref(), Some("Hourly limit reached"));
}

#[test]
fn a_device_reviews_only_its_own_workers_and_only_with_the_typing_grant() {
    let (_dir, c, mut w, h) = setup(false);
    *h.tasks.lock().unwrap() = [5, 6]
        .map(|id| json!({"id":id,"revision":1,"personRevision":0,"title":"Test"}))
        .into();
    h.typing.lock().unwrap().push("typing".into());
    let owner = Owner::Bot(c.space.clone(), c.activation);
    for (id, run, device) in [(5, "oak", "plain"), (6, "elm", "typing")] {
        let by = Principal::Device(device.into(), 3).context(&w).caller;
        delegation::approved(&c.workspace, Some(&owner), id, run, Some(&by), false);
        let mut inbox = events::Inbox::default();
        inbox.push(run, Some(id), format!("{run} · done · result"));
        let batch = inbox.take(&c.workspace, &owner).unwrap();
        batch.append(&mut *w.journal).unwrap();
    }
    pass(&mut w, &h);
    // The plain device never runs and the desktop does not stand in for it.
    assert_eq!(w.queue.len(), 1);
    assert_eq!(w.queue[0].review, Some((6, "elm".into())));
    assert!(matches!(&w.queue[0].context.caller, Caller::Browser(s) if s.device_id == "typing"));
    let status = w.wake.follow.status().pending;
    let plain = status.iter().find(|r| r.task == 5).unwrap();
    assert!(!plain.waiting && plain.reason.as_ref().unwrap().contains("may not type"));
}

#[test]
fn a_follow_up_answer_and_a_failure_wake_by_default_until_the_cap() {
    // The reassigned worker is a new run of the same task, started by the default.
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    default_report(&mut w, &c, "done");
    pass(&mut w, &h);
    turn(&mut w, &c, None, TurnState::Completed);
    assert_eq!(pending(&w), 1);
    let owner = Owner::Bot(c.space.clone(), c.activation);
    for (n, kind) in ["done", "failed", "exited"].into_iter().enumerate() {
        let name = format!("again-{n}");
        delegation::approved(&c.workspace, Some(&owner), 5, &name, None, true);
        pass(&mut w, &h);
        // The new worker is the answer to the open report.
        assert_eq!(pending(&w), 0, "{kind}");
        let mut inbox = events::Inbox::default();
        inbox.push(&name, Some(5), format!("Oak · {kind} · evidence"));
        let batch = inbox.take(&c.workspace, &owner).unwrap();
        batch.append(&mut *w.journal).unwrap();
        // The answer also wakes when Tyller restarted in between.
        drop(w);
        w = open(&c);
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), usize::from(n < 2), "{kind}");
        if n < 2 {
            turn(&mut w, &c, None, TurnState::Completed);
        }
    }
    let left = card(&w, &h, &c);
    assert!(left.paused && !left.waiting && left.reason.is_some());
    assert_eq!(w.wake.spent.len(), 3);
}

/// What the chat told the person, newest first.
fn notices(w: &Writer) -> Vec<String> {
    let records = w.journal.page(None).unwrap().records.into_iter().rev();
    records
        .filter_map(|r| match r.item {
            ChatItem::Worker { run, summary, .. } if run.is_empty() => Some(summary),
            _ => None,
        })
        .collect()
}

#[test]
fn a_limit_tells_when_it_has_room_and_never_promises_a_retry() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let start = now() - 3000;
    w.wake.spent = vec![start; 12];
    default_report(&mut w, &c, "done");
    pass(&mut w, &h);
    let shown = card(&w, &h, &c).reason.unwrap();
    assert!(shown.contains("about 10 min"), "{shown}");
    w.wake.spent = vec![start - 3600; 12];
    let mut saved = serde_json::to_value(&w.wake).unwrap();
    saved["follow"]["tasks"]["5"]["until"] = json!(start);
    w.wake = serde_json::from_value(saved).unwrap();
    assert!(card(&w, &h, &c).reason.unwrap().contains("room again"));
    pass(&mut w, &h);
    assert!(w.queue.is_empty(), "room alone starts no review");
}

#[test]
fn a_review_that_never_started_differs_from_one_without_a_decision() {
    // The app ended after the report was marked and before its turn ran.
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    drop(w);
    let w = open(&c);
    let shown = card(&w, &h, &c).reason.unwrap();
    assert_eq!(shown, "The review could not start");

    for (end, person, reason, expected) in [
        (
            TurnState::Completed,
            false,
            None,
            "ended without a decision",
        ),
        (
            TurnState::Failed,
            false,
            Some("quota_exhausted"),
            "Quota exhausted",
        ),
        (TurnState::Failed, false, Some("odd"), "Engine failed"),
        (TurnState::Cancelled, false, None, "was cancelled"),
        (TurnState::Uncertain, false, None, "was interrupted"),
        (TurnState::Cancelled, true, None, "You stopped"),
    ] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        let key = w.queue.pop_front().unwrap().key;
        w.state(&key.turn, TurnState::Running, None).unwrap();
        if person {
            w.mark_stopping(&key.turn).unwrap();
        }
        w.state(&key.turn, end, reason.map(str::to_owned)).unwrap();
        if end != TurnState::Uncertain {
            assert!(notices(&w)[0].contains(expected), "{:?}", notices(&w));
        }
        if !person {
            let shown = card(&w, &h, &c).reason.unwrap();
            assert!(shown.contains(expected), "{shown}");
        }
        // A notice is no turn.
        assert!(w.queue.is_empty());
    }
}

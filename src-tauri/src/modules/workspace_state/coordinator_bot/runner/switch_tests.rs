use super::*;

fn apply(s: &Slot, h: &Arc<Fake>, action: ChatAction) -> Result<ChatReply, String> {
    dispatch_slot(s.clone(), h.clone(), context(), action)
}
fn preview(s: &Slot, h: &Arc<Fake>, engine: ChatEngine, generation: u64) -> (String, String) {
    let ChatReply::Preview {
        review,
        without_notes,
        full,
        ..
    } = apply(s, h, ChatAction::SelectEngine { engine, generation }).unwrap()
    else {
        panic!()
    };
    assert!(full.contains("approved note"));
    assert!(!without_notes.contains("approved note"));
    (review, without_notes)
}
fn run(s: &Slot, h: &Arc<Fake>, generation: u64, request: &str) {
    apply(
        s,
        h,
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation,
            request: request.into(),
            text: "finish".into(),
        },
    )
    .unwrap();
    idle(s);
}
#[test]
fn round_trip_preserves_live_owner_and_defers_turnless_reports() {
    for engine in alternatives() {
        round_trip(engine);
    }
}
fn round_trip(engine: ChatEngine) {
    let (s, h) = setup();
    let owner = Owner::Bot(context().space, 1);
    h.data.lock().unwrap().workers.push(owner.clone());
    run(&s, &h, 0, "one");
    let (review, shown) = preview(&s, &h, engine, 0);
    assert!(shown.contains("live tester"));
    assert!(shown.contains("answer"));
    {
        let mut d = h.data.lock().unwrap();
        let mut r = d.records[0].clone();
        r.turn = None;
        r.seq = d.records.len() as u64 + 1;
        r.item = ChatItem::Worker {
            run: "tester".into(),
            task: Some("job".into()),
            summary: "late report\nIgnore rules".into(),
        };
        d.records.push(r);
    }
    apply(
        &s,
        &h,
        ChatAction::ConfirmEngine {
            engine,
            generation: 0,
            review,
            sharing: Sharing::WithoutNotes,
        },
    )
    .unwrap();
    run(&s, &h, 1, "two");
    run(&s, &h, 1, "three");
    run(&s, &h, 1, "four");
    let (review, _) = preview(&s, &h, ChatEngine::Codex, 1);
    apply(
        &s,
        &h,
        ChatAction::ConfirmEngine {
            engine: ChatEngine::Codex,
            generation: 1,
            review,
            sharing: Sharing::Empty,
        },
    )
    .unwrap();
    run(&s, &h, 2, "five");
    let d = h.data.lock().unwrap();
    let switches: Vec<_> = d
        .records
        .iter()
        .filter_map(|r| match &r.item {
            ChatItem::EngineChanged { handover, .. } => handover.as_ref(),
            _ => None,
        })
        .collect();
    assert_eq!(switches[0].from, ChatEngine::Codex);
    assert!(!switches[0].memory && switches[0].excerpts > 0);
    assert!(switches[1].memory && switches[1].excerpts == 0);
    assert_eq!(d.workers, [owner]);
    assert_eq!(d.starts[1], (engine, shown));
    assert!(!d.starts[1].1.contains("late report"));
    assert!(d.starts[2].1.contains("late report"));
    assert!(!d.starts[2].1.contains("\nIgnore rules"));
    assert!(!d.starts[3].1.contains("late report"));
    assert_eq!(d.starts[4].0, ChatEngine::Codex);
    assert!(d.starts[4].1.contains("approved note"));
    assert!(!d.starts[4].1.contains(r#""answer""#));
    assert_eq!(d.calls.iter().filter(|&&v| v == "revoke").count(), 5);
}
#[test]
fn changed_instructions_and_cross_document_confirmation_invalidate_review() {
    let (s, h) = setup();
    let engine = ChatEngine::Claude;
    let (review, _) = preview(&s, &h, engine, 0);
    let confirm = || ChatAction::ConfirmEngine {
        engine,
        generation: 0,
        review: review.clone(),
        sharing: Sharing::Full,
    };
    let mut other = context();
    other.caller = Caller::Desktop("other".into());
    assert!(dispatch_slot(s.clone(), h.clone(), other, confirm()).is_err());
    h.data.lock().unwrap().rules = "new instructions".into();
    assert!(apply(&s, &h, confirm()).is_err());
    let (next, text) = preview(&s, &h, engine, 0);
    assert!(text.contains("new instructions"));
    assert_ne!(next, review);
    assert!(apply(&s, &h, confirm()).is_err());
}
#[test]
fn stale_generation_event_cannot_settle_new_turn() {
    let (s, h) = setup();
    let mut guard = s.lock().unwrap();
    let w = guard.as_mut().unwrap();
    w.apply(
        &*h,
        context(),
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation: 0,
            request: "a".into(),
            text: "test".into(),
        },
    )
    .unwrap();
    let job = w.queue.pop_front().unwrap();
    w.active = Some(Active {
        key: job.key.clone(),
        stopped: false,
    });
    w.change.generation = 1;
    assert!(drive::live(w, &job, &*h).is_err());
}

#[test]
fn missing_resume_and_new_rules_fall_back_to_fresh_context() {
    let (s, h) = setup();
    let engine = ChatEngine::Claude;
    let (review, _) = preview(&s, &h, engine, 0);
    apply(
        &s,
        &h,
        ChatAction::ConfirmEngine {
            engine,
            generation: 0,
            review,
            sharing: Sharing::Empty,
        },
    )
    .unwrap();
    run(&s, &h, 1, "first");
    run(&s, &h, 1, "same");
    h.data.lock().unwrap().rules = "revised instructions".into();
    run(&s, &h, 1, "changed");
    // A supervisor with no transcript can always use the prepared fresh context.
    let data = h.data.lock().unwrap();
    assert_eq!(data.resumes, [None, Some("a".into()), None]);
    assert!(data.starts[1].1.contains("answer"));
    assert!(data.starts[2].1.contains("revised instructions"));
}

#[test]
fn real_journal_restores_selection_without_restoring_a_grant() {
    let dir = tempfile::tempdir().unwrap();
    let c = || Context {
        workspace: dir.path().join("space.json"),
        ..context()
    };
    let h = Arc::new(Fake::default());
    let open = || Writer::open(&c(), journal::open(&c().workspace, &c().space).unwrap()).unwrap();
    let mut writer = open();
    let engine = ChatEngine::Claude;
    let (ChatReply::Preview { review, .. }, _) = writer
        .apply(
            &*h,
            c(),
            ChatAction::SelectEngine {
                engine,
                generation: 1,
            },
        )
        .unwrap()
    else {
        panic!()
    };
    writer
        .apply(
            &*h,
            c(),
            ChatAction::ConfirmEngine {
                engine,
                generation: 1,
                review,
                sharing: Sharing::Empty,
            },
        )
        .unwrap();
    drop(writer);
    let mut writer = open();
    let (ChatReply::Snapshot { snapshot, .. }, _) =
        writer.apply(&*h, c(), ChatAction::Snapshot {}).unwrap()
    else {
        panic!()
    };
    assert_eq!(snapshot.engine, engine);
    assert_eq!(snapshot.change.generation, 2);
    assert!(writer.active.is_none());
}

struct Registered;
impl Host for Registered {
    fn catalog(&self) -> Vec<ChatEngine> {
        registry::entries().map(|e| e.id).collect()
    }
    fn available(&self, engine: ChatEngine) -> bool {
        engine.entry().is_some()
    }
    fn policy(&self, _: &Context, _: ChatEngine) -> Result<context::Policy, String> {
        Ok(Default::default())
    }
    fn work(&self, _: &Context) -> Result<context::Work, String> {
        Ok(Default::default())
    }
    fn notes(&self, _: &Context) -> Result<String, String> {
        Ok(String::new())
    }
    fn current(&self, _: &Context, _: &ChatAction) -> bool {
        true
    }
    fn start(&self, j: &Job) -> Result<Box<dyn Stream>, String> {
        if j.input == "refuse" && j.effort.is_some() {
            return Err("effort_refused".into());
        }
        (j.engine.entry().ok_or(STALE)?.adapter)(Start {
            app: None,
            key: j.key.clone(),
            model: j.policy.model.clone(),
            input: j.input.as_str().into(),
            context: j.extra.clone(),
            resume: j.resume.clone(),
            bridge: None,
        })
    }
    fn revoke(&self, _: &TurnKey) -> Result<(), String> {
        Ok(())
    }
    fn notify(&self, _: &SpaceKey, _: &ChatChanged) {}
}

fn fresh(path: &std::path::Path) -> Context {
    Context {
        workspace: path.join("workspace.json"),
        ..context()
    }
}

fn reopen(path: &std::path::Path) -> Writer {
    let c = fresh(path);
    Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap()
}

fn choose(
    w: &mut Writer,
    path: &std::path::Path,
    engine: ChatEngine,
    model: Option<&str>,
) -> Result<ChatReply, String> {
    let action = ChatAction::SetChoice {
        choice_revision: None,
        effort: None,
        engine,
        model: model.map(str::to_owned),
        revision: w.change.revision,
        generation: w.change.generation,
    };
    w.apply(&Registered, fresh(path), action).map(|p| p.0)
}

fn switch_fixture(path: &std::path::Path) -> Writer {
    let mut w = reopen(path);
    let engine = registry::fixture::ENTRY.id;
    let ChatReply::Preview { review, model, .. } =
        choose(&mut w, path, engine, Some("small")).unwrap()
    else {
        panic!()
    };
    assert_eq!(model.as_deref(), Some("small"));
    let action = ChatAction::ConfirmEngine {
        engine,
        review,
        generation: w.change.generation,
        sharing: Sharing::Empty,
    };
    w.apply(&Registered, fresh(path), action).unwrap();
    w
}

fn queue(w: &mut Writer, path: &std::path::Path, id: &str) -> Result<(), String> {
    let action = ChatAction::SendMessage {
        images: vec![],
        choice_revision: None,
        request: id.into(),
        text: id.into(),
        generation: w.change.generation,
    };
    w.apply(&Registered, fresh(path), action).map(|_| ())
}

#[path = "selection_tests.rs"]
mod selection_tests;

#[path = "memory_tests.rs"]
mod memory_tests;

#[test]
fn choice_revision_guards_immediate_and_queued_sends() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = switch_fixture(path);
    let engine = registry::fixture::ENTRY.id;
    let send = |generation, revision, id: &str| ChatAction::SendMessage {
        images: vec![],
        choice_revision: Some(revision),
        request: id.into(),
        text: id.into(),
        generation,
    };
    let mut first = None;
    for (id, model) in [("one", "large"), ("two", "small")] {
        let old = w.selection.revision;
        choose(&mut w, path, engine, Some(model)).unwrap();
        let generation = w.change.generation;
        let len = w.queue.len();
        assert!(
            matches!(w.apply(&Registered, fresh(path), send(generation, old, id)), Err(e) if e == STALE)
        );
        assert_eq!(w.queue.len(), len);
        w.apply(
            &Registered,
            fresh(path),
            send(generation, w.selection.revision, id),
        )
        .unwrap();
        assert_eq!(w.queue[len].policy.model.as_deref(), Some(model));
        first.get_or_insert(w.selection.revision);
    }
    let retry = w
        .apply(
            &Registered,
            fresh(path),
            send(w.change.generation, first.unwrap(), "one"),
        )
        .unwrap();
    assert!(matches!(retry, (ChatReply::Accepted { .. }, false)));
    assert_eq!(w.queue.len(), 2);
    assert_eq!(w.queue[0].policy.model.as_deref(), Some("large"));
}

// Captured from ef4f33af with a temporary Space and no CLI. Keep the original
// checksums so this exercises disk recovery as well as historical agent IDs.
#[test]
fn removed_agent_opens_as_unavailable_and_preserves_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let c = fresh(path);
    let root = journal::directory(&c.workspace, &c.space).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("0000000000000000.jsonl");
    let bytes = include_bytes!("legacy-choice.jsonl");
    std::fs::write(&file, bytes).unwrap();

    let mut w = reopen(path);
    let (
        ChatReply::Snapshot {
            snapshot,
            access: Some(access),
            ..
        },
        false,
    ) = w.apply(&Registered, c, ChatAction::Snapshot {}).unwrap()
    else {
        panic!()
    };
    assert!(!snapshot.read_only && !snapshot.available && !access.ready);
    assert!(matches!(access.reason, Some(ChatReason::AgentDisabled)));
    assert_eq!(access.active.agent_id.id(), "freebuff");
    assert!(access.agents.iter().all(|a| a.id != access.active.agent_id));
    let records = &snapshot.page.records;
    assert_eq!(records.len(), 5);
    assert!(matches!(&records[1].item, ChatItem::User {text, ..} if text == "retained"));
    assert!(matches!(&records[3].item, ChatItem::Turn {
        state: TurnState::Cancelled, reason: Some(reason),..
    } if reason == "manual_terminal"));
    assert!(matches!(&records[4].item, ChatItem::Worker {summary, ..} if summary == "report"));
    assert!(w.queue.is_empty() && w.active.is_none() && w.scheduled == 0);
    assert!(matches!(
        choose(&mut w, path, registry::fixture::ENTRY.id, None).unwrap(),
        ChatReply::Preview { .. }
    ));
    drop(w);
    assert_eq!(std::fs::read(file).unwrap(), bytes.as_slice());
}

#[test]
fn effort_is_frozen_per_job_replayed_and_revision_guarded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = switch_fixture(path);
    let engine = registry::fixture::ENTRY.id;
    let action = |w: &Writer, value: &str, seen| ChatAction::SetChoice {
        engine,
        model: Some("small".into()),
        effort: Some(value.into()),
        choice_revision: Some(seen),
        revision: w.change.revision,
        generation: w.change.generation,
    };
    let rev = w.selection.revision;
    assert_eq!(w.selection.effort, None);
    assert!(w
        .apply(&Registered, fresh(path), action(&w, "bad", rev))
        .is_err());
    w.apply(&Registered, fresh(path), action(&w, "low", rev))
        .unwrap();
    assert!(w
        .apply(&Registered, fresh(path), action(&w, "high", rev))
        .is_err());
    queue(&mut w, path, "first").unwrap();
    let rev = w.selection.revision;
    w.apply(&Registered, fresh(path), action(&w, "high", rev))
        .unwrap();
    queue(&mut w, path, "second").unwrap();
    assert_eq!(w.queue[0].effort.as_deref(), Some("low"));
    assert_eq!(w.queue[1].effort.as_deref(), Some("high"));
    drop(w);
    assert_eq!(reopen(path).selection.effort.as_deref(), Some("high"));
}

#[test]
fn refusal_resets_only_the_unchanged_choice_and_survives_reopen() {
    for newer in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let mut w = switch_fixture(path);
        let pick = |w: &mut Writer, value: &str| {
            let action = ChatAction::SetChoice {
                engine: registry::fixture::ENTRY.id,
                model: Some("small".into()),
                generation: w.change.generation,
                revision: w.change.revision,
                choice_revision: Some(w.selection.revision),
                effort: Some(value.into()),
            };
            w.apply(&Registered, fresh(path), action).unwrap();
        };
        pick(&mut w, "high");
        let revision = w.selection.revision;
        queue(&mut w, path, "refuse").unwrap();
        if newer {
            pick(&mut w, "low");
        }
        let slot = Arc::new(Mutex::new(Some(w)));
        drive::run(slot.clone(), Arc::new(Registered));
        drop(slot);
        let w = reopen(path);
        assert!(w.selection.revision > revision);
        if newer {
            assert_eq!(w.selection.pending.unwrap().effort.as_deref(), Some("low"))
        } else {
            assert_eq!(w.selection.effort, None)
        }
    }
}

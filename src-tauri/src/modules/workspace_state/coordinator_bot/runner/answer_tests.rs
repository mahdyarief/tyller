use super::*;
use crate::modules::workspace_state::task_list::{self, Change, Status};

fn path(c: &Context) -> PathBuf {
    task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap()
}
fn ask(c: &Context, confirm: bool) -> ChatAction {
    let mut list = task_list::TaskList::new();
    let old = task_list::create(&mut list, "Release", "", 1).unwrap();
    let mut change = Change {
        note: Some("Tests passed, phone unchecked".into()),
        ..Default::default()
    };
    change
        .coordinator(&old, &serde_json::json!({"question":"When?"}))
        .unwrap();
    // Older versions asked for acceptance, and such a card can still wait.
    change.ask.as_mut().unwrap().confirm = confirm;
    task_list::agent_update(&mut list, old.id, 1, change, Default::default(), 2).unwrap();
    fs::write(path(c), task_list::encode_list(&list).unwrap()).unwrap();
    ChatAction::AnswerTask(TaskAnswer {
        task: old.id,
        revision: 2,
        text: "Tomorrow".into(),
        close: false,
        ..Default::default()
    })
}
pub(super) fn apply(
    c: &Context,
    prepare: Prepare,
    change: impl FnOnce(&mut task_list::TaskList) -> Result<ListTask, String>,
) -> Result<(), String> {
    let mut list = task_list::load(&path(c)).unwrap();
    let task = change(&mut list)?;
    prepare(&task)?;
    fs::write(path(c), task_list::encode_list(&list).unwrap()).unwrap();
    Ok(())
}
fn open(c: &Context) -> Writer {
    Writer::open(c, journal::open(&c.workspace, &c.space).unwrap()).unwrap()
}
#[test]
fn remote_answer_is_queued_once_and_recovers_under_original_device() {
    let f = Fixture::new();
    let c = f.context(true);
    let action = ask(&c, false);
    let mut w = open(&c);
    w.active = Some(Active {
        key: TurnKey {
            space: c.space.clone(),
            activation: 1,
            generation: 1,
            turn: "running".into(),
        },
        stopped: false,
    });
    w.apply(&*f, f.context(true), action).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert!(!w.queue[0].automatic);
    assert!(w.queue[0].input.contains("When?"));
    let turn = w.queue[0].key.turn.clone();
    assert!(w
        .apply(
            &*f,
            f.context(false),
            ChatAction::AnswerTask(TaskAnswer {
                task: 1,
                revision: 2,
                text: "Other".into(),
                close: false,
                ..Default::default()
            })
        )
        .is_err());
    drop(w);
    let mut w = open(&f.context(false));
    w.restore_jobs(&*f).unwrap();
    w.restore_jobs(&*f).unwrap();
    w.resume_answers(&*f).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert_eq!(w.queue[0].key.turn, turn);
    assert!(matches!(w.queue[0].context.caller, Caller::Browser(_)));
    drop(w);
    f.revoked.store(true, SeqCst);
    let mut w = open(&f.context(false));
    w.resume_answers(&*f).unwrap();
    assert!(w.queue.is_empty());
}
/// A finished audit that offers its next execution step.
fn offer(c: &Context, text: &str, close: bool) -> ChatAction {
    let mut list = task_list::TaskList::new();
    let old = task_list::create(&mut list, "UX audit", "", 1).unwrap();
    let mut change = Change {
        status: Some(Status::Done),
        note: Some("3 P1 found, phone unchecked".into()),
        ..Default::default()
    };
    let args = serde_json::json!({"nextSteps":["Start with the P1 fixes","Test phones"],"why":"Totals differ"});
    change.coordinator(&old, &args).unwrap();
    task_list::agent_update(&mut list, old.id, 1, change, Default::default(), 2).unwrap();
    fs::write(path(c), task_list::encode_list(&list).unwrap()).unwrap();
    ChatAction::AnswerTask(TaskAnswer {
        task: 2,
        revision: 2,
        text: text.into(),
        close,
        ..Default::default()
    })
}
fn status(c: &Context, id: u32) -> Status {
    task_list::load(&path(c)).unwrap().task(id).unwrap().status
}

#[test]
fn a_picked_next_step_starts_once_on_its_linked_task() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut w = open(&c);
    let action = offer(&c, "Start with the P1 fixes", false);
    w.resume_answers(&*f).unwrap();
    assert!(w.queue.is_empty(), "silence starts nothing");
    w.apply(&*f, f.context(false), action).unwrap();
    assert_eq!(
        (status(&c, 1), status(&c, 2)),
        (Status::Done, Status::InProgress)
    );
    let again = ChatAction::AnswerTask(TaskAnswer {
        task: 2,
        revision: 2,
        text: "Start with the P1 fixes".into(),
        close: false,
        ..Default::default()
    });
    assert!(w.apply(&*f, f.context(false), again).is_err());
    assert_eq!(w.queue.len(), 1);
    let input = w.queue[0].input.clone();
    for part in [
        "My answer: Start with the P1 fixes",
        "Task #2 (\"Start with the P1 fixes\")",
        "without asking again",
        "start nothing else",
    ] {
        assert_eq!(input.matches(part).count(), 1, "{part}");
    }
    assert!(!w.queue[0].automatic);
    // The same instructions and one turn after a restart.
    let turn = w.queue[0].key.turn.clone();
    drop(w);
    let mut w = open(&c);
    w.restore_jobs(&*f).unwrap();
    w.resume_answers(&*f).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert_eq!((&w.queue[0].input, &w.queue[0].key.turn), (&input, &turn));
}

#[test]
fn stopping_starts_no_turn_and_other_text_is_followed() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut w = open(&c);
    w.apply(&*f, f.context(false), offer(&c, "", true)).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(status(&c, 2), Status::Done);

    let f = Fixture::new();
    let c = f.context(false);
    let mut w = open(&c);
    let other = offer(&c, "Check the contrast first", false);
    w.apply(&*f, f.context(false), other).unwrap();
    assert_eq!(
        (status(&c, 1), status(&c, 2)),
        (Status::Done, Status::InProgress)
    );
    let input = &w.queue[0].input;
    assert!(input.contains("My answer: Check the contrast first"));
    assert!(input.contains("even if it was not one of the choices"));
}

#[test]
fn a_saved_confirmation_closes_quietly_and_changes_reach_the_worker() {
    for close in [true, false] {
        let f = Fixture::new();
        fs::write(f.dir.path().join("mcp"), "").unwrap();
        let c = f.context(false);
        let mut action = ask(&c, true);
        if let ChatAction::AnswerTask(TaskAnswer { close: flag, .. }) = &mut action {
            *flag = close;
        }
        let mut w = open(&c);
        w.apply(&*f, f.context(false), action).unwrap();
        if close {
            assert!(w.queue.is_empty());
            assert_eq!(status(&c, 1), Status::Done);
        } else {
            let input = &w.queue[0].input;
            assert!(input.contains("give them to the worker of this task"));
            assert!(input.contains("Needs changes: Tomorrow"));
            assert!(!w.queue[0].automatic);
        }
    }
}

#[test]
fn closing_works_without_an_agent_and_silence_starts_nothing() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut action = ask(&c, true);
    let mut w = open(&c);
    // An open confirmation alone starts no turn.
    w.resume_answers(&*f).unwrap();
    assert!(w.queue.is_empty());
    if let ChatAction::AnswerTask(TaskAnswer { close, .. }) = &mut action {
        *close = true;
    }
    // Another agent waits for its review, so no turn can start.
    w.selection.pending = Some(ChatChoice {
        effort: None,
        agent_id: ChatEngine::Claude,
        model_id: None,
    });
    w.apply(&*f, f.context(false), action).unwrap();
    assert!(w.queue.is_empty());
    let list = task_list::load(&path(&c)).unwrap();
    assert_eq!(list.task(1).unwrap().status, Status::Done);
}

#[test]
fn a_recovered_queue_never_inherits_a_new_caller() {
    let f = Fixture::new();
    let c = f.context(true);
    let mut writer = journal::open(&c.workspace, &c.space).unwrap();
    let key = TurnKey {
        space: c.space.clone(),
        activation: 1,
        generation: 1,
        turn: "queued".into(),
    };
    writer
        .accept("q", "finish", &key, "browser", ChatEngine::Codex, None)
        .unwrap();
    drop(writer);
    let snapshot = f.snapshot(false);
    assert_eq!(snapshot.state, Some(TurnState::Cancelled));
    assert!(snapshot.page.records.iter().any(|r|
        matches!(&r.item, ChatItem::Turn {reason: Some(reason), ..} if reason == "not_delivered")
    ));
    assert_eq!(f.starts.load(SeqCst), 0);
    assert_eq!(f.send(false, "q", "finish"), "queued");
    assert_eq!(f.starts.load(SeqCst), 0);
}

#[test]
fn restart_before_journal_submit_requires_the_committed_task() {
    for committed in [false, true] {
        let f = Fixture::new();
        let c = f.context(false);
        let action = ask(&c, false);
        let before = fs::read(path(&c)).unwrap();
        let mut w = open(&c);
        w.apply(&*f, f.context(false), action).unwrap();
        drop(w);
        let other = Fixture::new();
        let target = other.context(false);
        let saved = |ctx: &Context| {
            journal::directory(&ctx.workspace, &ctx.space)
                .unwrap()
                .join("wake.json")
        };
        drop(open(&target));
        fs::copy(saved(&c), saved(&target)).unwrap();
        let bytes = if committed {
            fs::read(path(&c)).unwrap()
        } else {
            before
        };
        fs::write(path(&target), bytes).unwrap();
        let mut w = open(&target);
        w.resume_answers(&*other).unwrap();
        assert_eq!(w.queue.len(), usize::from(committed));
    }
}

#[test]
fn ask_owner_answer_is_not_requeued_by_restore_jobs() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut list = task_list::TaskList::new();
    let args = serde_json::json!({"context":"Export","question":"Format?","choices":["PDF","CSV"]});
    let task = task_list::ask_owner(&mut list, &args, Default::default(), 1).unwrap();
    fs::write(path(&c), task_list::encode_list(&list).unwrap()).unwrap();
    let mut w = open(&c);
    w.apply(
        &*f,
        f.context(false),
        ChatAction::AnswerTask(TaskAnswer {
            task: task.id,
            revision: task.revision,
            text: "CSV".into(),
            close: false,
            ..Default::default()
        }),
    )
    .unwrap();
    let turn = w.queue[0].key.turn.clone();
    drop(w);
    let mut w = open(&c);
    w.restore_jobs(&*f).unwrap();
    w.resume_answers(&*f).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert_eq!(w.queue[0].key.turn, turn);
    w.state(&turn, TurnState::Running, None).unwrap();
    w.state(&turn, TurnState::Completed, None).unwrap();
    drop(w);
    let mut w = open(&c);
    w.restore_jobs(&*f).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(
        w.journal
            .page(None)
            .unwrap()
            .records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::User { .. }))
            .count(),
        1
    );
}

#[test]
fn clear_survives_restart_and_preserves_search_and_pending_question() {
    let f = Fixture::new();
    let c = f.context(false);
    let answer = ask(&c, false);
    let mut w = open(&c);
    let message = |id: &str, text: &str| ChatAction::SendMessage {
        generation: 1,
        request: id.into(),
        images: vec![],
        text: text.into(),
        choice_revision: None,
    };
    w.apply(&*f, f.context(false), message("old", "private old goal"))
        .unwrap();
    assert_eq!(
        w.apply(&*f, f.context(true), message("early", "/clear"))
            .err()
            .as_deref(),
        Some("turn_busy")
    );
    let old = w.queue.pop_front().unwrap();
    w.state(&old.key.turn, TurnState::Cancelled, None).unwrap();
    drop(w);
    let mut w = open(&c);
    w.apply(&*f, f.context(true), message("remote", "/clear"))
        .unwrap();
    drop(w);
    let mut w = open(&c);
    w.apply(&*f, f.context(false), message("local", "/clear"))
        .unwrap();
    let page = w.journal.page(None).unwrap();
    assert_eq!(
        page.records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::NewConversation))
            .count(),
        1
    );
    assert!(
        matches!(w.journal.search("private old goal", None), Ok(ChatReply::Search { hits, .. }) if hits.len() == 1)
    );
    w.apply(&*f, f.context(true), answer).unwrap();
    drop(w);
    let mut w = open(&c);
    w.restore_jobs(&*f).unwrap();
    let mut job = w.queue.pop_front().unwrap();
    w.prepare(&*f, &mut job).unwrap();
    for value in ["Release", "When?", "Tomorrow"] {
        assert!(job.input.contains(value));
    }
    assert!(!job.extra.contains("private old goal"));
    assert!(job.resume.is_none());
}

/// Saves one waiting question per entry and returns the tasks.
fn questions(
    c: &Context,
    list: &mut task_list::TaskList,
    asks: &[serde_json::Value],
) -> Vec<ListTask> {
    let tasks = asks
        .iter()
        .map(|args| task_list::ask_owner(list, args, Default::default(), 1).unwrap())
        .collect();
    fs::write(path(c), task_list::encode_list(list).unwrap()).unwrap();
    tasks
}
fn reply(task: &ListTask, text: &str) -> ChatAction {
    ChatAction::AnswerTask(TaskAnswer {
        task: task.id,
        revision: task.revision,
        text: text.into(),
        close: false,
        ..Default::default()
    })
}
fn guides(job: &Job) -> usize {
    job.input
        .matches("Check the current state of the task")
        .count()
}

#[test]
fn a_custom_answer_reaches_the_turn_as_written_with_one_state_check() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut list = task_list::TaskList::new();
    let args = serde_json::json!({"context":"Export","question":"Format?","choices":["PDF","CSV"],"recommended":"CSV"});
    let task = questions(&c, &mut list, &[args]).remove(0);
    let mut w = open(&c);
    w.apply(&*f, f.context(false), reply(&task, "Both, PDF first"))
        .unwrap();
    let check = |w: &Writer| {
        assert_eq!(w.queue.len(), 1);
        let job = &w.queue[0];
        assert!(job.input.contains("My answer: Both, PDF first\n"));
        assert!(!job.input.contains("CSV"));
        assert_eq!(guides(job), 1);
        let ChatItem::User { text, .. } = w.journal.read(job.seq).unwrap().unwrap().item else {
            panic!("no message");
        };
        assert!(text.ends_with("My answer: Both, PDF first"));
    };
    check(&w);
    drop(w);
    let mut w = open(&c);
    for _ in 0..2 {
        w.restore_jobs(&*f).unwrap();
        check(&w);
    }
}

#[test]
fn a_replaced_question_refuses_the_old_answer_and_other_tasks_stay_open() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut list = task_list::TaskList::new();
    let ask = |question: &str| serde_json::json!({"context":question,"question":question,"choices":["A","B"]});
    let first = questions(&c, &mut list, &[ask("First?"), ask("Second?")]);
    let mut again = ask("First, narrowed?");
    again["task"] = first[0].id.into();
    let newer = questions(&c, &mut list, &[again]).remove(0);
    let mut w = open(&c);
    assert!(w
        .apply(&*f, f.context(false), reply(&first[0], "A"))
        .is_err());
    assert!(w.queue.is_empty());
    w.apply(&*f, f.context(false), reply(&newer, "B")).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert!(w.queue[0].input.contains("First, narrowed?"));
    let saved = task_list::load(&path(&c)).unwrap();
    assert!(saved.task(first[1].id).unwrap().pending());
    w.apply(&*f, f.context(false), reply(&first[1], "A"))
        .unwrap();
    assert_eq!(w.queue.len(), 2);
    assert!(w.queue[1].input.contains("Second?") && !w.queue[1].input.contains("First"));
    assert!(w.queue.iter().all(|job| guides(job) == 1));
}
#[test]
fn leaving_an_idle_task_starts_no_turn() {
    for (text, status, turns) in [
        ("Keep it for later", Status::Planned, 0),
        ("Cancel it", Status::Canceled, 0),
        ("Continue it now", Status::InProgress, 1),
    ] {
        let f = Fixture::new();
        let c = f.context(false);
        let mut list = task_list::TaskList::new();
        task_list::create(&mut list, "Export", "", 1).unwrap();
        task_list::ask_idle(&mut list, 1, 1, "How should it go on?", 2).unwrap();
        fs::write(path(&c), task_list::encode_list(&list).unwrap()).unwrap();
        let mut w = open(&c);
        let answer = TaskAnswer {
            task: 1,
            revision: 2,
            text: text.into(),
            ..Default::default()
        };
        w.apply(&*f, f.context(false), ChatAction::AnswerTask(answer))
            .unwrap();
        assert_eq!(w.queue.len(), turns, "{text}");
        assert_eq!(task_list::load(&path(&c)).unwrap().tasks[0].status, status);
    }
}

#[test]
fn grouped_answers_from_two_devices_commit_once_across_restart() {
    use serde_json::json;
    let f = Fixture::new();
    let c = f.context(false);
    let args = json!({"context":"Export","question":"Settings?","questions":[
        {"id":"format","question":"Which?","choices":["PDF","CSV"],"multiple":true,"recommended":"PDF"},
        {"id":"name","question":"File name?","allowText":true}
    ]});
    let valid = tyller_control_protocol::bot::validate_task("ask_owner", args).unwrap();
    let task = questions(&c, &mut task_list::TaskList::new(), &[valid]).remove(0);
    let action = |part| {
        let request: ChatRequest = serde_json::from_value(json!({
            "spaceId":c.space.id,"activationEpoch":c.activation,
            "action":{"kind":"answerTask","task":task.id,"revision":task.revision,"text":"","close":false,"part":part}
        })).unwrap();
        super::super::super::validate(&request).unwrap();
        request.action
    };
    let a = || action(json!({"id":"format","revision":2,"selected":["CSV","PDF"]}));
    let b = || action(json!({"id":"name","revision":2,"selected":[],"text":"Ledger"}));
    let mut w = open(&c);
    f.revoked.store(true, SeqCst);
    assert!(w.apply(&*f, f.context(true), a()).is_err());
    f.revoked.store(false, SeqCst);
    let (reply, started) = w.apply(&*f, f.context(true), a()).unwrap();
    assert!(matches!(reply, ChatReply::Changed { .. }) && !started);
    assert!(w.queue.is_empty());
    assert_eq!(status(&c, task.id), Status::NeedsYou);
    drop(w);
    let mut w = open(&c);
    w.resume_answers(&*f).unwrap();
    assert!(w.queue.is_empty());
    assert!(w.apply(&*f, f.context(false), a()).is_err());
    let (reply, _) = w.apply(&*f, f.context(false), b()).unwrap();
    assert!(matches!(reply,ChatReply::Accepted{request,..} if request == "answer/1/2"));
    assert!(w.apply(&*f, f.context(true), b()).is_err());
    assert_eq!(status(&c, task.id), Status::InProgress);
    assert_eq!(w.queue.len(), 1);
    let turn = w.queue[0].key.turn.clone();
    drop(w);
    let mut w = open(&c);
    for _ in 0..2 {
        w.restore_jobs(&*f).unwrap();
        w.resume_answers(&*f).unwrap();
        assert_eq!(w.queue.len(), 1);
        let job = &w.queue[0];
        assert_eq!(job.key.turn, turn);
        let saved = w.journal.read(job.seq).unwrap().unwrap();
        assert_eq!(saved.request.as_deref(), Some("answer/1/2"));
        assert_eq!(saved.source, "desktop");
        assert_eq!(saved.turn.as_ref(), Some(&turn));
        let ChatItem::User { text, .. } = saved.item else {
            panic!()
        };
        assert_eq!(
            text,
            r#"Task #1 ("Export")
Question: "Settings?"
My answer: [format] "Which?" ["CSV", "PDF"]
[name] "File name?" "Ledger""#
        );
        assert!(job.input.starts_with(&text));
        assert_eq!(
            w.journal
                .page(None)
                .unwrap()
                .records
                .iter()
                .filter(|r| matches!(r.item, ChatItem::User { .. }))
                .count(),
            1
        );
        for word in ["CSV", "PDF", "Ledger"] {
            assert_eq!(job.input.matches(word).count(), 1);
        }
        assert_eq!(guides(job), 1);
    }
}

#[test]
fn grouped_dispatch_serializes_competing_rows_and_duplicate_clicks_in_full_and_limited() {
    use serde_json::json;
    use std::sync::Barrier;
    for full in [false, true] {
        let f = Fixture::new();
        let c = f.context(false);
        let args = json!({"context":"Export","question":"Settings?","questions":[
            {"id":"name","question":"File name?","allowText":true},
            {"id":"folder","question":"Directory?","allowText":true}
        ]});
        questions(&c, &mut task_list::TaskList::new(), &[args]);
        let mut writer = open(&c);
        // Hold the queue as if a previous turn were still running. No external engine.
        writer.scheduled = 1;
        *f.slot.lock().unwrap() = Some(writer);
        let send = |remote, id: &str, text: &str| {
            let action = serde_json::from_value(json!({
                "kind":"answerTask","task":1,"revision":2,"text":"","close":false,
                "part":{"id":id,"revision":2,"selected":[],"text":text}
            }))
            .unwrap();
            dispatch_slot(f.slot.clone(), f.clone(), f.context(remote), action)
        };
        let before = fs::read(path(&c)).unwrap();
        if full {
            fs::write(f.dir.path().join("full"), "").unwrap();
            assert!(matches!(send(true,"name","Blocked"),Err(e) if e=="terminal_input_required"));
            fs::write(f.dir.path().join("terminal"), "").unwrap();
        }
        assert!(
            matches!(send(true,"name","Bearer syntheticFixture123"),Err(e) if e=="memory_secret")
        );
        assert_eq!(fs::read(path(&c)).unwrap(), before);
        let gate = Barrier::new(3);
        let replies = std::thread::scope(|scope| {
            let mut jobs = Vec::new();
            for (remote, id, text) in [
                (true, "name", "First"),
                (false, "name", "Second"),
                (true, "folder", "Reports"),
            ] {
                let gate = &gate;
                let send = &send;
                jobs.push(scope.spawn(move || {
                    gate.wait();
                    send(remote, id, text)
                }));
            }
            jobs.into_iter()
                .map(|j| j.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            replies
                .iter()
                .filter(|r| matches!(r, Ok(ChatReply::Changed { .. })))
                .count(),
            1
        );
        assert_eq!(
            replies
                .iter()
                .filter(|r| matches!(r, Ok(ChatReply::Accepted { .. })))
                .count(),
            1
        );
        assert_eq!(replies.iter().filter(|r| r.is_err()).count(), 1);
        let slot = f.slot.lock().unwrap();
        let w = slot.as_ref().unwrap();
        assert_eq!(w.queue.len(), 1);
        let text = &w.queue[0].input;
        assert_ne!(text.contains("First"), text.contains("Second"));
        assert!(text.contains("Reports"));
        assert_eq!(f.starts.load(SeqCst), 0);
    }
}

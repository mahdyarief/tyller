use super::*;

#[test]
fn space_chats_wait_and_late_worker_follow_one_synced_handoff() {
    let (_d, c, mut w, h) = setup(false);
    let mut list = board(&c);
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("handoff", false))).unwrap();
    let (ChatReply::Located { chat_id }, _) = w
        .route(None, &*h, c.clone(), ChatAction::CreateChat { revision: 0 })
        .unwrap()
    else {
        panic!()
    };
    let revision = w
        .journal
        .routes()
        .unwrap()
        .list("base", None, &[])
        .unwrap()
        .revision;
    let transfer = || ChatAction::HandoffChat {
        revision,
        target: chat_id.clone(),
    };
    w.route(None, &*h, c.clone(), transfer()).unwrap();
    drop(w);
    update(&c, &mut list, 598000);
    let mut w = open(&c);
    assert!(w.route(None, &*h, c.clone(), transfer()).is_err());
    report(&mut w, "late", Some(1));
    assert!(w.collect_waits(&*h, 601).unwrap());
    drop(w);
    let mut w = open(&c);
    assert!(!w.collect_waits(&*h, 602).unwrap());
    let runs = |chat| {
        w.journal
            .page_in(None, chat)
            .unwrap()
            .records
            .into_iter()
            .filter_map(|r| match r.item {
                ChatItem::Worker {
                    run, task: Some(_), ..
                } => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(runs("base").is_empty());
    assert_eq!(runs(&chat_id), ["late", "wait/handoff"]);
    assert_eq!(h.starts.load(SeqCst), 0);
}

#[test]
fn simultaneous_worker_reports_are_grouped_by_destination_across_restart() {
    let (_d, c, mut w, h) = setup(true);
    let (ChatReply::Located { chat_id }, _) = w
        .route(None, &*h, c.clone(), ChatAction::CreateChat { revision: 0 })
        .unwrap()
    else {
        panic!()
    };
    let (_, changed) = w
        .route(
            Some(chat_id.clone()),
            &*h,
            c.clone(),
            ChatAction::SendMessage {
                generation: 1,
                choice_revision: None,
                images: vec![],
                request: "setup".into(),
                text: "Own this task".into(),
            },
        )
        .unwrap();
    assert!(changed);
    let job = w.queue.pop_front().unwrap();
    let user = w.journal.read(job.seq).unwrap().unwrap();
    journal::restart::tracked(&mut *w.journal, user, 6).unwrap();
    w.state(&job.key.turn, TurnState::Cancelled, None).unwrap();
    task(&h, 1, 0);
    h.tasks
        .lock()
        .unwrap()
        .push(json!({"id":6,"revision":1,"personRevision":0,"title":"Test","status":"planned"}));
    report(&mut w, "one", Some(5));
    report(&mut w, "two", Some(6));
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert!(w.queue[0].input.contains("1 worker update"));
    let first = w
        .journal
        .routes()
        .unwrap()
        .turn(&w.queue[0].key.turn)
        .to_owned();
    assert_eq!(w.wake.deferred.len(), 1);
    drop(run(w, &h));
    let mut w = open(&c);
    w.reconcile(&*h, true).unwrap();
    if !w.queue.is_empty() {
        let second = w
            .journal
            .routes()
            .unwrap()
            .turn(&w.queue[0].key.turn)
            .to_owned();
        assert_ne!(first, second);
        w = run(w, &h);
    }
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue.is_empty());
    assert!(w.wake.deferred.is_empty());
    assert_eq!(h.starts.load(SeqCst), 2);
    for chat in ["base", &chat_id] {
        let page = w.journal.page_in(None, chat).unwrap();
        assert_eq!(
            page.records
                .iter()
                .filter(|r| r.source == "automatic" && matches!(r.item, ChatItem::User { .. }))
                .count(),
            1
        );
    }
}

#[test]
fn accepts_wait_actions_in_chat_and_private_bridge() {
    let ask = json!({"task":5,"revision":1,"due":600,"trigger":"taskChanged","request":"abc"});
    let mut action = ask.clone();
    action["kind"] = json!("waitTask");
    let parsed = serde_json::from_value::<ChatAction>(action);
    assert!(parsed.is_ok(), "{parsed:?}");
    assert!(tyller_control_protocol::bot::validate_task("task_wait", ask).is_ok());
}

#[test]
fn same_pull_two_chats_keep_distinct_waits_and_passive_results_after_restart() {
    use crate::modules::github::{GithubCheckState, GithubState};
    let (_d, c, mut w, h) = setup(false);
    let mut list = board(&c);
    task_list::person_create(&mut list, "Verify", "", 1).unwrap();
    list.tasks[1].links = vec!["#12".into()];
    save(&c, &list);
    let (ChatReply::Located { chat_id }, _) = w
        .route(None, &*h, c.clone(), ChatAction::CreateChat { revision: 0 })
        .unwrap()
    else {
        panic!()
    };
    w.route(
        Some(chat_id.clone()),
        &*h,
        c.clone(),
        ChatAction::SendMessage {
            generation: 1,
            choice_revision: None,
            images: vec![],
            request: "own".into(),
            text: "Verify".into(),
        },
    )
    .unwrap();
    let job = w.queue.pop_front().unwrap();
    let user = w.journal.read(job.seq).unwrap().unwrap();
    journal::restart::tracked(&mut *w.journal, user, 2).unwrap();
    w.state(&job.key.turn, TurnState::Cancelled, None).unwrap();
    let due = now() + 86400;
    for (task, chat, wrong) in [(1, "base", chat_id.as_str()), (2, chat_id.as_str(), "base")] {
        let action = || {
            ChatAction::WaitTask(WaitTask {
                task,
                due,
                ..ask(&format!("job{task}"), true)
            })
        };
        assert!(w
            .route(Some(wrong.into()), &*h, c.clone(), action())
            .is_err());
        w.route(Some(chat.into()), &*h, c.clone(), action())
            .unwrap();
    }
    drop(w);
    let mut w = open(&c);
    assert_eq!(w.wake.waits.status().len(), 2);
    for _ in 0..2 {
        let ticket = w.claim_wait(&*h, due + 1).unwrap().unwrap();
        let ask = ticket.ask.clone();
        let seen = pr::Seen {
            number: 12,
            head: "123abcd".into(),
            state: GithubState::Open,
            checks: Some(GithubCheckState::Passed),
        };
        w.accept_wait(&*h, ticket, due + 2, |w, c| {
            w.note_pull(&*h, c, ask, seen, due + 2)?;
            Ok(true)
        })
        .unwrap();
    }
    drop(w);
    let mut w = open(&c);
    assert!(w.claim_wait(&*h, due + 3).unwrap().is_none());
    assert!(w.wake.waits.status().iter().all(|x| x.state == Checked));
    assert_eq!(w.wake.pulls.status().len(), 2);
    for (id, chat) in [(1, "base"), (2, chat_id.as_str())] {
        let events: Vec<_> = w
            .journal
            .page_in(None, chat)
            .unwrap()
            .records
            .into_iter()
            .filter_map(|r| match r.item {
                ChatItem::Worker {
                    task: Some(task),
                    summary,
                    ..
                } if summary.contains("Pull request #12") => Some(task),
                _ => None,
            })
            .collect();
        assert_eq!(events, [id.to_string()]);
    }
    assert_eq!(h.starts.load(SeqCst), 0);
}

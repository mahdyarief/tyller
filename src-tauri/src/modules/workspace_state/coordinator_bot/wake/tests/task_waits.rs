use super::*;

#[test]
fn accepts_wait_actions_in_chat_and_private_bridge() {
    let ask = json!({"task":5,"revision":1,"due":600,"trigger":"taskChanged","request":"abc"});
    let mut action = ask.clone();
    action["kind"] = json!("waitTask");
    let parsed = serde_json::from_value::<ChatAction>(action);
    assert!(parsed.is_ok(), "{parsed:?}");
    assert!(tyller_control_protocol::bot::validate_task("task_wait", ask).is_ok());
}

use crate::modules::workspace_state::task_list::{self, TaskList};
use WaitState::*;

const DUE: u64 = 600;

fn save(c: &Context, list: &TaskList) {
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    std::fs::write(path, task_list::encode_list(list).unwrap()).unwrap();
}

fn board(c: &Context) -> TaskList {
    let mut list = TaskList::new();
    task_list::person_create(&mut list, "Verify", "", 1).unwrap();
    list.tasks[0].links = vec!["#12".into(), "#13".into()];
    save(c, &list);
    list
}

fn update(c: &Context, list: &mut TaskList, at: u64) {
    let change = task_list::Change {
        note: Some("Updated".into()),
        ..Default::default()
    };
    task_list::person_update(list, 1, 1, change, at).unwrap();
    save(c, list);
}

fn ask(id: &str, pull: bool) -> WaitTask {
    WaitTask {
        request: id.into(),
        task: 1,
        revision: 1,
        due: DUE,
        trigger: if pull {
            WaitTrigger::Pull
        } else {
            WaitTrigger::TaskChanged
        },
        link: pull.then(|| "#12".into()),
    }
}

fn cancel(id: &str) -> ChatAction {
    ChatAction::CancelWait(CancelWait {
        request: id.into(),
        task: 1,
    })
}

fn edit(w: &mut Writer, h: &Fake, c: &Context, action: ChatAction) -> Result<bool, String> {
    w.edit_wait(h, c, action, 1, Default::default(), |s, w| s.save(w))
}

fn receipts(w: &Writer) -> Vec<String> {
    w.since(0)
        .unwrap()
        .into_iter()
        .filter_map(|r| match r.item {
            ChatItem::Worker { run, task, summary } if run.starts_with("wait/") => {
                assert_eq!(task.as_deref(), Some("1"));
                assert_eq!(r.source, "bot");
                Some(summary)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn deadline_and_edits_converge_across_reopen_including_exact_tie() {
    for (at, expected) in [(599000, Event), (600000, Event), (600001, Elapsed)] {
        let (_dir, c, mut w, h) = setup(false);
        let mut list = board(&c);
        let action = || ChatAction::WaitTask(ask("edit", false));
        assert!(edit(&mut w, &h, &c, action()).unwrap());
        assert!(!edit(&mut w, &h, &c, action()).unwrap());
        assert!(!w.collect_waits(&*h, 599).unwrap());
        drop(w);
        update(&c, &mut list, at);
        let mut w = open(&c);
        assert!(w.collect_waits(&*h, 601).unwrap());
        assert_eq!(w.wake.waits.status()[0].state, expected);
        assert!(!w.collect_waits(&*h, 602).unwrap());
        drop(w);
        let mut w = open(&c);
        assert!(!w.collect_waits(&*h, 603).unwrap());
        assert_eq!(receipts(&w).len(), 1);
        assert!(w.queue.is_empty() && w.wake.spent.is_empty());
        assert_eq!(h.starts.load(SeqCst), 0);
    }
}

#[test]
fn restored_receipt_delivers_once_on_either_side_of_journal_append() {
    for delivered in [false, true] {
        let (_dir, c, mut w, h) = setup(false);
        board(&c);
        edit(&mut w, &h, &c, ChatAction::WaitTask(ask("once", false))).unwrap();
        let path = saved_path(&c);
        let mut state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let entry = &mut state["taskWaits"][0];
        entry["pending"] = json!(0);
        entry["status"]["state"] = json!("elapsed");
        entry["status"]["next"] = json!(null);
        entry["status"]["at"] = json!(DUE);
        if delivered {
            w.collect_waits(&*h, DUE).unwrap();
        }
        drop(w);
        std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let mut w = open(&c);
        assert!(w.collect_waits(&*h, DUE + 1).unwrap());
        assert!(!w.collect_waits(&*h, DUE + 2).unwrap());
        assert_eq!(receipts(&w).len(), 1);
    }
}

#[test]
fn cancellation_during_read_survives_restart_and_keeps_another_wait_and_reminder() {
    let (_dir, c, mut w, h) = setup(false);
    board(&c);
    *h.tasks.lock().unwrap() = vec![json!({"id":1,"revision":1})];
    w.set_reminder(
        &*h,
        &c,
        Reminding {
            task: 1,
            revision: 1,
            due: 700,
            reason: "Ask Ada".into(),
        },
        1,
    )
    .unwrap();
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("watch", true))).unwrap();
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("edit", false))).unwrap();
    assert!(w.claim_wait(&*h, DUE - 1).unwrap().is_none());
    let ticket = w.claim_wait(&*h, DUE).unwrap().unwrap();
    assert!(w.claim_wait(&*h, DUE).unwrap().is_none());
    assert!(edit(&mut w, &h, &c, cancel("watch")).unwrap());
    assert!(!w
        .accept_wait(&*h, ticket, DUE, |_, _| panic!("cancelled"))
        .unwrap());
    drop(w);
    let mut w = open(&c);
    assert!(!edit(&mut w, &h, &c, cancel("watch")).unwrap());
    assert!(!edit(&mut w, &h, &c, ChatAction::WaitTask(ask("watch", true))).unwrap());
    assert!(w.collect_waits(&*h, DUE).unwrap());
    assert_eq!(
        w.wake
            .waits
            .status()
            .iter()
            .map(|r| r.state)
            .collect::<Vec<_>>(),
        [Cancelled, Elapsed]
    );
    assert_eq!(w.wake.reminders.status()[0].reason, "Ask Ada");
    assert_eq!(receipts(&w).len(), 1);
}

#[test]
fn stale_revision_revoked_device_replaced_activation_or_link_cannot_accept_read() {
    for reason in ["revision", "link", "device", "activation", "other_space"] {
        let (_dir, c, mut w, h) = setup(false);
        let mut list = board(&c);
        let phone = Principal::Device("test".into(), 1).context(&w);
        edit(&mut w, &h, &phone, ChatAction::WaitTask(ask("watch", true))).unwrap();
        let ticket = w.claim_wait(&*h, DUE).unwrap().unwrap();
        match reason {
            "revision" => update(&c, &mut list, DUE * 1000),
            "link" => {
                list.tasks[0].links.remove(0);
                save(&c, &list);
            }
            "device" => h.revoked.store(true, SeqCst),
            "activation" => w.change.activation_epoch += 1,
            _ => w.space.id.push('x'),
        }
        w.accept_wait(&*h, ticket, DUE, |_, _| panic!("late {reason}"))
            .unwrap();
        assert!(receipts(&w).is_empty());
        assert!(w.wake.pulls.status().is_empty());
    }
}

#[test]
fn an_interrupted_read_gets_one_recovery_then_persisted_backoff_and_one_failure() {
    let (_dir, c, mut w, h) = setup(false);
    board(&c);
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("watch", true))).unwrap();
    let interrupted = w.claim_wait(&*h, DUE).unwrap().unwrap();
    drop(w);
    let mut w = open(&c);
    let retry = w.claim_wait(&*h, DUE + 1).unwrap().unwrap();
    assert!(!w
        .accept_wait(&*h, interrupted, DUE + 1, |_, _| panic!())
        .unwrap());
    w.accept_wait(&*h, retry, DUE + 2, |_, _| Ok(false))
        .unwrap();
    assert_eq!(w.wake.waits.due(), Some(DUE + 302));
    drop(w);
    let mut w = open(&c);
    assert!(w.claim_wait(&*h, DUE + 301).unwrap().is_none());
    let ticket = w.claim_wait(&*h, DUE + 302).unwrap().unwrap();
    w.accept_wait(&*h, ticket, DUE + 302, |_, _| {
        Err("github_unavailable".into())
    })
    .unwrap();
    drop(w);
    let mut w = open(&c);
    assert!(w.claim_wait(&*h, DUE + 303).unwrap().is_none());
    assert_eq!(w.wake.waits.status()[0].attempts, 3);
    assert_eq!(w.wake.waits.status()[0].state, Failed);
    assert_eq!(receipts(&w).len(), 1);
    assert_eq!(h.starts.load(SeqCst), 0);
}

#[test]
fn overdue_read_records_real_pull_status_without_a_turn() {
    use crate::modules::github::{GithubCheckState, GithubState};
    let (_dir, c, mut w, h) = setup(false);
    board(&c);
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("watch", true))).unwrap();
    drop(w);
    let mut w = open(&c);
    let ticket = w.claim_wait(&*h, DUE + 1).unwrap().unwrap();
    w.accept_wait(&*h, ticket, DUE + 1, |_, _| Ok(false))
        .unwrap();
    assert_eq!(w.wake.waits.due(), Some(DUE + 61));
    let ticket = w.claim_wait(&*h, DUE + 61).unwrap().unwrap();
    let ask = ticket.ask.clone();
    let seen = pr::Seen {
        number: 12,
        head: "123abcd".into(),
        state: GithubState::Open,
        checks: Some(GithubCheckState::Failed),
    };
    w.accept_wait(&*h, ticket, DUE + 62, |w, c| {
        w.note_pull(&*h, c, ask, seen, DUE + 62)?;
        Ok(true)
    })
    .unwrap();
    drop(w);
    let mut w = open(&c);
    assert_eq!(w.wake.waits.status()[0].state, Checked);
    assert_eq!(w.wake.pulls.status()[0].at, DUE + 62);
    assert!(w.claim_wait(&*h, DUE + 63).unwrap().is_none());
    assert_eq!(w.since(0).unwrap().len(), 1);
    assert_eq!(h.starts.load(SeqCst), 0);
}

#[test]
fn admission_is_bounded_and_private() {
    let (_dir, c, mut w, h) = setup(false);
    board(&c);
    let action = ChatAction::WaitTask(ask("edit", false));
    assert!(!permitted(
        &OrchestrationGrant {
            view: true,
            ..Default::default()
        },
        &action
    ));
    assert!(!space_allows(None, &action));
    assert!(!permitted(
        &OrchestrationGrant {
            view: true,
            ..Default::default()
        },
        &cancel("edit")
    ));
    assert_eq!(edit(&mut w, &h, &c, cancel("edit")), Err(STALE.into()));
    edit(&mut w, &h, &c, action).unwrap();
    assert_eq!(
        edit(&mut w, &h, &c, ChatAction::WaitTask(ask("edit", true))),
        Err("request_conflict".into())
    );
    let mut bad = ask("no", true);
    bad.link = Some("#14".into());
    assert_eq!(
        edit(&mut w, &h, &c, ChatAction::WaitTask(bad)),
        Err(STALE.into())
    );
    for n in 1..50 {
        edit(
            &mut w,
            &h,
            &c,
            ChatAction::WaitTask(ask(&n.to_string(), false)),
        )
        .unwrap();
    }
    assert_eq!(
        edit(&mut w, &h, &c, ChatAction::WaitTask(ask("full", false))),
        Err("too_many_waits".into())
    );
    let status = serde_json::to_value(w.wake.status(&*h, &c, w.selection.engine)).unwrap();
    assert_eq!(status["waits"][0]["trigger"], "taskChanged");
    assert_eq!(status["canWait"], true);
    assert!(!status.to_string().contains("Desktop"));
}

#[test]
fn dispatch_registers_event_and_returns_the_outcome_in_a_fresh_snapshot() {
    let (_dir, c, w, h) = setup(false);
    let mut list = board(&c);
    let slot = Arc::new(Mutex::new(Some(w)));
    let mut wait = ask("from_ui", false);
    wait.due = now() + 86400;
    let invoke = |action| dispatch_slot(slot.clone(), h.clone(), c.clone(), action).unwrap();
    assert!(matches!(
        invoke(ChatAction::WaitTask(wait)),
        ChatReply::Changed { .. }
    ));
    update(&c, &mut list, now() * 1000);
    scheduler::process(&c.space.id).unwrap();
    let ChatReply::Snapshot {
        wake: Some(wake), ..
    } = invoke(ChatAction::Snapshot {})
    else {
        panic!()
    };
    let status = &wake.waits.unwrap()[0];
    assert_eq!((status.state, status.ask.task), (Event, 1));
    let guard = slot.lock().unwrap();
    let w = guard.as_ref().unwrap();
    assert_eq!(receipts(w).len(), 1);
    assert!(w.queue.is_empty() && w.wake.spent.is_empty());
    assert_eq!(h.starts.load(SeqCst), 0);
}

#[test]
fn first_edit_survives_a_later_change_and_an_overdue_restart() {
    let (_dir, c, mut w, h) = setup(false);
    let mut list = board(&c);
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("edit", false))).unwrap();
    update(&c, &mut list, 599000);
    let later = task_list::Change {
        note: Some("Another edit".into()),
        ..Default::default()
    };
    task_list::person_update(&mut list, 1, 2, later, 601000).unwrap();
    save(&c, &list);
    drop(w);
    let mut w = open(&c);
    w.collect_waits(&*h, DUE + 2).unwrap();
    assert_eq!(w.wake.waits.status()[0].state, Event);
    assert_eq!(receipts(&w).len(), 1);
}

#[test]
fn revoked_wait_and_reset_activation_never_deliver_in_the_new_context() {
    let (_dir, mut c, mut w, h) = setup(false);
    let mut list = board(&c);
    let phone = Principal::Device("test".into(), 1).context(&w);
    edit(
        &mut w,
        &h,
        &phone,
        ChatAction::WaitTask(ask("phone", false)),
    )
    .unwrap();
    edit(&mut w, &h, &c, ChatAction::WaitTask(ask("desktop", true))).unwrap();
    h.revoked.store(true, SeqCst);
    assert!(w.collect_waits(&*h, DUE - 2).unwrap());
    assert_eq!(w.wake.waits.status()[0].state, Cancelled);
    drop(w);
    c.activation += 1;
    update(&c, &mut list, DUE * 1000);
    let mut w = open(&c);
    assert!(w.wake.waits.status().is_empty());
    assert!(!w.collect_waits(&*h, DUE + 1).unwrap());
    assert!(w.claim_wait(&*h, DUE + 1).unwrap().is_none());
    assert!(receipts(&w).is_empty());
}

#[test]
fn old_wake_file_and_wrong_scope_never_invent_a_wait() {
    let (_dir, c, mut w, h) = setup(true);
    board(&c);
    let path = saved_path(&c);
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("taskWaits");
    std::fs::write(path, serde_json::to_vec(&old).unwrap()).unwrap();
    drop(w);
    w = open(&c);
    assert!(w.wake.waits.status().is_empty());
    let (_dir2, other, _, _) = setup(false);
    board(&other);
    assert_eq!(
        edit(&mut w, &h, &other, ChatAction::WaitTask(ask("same", true))),
        Err(STALE.into())
    );
    assert!(w.wake.waits.status().is_empty());
    assert!(w.wake.owner.is_some());
}

#[test]
fn short_pull_reference_cannot_move_to_another_repository_after_restart() {
    let (_dir, c, mut w, h) = setup(false);
    board(&c);
    let origin = waits::Origin {
        via_mcp: true,
        repository: Some("remote-a".into()),
    };
    let action = ChatAction::WaitTask(ask("check", true));
    w.edit_wait(&*h, &c, action, 1, origin, |s, w| s.save(w))
        .unwrap();
    drop(w);
    let mut w = open(&c);
    let ticket = w.claim_wait(&*h, DUE).unwrap().unwrap();
    assert!(ticket.verify("remote-a").is_ok());
    let changed = ticket.verify("remote-b");
    assert_eq!(changed, Err(STALE.into()));
    w.accept_wait(&*h, ticket, DUE, |_, _| changed.map(|_| true))
        .unwrap();
    assert_eq!(w.wake.waits.status()[0].state, Cancelled);
    assert!(w.wake.pulls.status().is_empty());
    assert!(receipts(&w).is_empty());
}

#[test]
fn silent_revision_before_a_later_note_survives_restarting_between_edits() {
    for rename in [true, false] {
        for (at, expected) in [(599990, Event), (600000, Event), (600001, Elapsed)] {
            let (_dir, c, mut w, h) = setup(false);
            let mut list = board(&c);
            list.tasks[0].note = "Initial".into();
            save(&c, &list);
            assert!(edit(&mut w, &h, &c, ChatAction::WaitTask(ask("silent", false))).unwrap());
            let history = list.tasks[0].history.clone();
            let change = task_list::Change {
                title: rename.then(|| "Renamed".into()),
                note: (!rename).then(String::new),
                ..Default::default()
            };
            assert!(
                task_list::agent_update(&mut list, 1, 1, change, Default::default(), at)
                    .unwrap()
                    .changed
            );
            assert_eq!(list.tasks[0].history, history);
            save(&c, &list);
            drop(w);
            drop(list);
            let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
            let mut list = task_list::peek(&path).unwrap();
            let mut w = open(&c);
            let change = task_list::Change {
                note: Some("Later".into()),
                ..Default::default()
            };
            task_list::person_update(&mut list, 1, 2, change, 600140).unwrap();
            save(&c, &list);
            assert!(w.collect_waits(&*h, 601).unwrap());
            assert_eq!(w.wake.waits.status()[0].state, expected);
            drop(w);
            let mut w = open(&c);
            assert!(!w.collect_waits(&*h, 602).unwrap());
            assert_eq!(receipts(&w).len(), 1);
            assert_eq!(h.starts.load(SeqCst), 0);
        }
    }
}

#[test]
fn deadlines_use_only_later_revisions_and_retain_legacy_history() {
    let (_dir, c, _w, _h) = setup(false);
    let mut list = board(&c);
    let activity = list.tasks[0].activity();
    for revision in 1..=90 {
        let change = task_list::Change {
            note: Some(format!("Edit {revision}")),
            ..Default::default()
        };
        task_list::person_update(&mut list, 1, revision, change, 1000 + revision).unwrap();
    }
    let task = &list.tasks[0];
    assert!(task.changed_by(88, activity, 1088));
    assert!(!task.changed_by(89, activity, 1088));
    let mut saved = serde_json::to_value(task).unwrap();
    let times = saved
        .as_object_mut()
        .unwrap()
        .remove("priorUpdates")
        .unwrap();
    assert_eq!(times.as_array().unwrap().len(), 80);
    let legacy: task_list::Task = serde_json::from_value(saved).unwrap();
    assert!(legacy.changed_by(88, activity, 1088));
    assert!(!legacy.changed_by(88, activity, 1000));
}

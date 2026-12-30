use super::*;
use crate::modules::workspace_state::task_list::{self, TaskList};
use std::sync::Barrier;

const DUE: u64 = 600;

fn armed(c: &Context, mut w: Writer, h: Arc<Fake>) -> Reader {
    let mut list = TaskList::new();
    task_list::person_create(&mut list, "Verify", "", 1).unwrap();
    list.tasks[0].links = vec![LINK.into(), "#12".into()];
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    std::fs::write(path, task_list::encode_list(&list).unwrap()).unwrap();
    let args =
        json!({"task":1,"revision":1,"request":"one","trigger":"pull","link":"#12","due":DUE});
    let action = || {
        let mut body =
            tyller_control_protocol::bot::validate_task("task_wait", args.clone()).unwrap();
        body["kind"] = json!("waitTask");
        serde_json::from_value(body).unwrap()
    };
    let origin = waits::Origin {
        via_mcp: false,
        repository: Some("same".into()),
    };
    for expected in [true, false] {
        assert_eq!(
            w.edit_wait(&*h, c, action(), 1, origin.clone(), |s, w| s.save(w))
                .unwrap(),
            expected
        );
        drop(w);
        w = open(c);
    }
    reader(w, h)
}

fn batch(c: &Context) -> Request {
    Request {
        scope: checks::Scope {
            workspace: c.workspace.clone(),
            root: c.space.root.clone(),
            space: c.space.id.clone(),
            activation: c.activation,
        },
        revision: 1,
        task: 1,
        links: vec![LINK.into(), "#12".into()],
    }
}

#[test]
fn overdue_timer_refresh_and_done_share_one_read_and_emit_one_observation() {
    let (_dir, c, w, h) = setup(false);
    let mut app = armed(&c, w, h);
    app.source.blocked = Some(Barrier::new(2));
    let ticket = app
        .slot
        .lock()
        .unwrap()
        .claim_wait(&*app.host, DUE + 1)
        .unwrap()
        .unwrap();
    let input = batch(&c);
    let read = std::thread::scope(|s| {
        let timer = s.spawn(|| ticket.read(&app, || Ok("same".into())));
        let done = s.spawn(|| checks::tests::read(&app.source, input.clone(), None).unwrap());
        let refresh = s.spawn(|| {
            pr::refresh(
                &app,
                c.clone(),
                PullAsk {
                    task: 1,
                    link: LINK.into(),
                },
            )
        });
        let start = Instant::now();
        let reading_together =
            || checks::tests::joined(&input.scope, 12, 3) && app.source.reads.load(SeqCst) == 1;
        while !reading_together() && start.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        // Probe from outside the three callers, after they have entered the
        // shared read and before releasing its source. Always free the barrier
        // before an assertion can unwind the scoped threads.
        let shared = reading_together();
        let writer_free = app.slot.try_lock().is_ok();
        app.source.blocked.as_ref().unwrap().wait();
        assert!(shared);
        assert!(writer_free, "writer locked during the shared read");
        let batch = done.join().unwrap();
        assert!(batch.current() && batch.permit().unwrap_err().contains("still open"));
        refresh.join().unwrap().unwrap();
        timer.join().unwrap()
    });
    {
        let mut w = app.slot.lock().unwrap();
        assert!(ticket
            .receive(&app, &*app.host, &mut w, read, DUE + 1)
            .unwrap());
        assert_eq!(lines(&w).len(), 1);
        assert_eq!(w.wake.pulls.status().len(), 1);
        assert!(w.queue.is_empty() && w.wake.spent.is_empty());
    }
    assert_eq!(app.source.reads.load(SeqCst), 1);
    assert_eq!(app.host.starts.load(SeqCst), 0);
    drop(app);
    let w = open(&c);
    assert!(w.wake.waits.due().is_none());
    assert_eq!(w.wake.waits.status()[0].state, WaitState::Checked);
}

#[test]
fn cold_done_without_a_writer_saves_only_current_scope_and_preserves_the_wait() {
    let (_dir, c, w, h) = setup(false);
    let app = armed(&c, w, h.clone());
    drop(app);
    let fake = checks::tests::Fake::default();
    let read = || checks::tests::read(&fake, batch(&c), None).unwrap();
    let old = read();
    *fake.head.lock().unwrap() = "b".repeat(40);
    let latest = read();
    latest.publish_to(&*h).unwrap();
    assert!(old.publish_to(&*h).is_err());
    assert!(SPACES
        .lock()
        .unwrap()
        .remove(&c.space.id)
        .unwrap()
        .lock()
        .unwrap()
        .is_none());
    let w = open(&c);
    assert_eq!(w.wake.waits.due(), Some(DUE));
    assert!(lines(&w).is_empty() && w.queue.is_empty());
    assert_eq!(w.wake.pulls.status()[0].head, "b".repeat(40));
    let mut snapshot = w.wake.status(&*h, &c, w.selection.engine);
    super::super::super::super::checks::restrict(
        Some("github.com/other/r"),
        snapshot.pull_reads.as_mut(),
        snapshot.pulls.as_mut(),
    );
    assert!(snapshot.pulls.unwrap().is_empty() && snapshot.pull_reads.unwrap().is_empty());
}

#[test]
fn cancelled_or_offline_ticket_cannot_create_a_success() {
    for cancel in [false, true] {
        let (_dir, c, w, h) = setup(false);
        let app = armed(&c, w, h.clone());
        if !cancel {
            app.source.states.lock().unwrap().clear();
        }
        let ticket = app
            .slot
            .lock()
            .unwrap()
            .claim_wait(&*h, DUE)
            .unwrap()
            .unwrap();
        let read = ticket.read(&app, || Ok("same".into()));
        let mut w = app.slot.lock().unwrap();
        if cancel {
            let action = ChatAction::CancelWait(CancelWait {
                task: 1,
                request: "one".into(),
            });
            w.edit_wait(&*h, &c, action, DUE, Default::default(), |s, w| s.save(w))
                .unwrap();
        }
        assert_eq!(
            ticket.receive(&app, &*h, &mut w, read, DUE).unwrap(),
            !cancel
        );
        assert!(lines(&w).is_empty() && w.wake.pulls.status().is_empty());
        if cancel {
            assert!(w.wake.pulls.reads().is_empty());
            assert_eq!(w.wake.waits.status()[0].state, WaitState::Cancelled);
        } else {
            let snap = serde_json::to_value(w.wake.status(&*h, &c, w.selection.engine)).unwrap();
            let example: serde_json::Value = serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../web/src/features/orchestration/tests/retrying.json"
            )))
            .unwrap();
            let mut history = snap["pullReads"].clone();
            assert!(history[0]["attemptedAt"].as_u64().unwrap() > 0);
            history[0]["attemptedAt"] = json!(DUE);
            assert_eq!(
                example,
                json!({"waits":snap["waits"],"pulls":snap["pulls"],"pullReads":history,"canWait":snap["canWait"]})
            );
        }
    }
}

#[test]
fn manual_close_keeps_refresh_for_cleanup_but_never_arms_another_wait() {
    use crate::modules::workspace_state::worker_host::Workers;
    let (_dir, c, w, h) = setup(false);
    let app = armed(&c, w, h.clone());
    let scope = batch(&c).scope;
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let workers = Mutex::new(Workers::default());
    let ask = PullAsk {
        task: 1,
        link: "#12".into(),
    };
    pr::refresh(&app, c.clone(), ask.clone()).unwrap();
    let mut list = task_list::peek(&path).unwrap();
    let change = task_list::Change {
        status: Some(task_list::Status::Done),
        ..Default::default()
    };
    task_list::person_update(&mut list, 1, 1, change, 5000).unwrap();
    assert!(list.tasks[0].closed_by_person());
    let closed = task_list::encode_list(&list).unwrap();
    std::fs::write(&path, &closed).unwrap();
    let (revision, links) = Workers::pull_task(&workers, &scope, 1).unwrap();
    assert_eq!(revision, 2);
    app.revision.store(revision as usize, SeqCst);
    *app.links.lock().unwrap() = links;
    {
        let mut w = app.slot.lock().unwrap();
        w.collect_waits(&*h, 6).unwrap();
        let status = w.wake.waits.status().remove(0);
        assert_eq!(status.state, WaitState::Cancelled);
        let mut next = status.ask;
        next.request = "new".into();
        next.revision = revision;
        let origin = waits::Origin {
            via_mcp: false,
            repository: Some("same".into()),
        };
        assert_eq!(
            w.edit_wait(
                &*h,
                &c,
                ChatAction::WaitTask(next),
                7,
                origin,
                |_, _| panic!("closed task")
            ),
            Err(STALE.into())
        );
        assert!(w
            .wake
            .holds()
            .iter()
            .any(|hold| hold.kind == closing::HoldKind::Pull(12)));
    }
    app.source.states.lock().unwrap().insert(12, State::Merged);
    let device = Principal::Device("phone".into(), 1).context(&app.slot.lock().unwrap());
    h.revoked.store(true, SeqCst);
    assert!(pr::refresh(&app, device, ask.clone()).is_err());
    h.revoked.store(false, SeqCst);
    app.links.lock().unwrap().retain(|link| link != "#12");
    assert!(pr::refresh(&app, c.clone(), ask.clone()).is_err());
    assert_eq!(app.source.reads.load(SeqCst), 1);
    *app.links.lock().unwrap() = Workers::pull_task(&workers, &scope, 1).unwrap().1;
    pr::refresh(&app, c.clone(), ask).unwrap();
    assert_eq!(app.source.reads.load(SeqCst), 2);
    drop(app);
    let w = open(&c);
    assert_eq!(w.wake.pulls.status()[0].state, State::Merged);
    assert!(w.queue.is_empty());
    let slot = Arc::new(Mutex::new(Some(w)));
    chat_state::note(&slot, c.activation);
    assert!(!chat_state::pull_open(&c.space.id, 1));
    assert_eq!(std::fs::read(&path).unwrap(), closed);
    assert_eq!(h.starts.load(SeqCst), 0);
}

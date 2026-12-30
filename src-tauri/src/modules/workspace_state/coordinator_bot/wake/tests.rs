use super::*;
use crate::modules::workspace_state::worker_host::next_move::Open;
use engine::{EngineEvent, Outcome};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

mod board;
#[derive(Default)]
struct Fake {
    unavailable: AtomicBool,
    revoked: AtomicBool,
    manage_revoked: AtomicBool,
    typing: Mutex<Vec<String>>,
    starts: AtomicUsize,
    started: Option<std::sync::mpsc::Sender<()>>,
    tasks: Mutex<Vec<serde_json::Value>>,
    failure: Mutex<Option<String>>,
    board: Mutex<Option<board::Board>>,
    turns: Mutex<Vec<(u32, u64)>>,
    #[cfg(target_os = "linux")]
    recipe: bool,
}
struct StreamEnd(Option<String>);
impl Stream for StreamEnd {
    fn next(&mut self, _: Duration) -> Result<Option<EngineEvent>, String> {
        Ok(Some(EngineEvent::Ended(
            self.0.take().map_or(Outcome::Completed, Outcome::Failed),
        )))
    }
    fn cancel(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        Ok(())
    }
}
impl Host for Fake {
    fn open_work(&self, _: &Context) -> Result<Vec<Open>, String> {
        self.board_open()
    }
    fn ask_next(&self, _: &Context, task: (u32, u64), text: &str) -> Result<(), String> {
        self.board_ask(task, text)
    }
    fn wait_for_turns(&self, _: &Context, turns: &[(u32, u64)]) {
        *self.turns.lock().unwrap() = turns.to_vec();
    }
    fn terminal(&self, c: &Context) -> bool {
        match &c.caller {
            Caller::Desktop(_) => true,
            Caller::Browser(s) => self.typing.lock().unwrap().contains(&s.device_id),
        }
    }
    fn available(&self, _: ChatEngine) -> bool {
        !self.unavailable.load(SeqCst)
    }
    fn catalog(&self) -> Vec<ChatEngine> {
        vec![ChatEngine::Codex]
    }
    fn policy(&self, _: &Context, _: ChatEngine) -> Result<context::Policy, String> {
        Ok(context::Policy {
            mcp: true,
            ..Default::default()
        })
    }
    fn work(&self, _: &Context) -> Result<context::Work, String> {
        Ok(context::Work {
            tasks: self.tasks.lock().unwrap().clone(),
            workers: json!([]),
            ..Default::default()
        })
    }
    fn notes(&self, _: &Context) -> Result<String, String> {
        Ok(String::new())
    }
    fn current(&self, c: &Context, action: &ChatAction) -> bool {
        if matches!(action, ChatAction::ConfigureWake { .. }) && self.manage_revoked.load(SeqCst) {
            return false;
        }
        !self.board_closed()
            && (!matches!(c.caller, Caller::Browser(_)) || !self.revoked.load(SeqCst))
    }
    fn start(&self, _job: &Job) -> Result<Box<dyn Stream>, String> {
        self.starts.fetch_add(1, SeqCst);
        if let Some(started) = &self.started {
            started.send(()).unwrap();
        }
        #[cfg(target_os = "linux")]
        if self.recipe {
            self.check_recipe(_job);
        }
        Ok(Box::new(StreamEnd(self.failure.lock().unwrap().take())))
    }
    fn revoke(&self, _: &TurnKey) -> Result<(), String> {
        Ok(())
    }
    fn notify(&self, _: &SpaceKey, _: &ChatChanged) {}
}
fn open(c: &Context) -> Writer {
    Writer::open(c, journal::open(&c.workspace, &c.space).unwrap()).unwrap()
}
fn setup(on: bool) -> (tempfile::TempDir, Context, Writer, Arc<Fake>) {
    let dir = tempfile::tempdir().unwrap();
    let c = Context {
        workspace: dir.path().join("workspace.json"),
        activation: 1,
        space: SpaceKey {
            // The dispatch registry keys all parallel fixtures by Space ID.
            id: format!("wake-{}", dir.path().file_name().unwrap().to_string_lossy()),
            root: "/synthetic".into(),
        },
        caller: Caller::Desktop("main".into()),
    };
    let mut w = open(&c);
    let h = Arc::new(Fake::default());
    if on {
        w.configure(&*h, &c, manage(true)).unwrap()
    }
    (dir, c, w, h)
}
fn report(w: &mut Writer, run: &str, task: Option<u32>) {
    let mut events = events::Inbox::default();
    events.push(run, task, "progress".into());
    events
        .take(&w.workspace, &Owner::Bot(w.space.clone(), 1))
        .unwrap()
        .append(&mut *w.journal)
        .unwrap();
}
fn run(w: Writer, h: &Arc<Fake>) -> Writer {
    let slot = Arc::new(Mutex::new(Some(w)));
    drive::run(slot.clone(), h.clone());
    let mut guard = slot.lock().unwrap();
    guard.take().unwrap()
}
fn task(h: &Fake, revision: u64, person: u64) {
    *h.tasks.lock().unwrap() = vec![
        json!({"id":5,"revision":revision,"personRevision":person,"title":"Test","status":"planned"}),
    ];
}

#[test]
fn default_off_and_view_only_never_spend() {
    let (_d, c, mut w, h) = setup(false);
    report(&mut w, "run", None);
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue.is_empty());
    assert!(!path(&c.workspace, &c.space).unwrap().exists());
    let mut g = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    assert!(!permitted(&g, &manage(true)));
    assert!(!permitted(
        &g,
        &ChatAction::AssignWake {
            task: 1,
            revision: 1,
            generation: 1
        }
    ));
    g.manage = true;
    assert!(!permitted(&g, &manage(true)));
    g.assign = true;
    assert!(permitted(&g, &manage(true)));
}

#[test]
fn headless_restart_before_launch_then_duplicate_checkpoint() {
    let (_d, c, mut w, h) = setup(true);
    report(&mut w, "one", None);
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.queue.len(), 1);
    drop(w);
    let mut w = open(&c);
    report(&mut w, "two", None);
    w.reconcile(&*h, true).unwrap();
    assert!(w.queue[0].input.contains("Missed work after restart · 2"));
    drop(run(w, &h));
    let mut w = open(&c);
    w.reconcile(&*h, true).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(h.starts.load(SeqCst), 1);
    assert_eq!(w.wake.spent.len(), 1);
}

#[test]
fn flood_coalesces_and_later_reports_wait() {
    let (_d, _, mut w, h) = setup(true);
    for _ in 0..65 {
        report(&mut w, "same", None)
    }
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue[0].input.contains("1 worker update\n"));
    report(&mut w, "later", None);
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.queue.len(), 1);
    let mut w = run(w, &h);
    w.reconcile(&*h, false).unwrap();
    let mut w = run(w, &h);
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(h.starts.load(SeqCst), 2);
}

#[test]
fn two_clients_assign_once_bot_edits_do_not_loop_person_answers_wake() {
    let (_d, c, mut w, h) = setup(true);
    task(&h, 2, 0);
    let assign = || ChatAction::AssignWake {
        task: 5,
        revision: 2,
        generation: 1,
    };
    for _ in 0..2 {
        w.configure(&*h, &c, assign()).unwrap()
    }
    w.reconcile(&*h, false).unwrap();
    let mut w = run(w, &h);
    w.configure(&*h, &c, assign()).unwrap();
    task(&h, 3, 0);
    report(&mut w, "", Some(5));
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue.is_empty());
    task(&h, 4, 1);
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.queue.len(), 1);
    assert_eq!(h.starts.load(SeqCst), 1);
}
#[test]
fn stale_and_closed_tasks_are_discarded() {
    let (_d, c, mut w, h) = setup(true);
    task(&h, 2, 0);
    w.configure(
        &*h,
        &c,
        ChatAction::AssignWake {
            task: 5,
            revision: 2,
            generation: 1,
        },
    )
    .unwrap();
    task(&h, 3, 0);
    w.reconcile(&*h, false).unwrap();
    report(&mut w, "run", Some(5));
    h.tasks.lock().unwrap().clear();
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue.is_empty());
}
#[test]
fn revoked_queued_device_pauses_before_spending() {
    let (_d, c, mut w, h) = setup(true);
    task(&h, 2, 0);
    let device = Principal::Device("synthetic".into(), 3).context(&w);
    w.configure(
        &*h,
        &device,
        ChatAction::AssignWake {
            task: 5,
            revision: 2,
            generation: 1,
        },
    )
    .unwrap();
    h.revoked.store(true, SeqCst);
    drop(w);
    let mut w = open(&c);
    w.reconcile(&*h, true).unwrap();
    assert_eq!(w.wake.paused.as_deref(), Some("Device permission revoked"));
    assert!(w.queue.is_empty());
}
#[test]
fn limits_persist_and_reenable_cannot_reset_usage() {
    let (_d, c, mut w, h) = setup(true);
    w.wake.hourly = 1;
    report(&mut w, "run", None);
    drop({
        w.reconcile(&*h, false).unwrap();
        run(w, &h)
    });
    let mut w = open(&c);
    assert_eq!(w.wake.paused.as_deref(), Some("Hourly limit reached"));
    w.configure(&*h, &c, manage(false)).unwrap();
    w.configure(
        &*h,
        &c,
        ChatAction::ConfigureWake {
            enabled: true,
            hourly: 2,
            daily: 1,
            generation: 1,
        },
    )
    .unwrap();
    assert_eq!(w.wake.paused.as_deref(), Some("Daily limit reached"));
    assert!(w.wake.limit(now() + 86400).is_none());
}
#[test]
fn unavailable_engine_does_not_switch() {
    let (_d, _, mut w, h) = setup(true);
    h.unavailable.store(true, SeqCst);
    report(&mut w, "run", None);
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.wake.paused.as_deref(), Some("Engine unavailable"));
    assert!(w.queue.is_empty());
}
#[test]
fn login_and_quota_failures_are_hard_stops() {
    for reason in ["login_required", "quota_exhausted"] {
        let (_d, _, mut w, h) = setup(true);
        *h.failure.lock().unwrap() = Some(reason.into());
        report(&mut w, "run", None);
        w.reconcile(&*h, false).unwrap();
        let mut w = run(w, &h);
        report(&mut w, "run", None);
        w.reconcile(&*h, false).unwrap();
        assert!(w.wake.paused.is_some() && w.queue.is_empty());
    }
}

#[test]
fn revoke_after_acceptance_before_drive_cancels_launch() {
    let (_d, _, mut w, h) = setup(false);
    let device = Principal::Device("fixture".into(), 7).context(&w);
    w.configure(&*h, &device, manage(true)).unwrap();
    report(&mut w, "run", None);
    w.reconcile(&*h, false).unwrap();
    assert_eq!(w.queue.len(), 1);
    let host: Arc<dyn Host> = h.clone();
    w.host = Some(Arc::downgrade(&host));
    h.revoked.store(true, SeqCst);
    let w = run(w, &h);
    assert_eq!(w.wake.paused.as_deref(), Some("Device permission revoked"));
    assert!(w.wake.spent.is_empty());
    assert_eq!(h.starts.load(SeqCst), 0);
}

#[test]
fn real_dispatch_loop_coalesces_concurrent_hints_without_clients() {
    use super::super::tests::{idle, HANG_GUARD};

    let (_d, c, mut w, mut h) = setup(true);
    let (started, rx) = std::sync::mpsc::channel();
    Arc::get_mut(&mut h).unwrap().started = Some(started);
    report(&mut w, "run", None);
    let host: Arc<dyn Host> = h.clone();
    let slot = Arc::new(Mutex::new(Some(w)));
    scheduler::register(&slot, slot.lock().unwrap().as_ref().unwrap(), &host, true);
    for _ in 0..20 {
        signal(&c.space.id);
    }
    // An idle slot before the debounce fires is not a completed dispatch.
    rx.recv_timeout(HANG_GUARD)
        .expect("automatic turn did not start");
    idle(&slot);
    assert_eq!(h.starts.load(SeqCst), 1);
    let mut guard = slot.lock().unwrap();
    let writer = guard.as_mut().unwrap();
    assert_eq!(writer.wake.spent.len(), 1);
    writer.configure(&*h, &c, manage(false)).unwrap();
    scheduler::register(&slot, writer, &host, false);
}

#[cfg(target_os = "linux")]
impl Fake {
    fn check_recipe(&self, job: &Job) {
        policy::exercise_review(&job.context, &job.key, |id| {
            let slot = SPACES.lock().unwrap()[&job.key.space.id].clone();
            let mut guard = slot.lock().unwrap();
            let w = guard.as_mut().unwrap();
            let ChatReply::Snapshot {
                wake: Some(status),
                snapshot,
                ..
            } = w.snapshot_reply(self, &job.context).unwrap()
            else {
                panic!()
            };
            assert_eq!(snapshot.state, Some(TurnState::AwaitingApproval));
            assert_eq!((status.hour_used, status.day_used), (1, 1));
            assert!(status.paused.unwrap().contains("Waiting for a person"));
            assert!(snapshot.page.records.iter().any(|r|matches!(&r.item,ChatItem::Worker{summary,..} if summary.contains("Waiting for a person"))));
            assert!(w.configure(self, &job.context, manage(true)).is_err());
            let decision = ChatAction::Policy {
                generation: 1,
                edit: PolicyEdit::Decide {
                    id: id.into(),
                    choice: PolicyChoice::Once,
                },
            };
            let view = OrchestrationGrant {
                view: true,
                ..Default::default()
            };
            assert!(!permitted(&view, &decision) && !permitted(&view, &manage(true)));
            w.apply(self, w.wake.owner.as_ref().unwrap().context(w), decision)
                .unwrap();
            assert_eq!(w.wake.paused.as_deref(), Some("Hourly limit reached"));
        });
    }
}

#[test]
#[cfg(target_os = "linux")]
fn worker_wake_waits_for_human_recipe_decision_and_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let c = Context {
        workspace: dir.path().join("workspace.json"),
        activation: 1,
        space: SpaceKey {
            id: "review-test".into(),
            root: dir.path().to_str().unwrap().into(),
        },
        caller: Caller::Desktop("main".into()),
    };
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/Makefile"),
        "all:\n\t@echo recipe worked\n",
    )
    .unwrap();
    let mut w = open(&c);
    let h = Arc::new(Fake {
        recipe: true,
        ..Default::default()
    });
    w.configure(
        &*h,
        &c,
        ChatAction::ConfigureWake {
            enabled: true,
            hourly: 1,
            daily: 2,
            generation: 1,
        },
    )
    .unwrap();
    let registration = policy::edit(
        &c,
        1,
        &PolicyEdit::Recipe {
            name: "check".into(),
            program: "/usr/bin/make".into(),
            args: vec![],
            cwd: "src".into(),
            seconds: 4,
            minutes: 1,
            automatic: false,
        },
    );
    if let Err(reason) = policy::capability() {
        policy::assert_disabled(reason);
        assert_eq!(registration.unwrap_err(), policy::UNAVAILABLE);
        assert_eq!(h.starts.load(SeqCst), 0);
        assert!(w.wake.spent.is_empty());
        return;
    }
    registration.unwrap();
    report(&mut w, "run", None);
    w.reconcile(&*h, false).unwrap();
    let slot = Arc::new(Mutex::new(Some(w)));
    SPACES
        .lock()
        .unwrap()
        .insert(c.space.id.clone(), slot.clone());
    drive::run(slot.clone(), h.clone());
    SPACES.lock().unwrap().remove(&c.space.id);
    let mut w = slot.lock().unwrap().take().unwrap();
    report(&mut w, "later", None);
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue.is_empty());
    assert_eq!(h.starts.load(SeqCst), 1);
    assert_eq!(State::load(&c).unwrap().spent.len(), 1);
}

#[test]
fn automatic_job_loses_authority_if_manage_alone_is_revoked() {
    let (_d, c, mut w, h) = setup(true);
    report(&mut w, "first", None);
    w.reconcile(&*h, false).unwrap();
    assert!(w.queue[0].authorized(&*h));
    h.manage_revoked.store(true, SeqCst);
    assert!(!w.queue[0].authorized(&*h));
    let w = run(w, &h);
    assert_eq!(h.starts.load(SeqCst), 0);
    assert!(State::load(&c).unwrap().spent.is_empty());
    assert!(w.wake.paused.is_some());
}
mod follow_tests;

#[cfg(target_os = "linux")]
mod direct;

mod task_waits;

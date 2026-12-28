use super::*;
use engine::{EngineEvent as Event, Outcome};
use journal::{Receipt, Recovery};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

#[derive(Default)]
struct Data {
    records: Vec<ChatRecord>,
    accepted: HashMap<String, String>,
    generation: u64,
    calls: Vec<&'static str>,
    changes: Vec<u64>,
    approval: bool,
    starts: Vec<(ChatEngine, String)>,
    resumes: Vec<Option<String>>,
    rules: String,
    workers: Vec<Owner>,
}

type Store = Arc<Mutex<Data>>;
struct Memory(Store);
impl Journal for Memory {
    fn recover(&mut self) -> Result<Recovery, String> {
        Ok(Recovery {
            generation: 0,
            queued: vec![],
            uncertain: vec![],
            read_only: false,
        })
    }
    fn submit(
        &mut self,
        request: &str,
        message: journal::Message<'_>,
        key: &TurnKey,
        _: &str,
        engine: ChatEngine,
        _: Option<&str>,
    ) -> Result<Receipt, String> {
        let text = message.text;
        let mut d = self.0.lock().unwrap();
        let duplicate = d.accepted.contains_key(request);
        let turn = d
            .accepted
            .entry(request.into())
            .or_insert_with(|| key.turn.clone())
            .clone();
        if !duplicate {
            let seq = d.records.len() as u64 + 1;
            d.records.push(ChatRecord {
                version: 1,
                seq,
                timestamp_ms: 0,
                revision: 1,
                turn: Some(turn.clone()),
                request: Some(request.into()),
                source: "test".into(),
                engine,
                model: None,
                item: ChatItem::User {
                    images: vec![],
                    text: text.into(),
                    fingerprint: String::new(),
                },
            });
        }
        let seq = d
            .records
            .iter()
            .position(|r| r.request.as_deref() == Some(request))
            .unwrap() as u64
            + 1;
        Ok(Receipt {
            turn,
            duplicate,
            seq,
        })
    }
    fn append(&mut self, mut r: ChatRecord, d: Durability) -> Result<u64, String> {
        let mut data = self.0.lock().unwrap();
        match r.item {
            ChatItem::EffectStarted { .. } => {
                assert!(matches!(d, Durability::Sync));
                data.calls.push("sync");
            }
            ChatItem::EngineChanged { generation, .. } => data.generation = generation,
            _ => (),
        }
        r.seq = data.records.len() as u64 + 1;
        data.records.push(r);
        Ok(data.records.len() as u64)
    }
    fn read(&self, seq: u64) -> Result<Option<ChatRecord>, String> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .records
            .get(seq as usize - 1)
            .cloned())
    }
    fn page(&self, before: Option<u64>) -> Result<ChatPage, String> {
        Ok(ChatPage {
            records: self
                .0
                .lock()
                .unwrap()
                .records
                .iter()
                .filter(|r| before.is_none_or(|n| r.seq < n))
                .cloned()
                .collect(),
            next_before: None,
        })
    }
    fn snapshot(&self, activation: u64) -> Result<ChatSnapshot, String> {
        let page = self.page(None)?;
        let d = self.0.lock().unwrap();
        Ok(ChatSnapshot {
            image_support: Some(ImageSupport::Unsupported),
            cli_only: None,
            can_assign: false,
            can_stop: false,
            change: ChatChanged {
                activity: None,
                activity_at: None,
                activation_epoch: activation,
                generation: d.generation,
                revision: d.records.len() as u64,
            },
            engine: ChatEngine::Codex,
            available: true,
            active_turn: None,
            state: d.approval.then_some(TurnState::AwaitingApproval),
            read_only: false,
            storage_warning: false,
            page,
        })
    }
}

#[derive(Default)]
struct Fake {
    data: Store,
    revoked: AtomicBool,
    unavailable: AtomicBool,
    missing_bridge: AtomicBool,
    mcp: AtomicBool,
}
struct FakeStream(Store, VecDeque<Event>, bool);
impl Stream for FakeStream {
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>, String> {
        if self.1.is_empty() {
            std::thread::sleep(timeout)
        }
        Ok(self.1.pop_front())
    }
    fn cancel(&mut self) -> Result<(), String> {
        self.0.lock().unwrap().calls.push("interrupt");
        Ok(())
    }
    fn end(self: Box<Self>, timeout: Duration) -> Result<(), String> {
        assert!(timeout <= Duration::from_secs(1));
        if self.2 {
            Err("timeout".into())
        } else {
            Ok(())
        }
    }
}
fn alternatives() -> impl Iterator<Item = ChatEngine> {
    registry::entries()
        .filter(|entry| entry.tools && entry.id != ChatEngine::Codex)
        .map(|entry| entry.id)
}
impl Host for Fake {
    fn bridge_available(&self) -> bool {
        !self.missing_bridge.load(SeqCst)
    }
    fn catalog(&self) -> Vec<ChatEngine> {
        std::iter::once(ChatEngine::Codex)
            .chain(alternatives())
            .collect()
    }
    fn policy(&self, c: &Context, _: ChatEngine) -> Result<context::Policy, String> {
        Ok(context::Policy {
            mcp: self.mcp.load(SeqCst),
            instructions: if c.workspace.is_absolute() {
                memory::Document::load(&memory::dir(c)?, "instructions")?.text
            } else {
                self.data.lock().unwrap().rules.clone()
            },
            ..Default::default()
        })
    }
    fn work(&self, c: &Context) -> Result<context::Work, String> {
        let owner = Owner::Bot(c.space.clone(), c.activation);
        let live = self.data.lock().unwrap().workers.contains(&owner);
        Ok(context::Work {
            workers: serde_json::json!(if live { "live tester" } else { "none" }),
            tasks: vec![serde_json::json!({"title":"open ticket"})],
        })
    }
    fn notes(&self, c: &Context) -> Result<String, String> {
        if c.workspace.is_absolute() {
            return context::notes(c);
        }
        Ok("approved note".into())
    }
    fn available(&self, _: ChatEngine) -> bool {
        !self.unavailable.load(SeqCst)
    }
    fn current(&self, c: &Context, _: &ChatAction) -> bool {
        !self.revoked.load(SeqCst) && c.space.root == "root" && c.activation == 1
    }
    fn start(&self, j: &Job) -> Result<Box<dyn Stream>, String> {
        if j.input == "launch failure" {
            return Err("engine_bridge_spawn".into());
        }
        if j.input == "unknown failure" {
            return Err("arbitrary diagnostic".into());
        }
        self.data.lock().unwrap().resumes.push(j.resume.clone());
        self.data
            .lock()
            .unwrap()
            .starts
            .push((j.engine, j.extra.clone()));
        self.data.lock().unwrap().calls.push("start");
        let mut events = VecDeque::from([
            Event::Started {
                thread: "a".into(),
                turn: "b".into(),
            },
            Event::Delta {
                item: "a".into(),
                text: "part".into(),
            },
        ]);
        if j.input == "finish" {
            events.extend([
                Event::FinalText {
                    item: "a".into(),
                    text: "answer".into(),
                },
                Event::FinalText {
                    item: "b".into(),
                    text: "two".into(),
                },
                Event::Ended(Outcome::Completed),
            ]);
        }
        Ok(Box::new(FakeStream(
            self.data.clone(),
            events,
            j.input == "silent",
        )))
    }
    fn revoke(&self, _: &TurnKey) -> Result<(), String> {
        self.data.lock().unwrap().calls.push("revoke");
        Ok(())
    }
    fn notify(&self, _: &SpaceKey, change: &ChatChanged) {
        self.data.lock().unwrap().changes.push(change.revision)
    }
}

fn context() -> Context {
    Context {
        workspace: "workspace".into(),
        space: SpaceKey {
            id: "space".into(),
            root: "root".into(),
        },
        caller: Caller::Desktop("test".into()),
        activation: 1,
    }
}
fn setup() -> (Slot, Arc<Fake>) {
    let host = Arc::new(Fake::default());
    let writer = Writer::open(&context(), Box::new(Memory(host.data.clone()))).unwrap();
    (Arc::new(Mutex::new(Some(writer))), host)
}
fn send(slot: &Slot, h: &Arc<Fake>, request: &str, input: &str) -> String {
    let action = ChatAction::SendMessage {
        images: vec![],
        choice_revision: None,
        request: request.into(),
        text: input.into(),
        generation: 0,
    };
    let ChatReply::Accepted { turn, .. } =
        dispatch_slot(slot.clone(), h.clone(), context(), action).unwrap()
    else {
        panic!()
    };
    turn
}
pub(super) const HANG_GUARD: Duration = Duration::from_secs(60);

#[track_caller]
pub(super) fn wait_for(condition: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(
            start.elapsed() < HANG_GUARD,
            "timed out waiting for {condition}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[track_caller]
pub(super) fn idle(slot: &Slot) {
    wait_for("runner to drain", || {
        !slot.lock().unwrap().as_ref().unwrap().scheduled
    })
}
fn switch() -> ChatAction {
    ChatAction::SelectEngine {
        generation: 0,
        engine: ChatEngine::Codex,
    }
}

#[test]
fn reads_do_not_schedule_or_require_executable() {
    let (s, h) = setup();
    h.unavailable.store(true, SeqCst);
    let reply = dispatch_slot(s.clone(), h.clone(), context(), ChatAction::Snapshot {}).unwrap();
    assert!(matches!(reply,ChatReply::Snapshot{snapshot,..} if !snapshot.available));
    dispatch_slot(
        s.clone(),
        h.clone(),
        context(),
        ChatAction::Page { before: 2 },
    )
    .unwrap();
    assert!(h.data.lock().unwrap().calls.is_empty());
    assert!(!s.lock().unwrap().as_ref().unwrap().scheduled);
}
#[test]
fn retries_and_authoritative_final_text() {
    let (s, h) = setup();
    let turn = send(&s, &h, "1", "finish");
    assert_eq!(turn, send(&s, &h, "1", "finish"));
    idle(&s);
    let d = h.data.lock().unwrap();
    assert_eq!(d.calls, ["sync", "start", "revoke"]);
    assert!(d.records.iter().any(
        |r| matches!(&r.item,ChatItem::Assistant{text,partial:false,..} if text=="answer\n\ntwo")
    ));
    assert!(matches!(
        d.records.last().unwrap().item,
        ChatItem::Turn {
            state: TurnState::Completed,
            ..
        }
    ));
}
#[test]
fn revoke_precedes_interrupt_timeout_is_uncertain() {
    let (s, h) = setup();
    let turn = send(&s, &h, "1", "silent");
    wait_for("partial assistant message", || {
        h.data
            .lock()
            .unwrap()
            .records
            .iter()
            .any(|r| matches!(r.item, ChatItem::Assistant { partial: true, .. }))
    });
    assert!(dispatch_slot(s.clone(), h.clone(), context(), switch()).is_err());
    dispatch_slot(
        s.clone(),
        h.clone(),
        context(),
        ChatAction::Stop {
            generation: 0,
            turn,
        },
    )
    .unwrap();
    idle(&s);
    let d = h.data.lock().unwrap();
    assert_eq!(d.calls, ["sync", "start", "revoke", "interrupt"]);
    assert!(matches!(
        d.records.last().unwrap().item,
        ChatItem::Turn {
            state: TurnState::Uncertain,
            ..
        }
    ));
}
#[test]
fn queued_revocation_never_starts_second_process() {
    let (s, h) = setup();
    send(&s, &h, "1", "wait");
    wait_for("engine start", || {
        h.data.lock().unwrap().calls.contains(&"start")
    });
    send(&s, &h, "2", "finish");
    h.revoked.store(true, SeqCst);
    idle(&s);
    let d = h.data.lock().unwrap();
    assert_eq!(d.calls, ["sync", "start", "revoke", "interrupt"]);
    assert_eq!(
        d.records
            .iter()
            .filter(|r| matches!(
                r.item,
                ChatItem::Turn {
                    state: TurnState::Cancelled,
                    ..
                }
            ))
            .count(),
        2
    );
}
#[test]
fn switch_rejects_unresolved_approval_and_stale_generation() {
    let (s, h) = setup();
    h.data.lock().unwrap().approval = true;
    assert!(dispatch_slot(s.clone(), h.clone(), context(), switch()).is_err());
    h.data.lock().unwrap().approval = false;
    let ChatReply::Preview { review, .. } =
        dispatch_slot(s.clone(), h.clone(), context(), switch()).unwrap()
    else {
        panic!()
    };
    dispatch_slot(
        s.clone(),
        h.clone(),
        context(),
        ChatAction::ConfirmEngine {
            engine: ChatEngine::Codex,
            generation: 0,
            review,
            sharing: Sharing::Empty,
        },
    )
    .unwrap();
    assert!(dispatch_slot(s, h.clone(), context(), switch()).is_err());
    assert_eq!(h.data.lock().unwrap().generation, 1);
}

#[test]
fn stop_only_targets_requested_queued_turn() {
    let (s, h) = setup();
    let first = send(&s, &h, "1", "wait");
    wait_for("engine start", || {
        h.data.lock().unwrap().calls.contains(&"start")
    });
    let second = send(&s, &h, "2", "finish");
    let stop = |turn, generation| {
        dispatch_slot(
            s.clone(),
            h.clone(),
            context(),
            ChatAction::Stop { turn, generation },
        )
    };
    assert!(stop(first.clone(), 1).is_err());
    assert!(stop("old".into(), 0).is_err());
    stop(second, 0).unwrap();
    assert_eq!(h.data.lock().unwrap().calls, ["sync", "start"]);
    stop(first, 0).unwrap();
    idle(&s);
    assert_eq!(
        h.data.lock().unwrap().calls,
        ["sync", "start", "revoke", "interrupt"]
    );
}

#[test]
fn stale_root_and_activation_are_denied_before_acceptance() {
    let (s, h) = setup();
    let mut root = context();
    root.space.root = "other".into();
    let mut epoch = context();
    epoch.activation += 1;
    for c in [root, epoch] {
        let action = ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "1".into(),
            text: "hello".into(),
            generation: 0,
        };
        assert!(dispatch_slot(s.clone(), h.clone(), c, action).is_err());
    }
    assert!(h.data.lock().unwrap().accepted.is_empty());
}

#[path = "availability_tests.rs"]
mod availability;
#[path = "clear_tests.rs"]
mod clear;
#[path = "switch_tests.rs"]
mod switching;

#[test]
fn full_turn_requires_terminal_input_again_after_queue_answer_and_restore() {
    let (slot, h) = setup();
    let mut guard = slot.lock().unwrap();
    let w = guard.as_mut().unwrap();
    let mut c = context();
    c.caller = Caller::Browser(crate::modules::web_remote::access::AccessScope {
        device_id: "device".into(),
        grant_epoch: 1,
        space_ids: ["space".into()].into(),
        tab: "tab".into(),
        session_id: "session".into(),
        document_id: "document".into(),
    });
    w.apply(
        &*h,
        c,
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "queued".into(),
            text: "check".into(),
            generation: 0,
        },
    )
    .unwrap();
    let mut job = w.queue.pop_front().unwrap();
    assert!(job.authorized(&*h));
    job.policy.full = true;
    assert!(!job.authorized(&*h));
    job.continuing = true;
    assert!(!job.authorized(&*h));
    job.restored = true;
    assert!(!job.authorized(&*h));
}

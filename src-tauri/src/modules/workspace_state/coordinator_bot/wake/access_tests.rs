use super::*;
use crate::modules::workspace_state::team_store;
use engine::{EngineEvent, Outcome};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

struct Profile {
    missing_default: bool,
    alternate: bool,
    pref: Option<Orchestration>,
    grant: OrchestrationGrant,
    revoked: AtomicBool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            pref: None,
            missing_default: false,
            alternate: false,
            grant: OrchestrationGrant {
                view: true,
                assign: true,
                approve: true,
                manage: true,
                ..Default::default()
            },
            revoked: AtomicBool::new(false),
        }
    }
}

struct Reply(VecDeque<EngineEvent>);
impl Stream for Reply {
    fn next(&mut self, _: Duration) -> Result<Option<EngineEvent>, String> {
        Ok(self.0.pop_front())
    }
    fn cancel(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        Ok(())
    }
}

fn team_path(c: &Context) -> PathBuf {
    team_store::path(&c.workspace, &c.space.id, &c.space.root).unwrap()
}

impl Host for Profile {
    fn available(&self, engine: ChatEngine) -> bool {
        engine != registry::DEFAULT || !self.missing_default
    }
    fn bridge_available(&self) -> bool {
        self.pref.is_some_and(|p| p.enabled)
    }
    fn catalog(&self) -> Vec<ChatEngine> {
        if self.alternate {
            vec![ChatEngine::Codex, ChatEngine::Claude]
        } else {
            vec![ChatEngine::Codex]
        }
    }
    fn policy(&self, c: &Context, _: ChatEngine) -> Result<context::Policy, String> {
        let team = team_store::load(&team_path(c))?;
        Ok(context::Policy {
            // As in context::policy: orchestration is the first gate.
            mcp: self.pref.is_some_and(|p| p.enabled) && team.mcp,
            ..Default::default()
        })
    }
    fn work(&self, _: &Context) -> Result<context::Work, String> {
        Ok(Default::default())
    }
    fn notes(&self, c: &Context) -> Result<String, String> {
        context::notes(c)
    }
    fn current(&self, c: &Context, action: &ChatAction) -> bool {
        !self.revoked.load(SeqCst)
            && c.activation == u64::from(self.pref.unwrap_or_default().activation_epoch)
            && space_allows(self.pref, action)
            && permitted(&self.grant, action)
    }
    fn start(&self, job: &Job) -> Result<Box<dyn Stream>, String> {
        assert!(!job.policy.mcp && !job.automatic);
        assert!(job.extra.contains("Task and worker tools are off"));
        Ok(Box::new(Reply(VecDeque::from([
            EngineEvent::Started {
                thread: "one".into(),
                turn: "first".into(),
            },
            EngineEvent::FinalText {
                item: "answer".into(),
                text: "Hello".into(),
            },
            EngineEvent::Ended(Outcome::Completed),
        ]))))
    }
    fn revoke(&self, _: &TurnKey) -> Result<(), String> {
        Ok(())
    }
    fn notify(&self, _: &SpaceKey, _: &ChatChanged) {}
}

fn setup() -> (tempfile::TempDir, Context, Writer) {
    let dir = tempfile::tempdir().unwrap();
    let c = Context {
        workspace: dir.path().join("workspace.json"),
        space: SpaceKey {
            id: "fresh".into(),
            root: "/synthetic".into(),
        },
        activation: 0,
        caller: Caller::Desktop("main".into()),
    };
    let w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    (dir, c, w)
}

fn access(w: &Writer, h: &Profile, c: &Context) -> Box<ChatAccess> {
    let ChatReply::Snapshot {
        access: Some(mut access),
        ..
    } = w.snapshot_reply(h, c).unwrap()
    else {
        panic!()
    };
    access.apply_rights(h.pref, h.grant);
    access
}

fn send(w: &mut Writer, h: &Profile, c: Context) -> Result<(ChatReply, bool), String> {
    w.apply(
        h,
        c,
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "one".into(),
            text: "Hi".into(),
            generation: w.change.generation,
        },
    )
}

#[test]
fn fresh_space_answers_without_team_file_bridge_or_wake() {
    let (_dir, c, mut w) = setup();
    let path = team_path(&c);
    let h = Arc::new(Profile::default());
    let a = access(&w, &h, &c);
    assert!(a.ready && a.rights.send && !a.rights.delegate && !a.rights.terminal_mcp);
    assert!(matches!(a.delegation, ChatDelegation::AllowWorkers));
    assert!(!h.current(&c, &manage(true)));
    assert!(!path.exists());
    send(&mut w, &h, c).unwrap();
    let slot = Arc::new(Mutex::new(Some(w)));
    drive::run(slot.clone(), h);
    let guard = slot.lock().unwrap();
    let w = guard.as_ref().unwrap();
    assert!(w
        .journal
        .page(None)
        .unwrap()
        .records
        .iter()
        .any(|r| matches!(&r.item, ChatItem::Assistant { text, .. } if text == "Hello")));
    assert!(!path.exists() && !w.wake.watching());
}

#[test]
fn explicit_off_preserves_history_and_refuses_turns() {
    let (_dir, c, mut w) = setup();
    let h = Profile {
        pref: Some(Orchestration::default()),
        ..Default::default()
    };
    assert!(h.current(&c, &ChatAction::Page { before: 1 }));
    let a = access(&w, &h, &c);
    assert_eq!(a.reason, Some(ChatReason::Disabled));
    assert!(matches!(a.delegation, ChatDelegation::Disabled));
    assert!(send(&mut w, &h, c).is_err());
}

#[test]
fn view_only_device_gets_reason_and_no_send_or_approval() {
    let (_dir, c, mut w) = setup();
    let h = Profile {
        grant: OrchestrationGrant {
            view: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let a = access(&w, &h, &c);
    assert_eq!(a.reason, Some(ChatReason::ViewOnly));
    assert_eq!(a.action, Some(ChatRemedy::AskOwner));
    assert!(!a.rights.send && !a.rights.approve && !a.rights.manage);
    assert!(send(&mut w, &h, c).is_err());
}

#[test]
fn revoked_after_snapshot_cannot_send() {
    let (_dir, c, mut w) = setup();
    let h = Profile::default();
    assert!(access(&w, &h, &c).ready);
    h.revoked.store(true, SeqCst);
    assert!(send(&mut w, &h, c).is_err());
    assert!(w.journal.page(None).unwrap().records.is_empty());
}

#[test]
fn assign_without_manage_can_chat_but_must_ask_owner_for_workers() {
    let (_dir, c, w) = setup();
    let mut h = Profile::default();
    h.grant.manage = false;
    let a = access(&w, &h, &c);
    assert!(a.ready && a.rights.send && !a.rights.manage);
    assert!(matches!(a.delegation, ChatDelegation::AskOwner));
}

#[test]
fn orchestration_brings_the_tools_unless_a_saved_off_or_missing_rights_forbid_it() {
    let (_dir, c, w) = setup();
    let mut h = Profile {
        pref: Some(Orchestration {
            enabled: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let a = access(&w, &h, &c);
    assert!(a.ready && a.rights.delegate && a.rights.terminal_mcp);
    assert!(matches!(a.delegation, ChatDelegation::Available));
    assert!(!team_path(&c).exists(), "reading saves nothing");

    // A paired device keeps exactly its own grants.
    let owner = h.grant;
    h.grant.approve = false;
    h.grant.manage = false;
    let a = access(&w, &h, &c);
    assert!(!a.rights.delegate && !a.rights.approve && !a.rights.manage);
    assert!(matches!(a.delegation, ChatDelegation::NotPermitted));
    assert!(!h.current(&c, &manage(true)));
    h.grant.assign = false;
    let a = access(&w, &h, &c);
    assert!(!a.rights.send && !a.rights.delegate);

    // Somebody saved it off: it stays off, and only a manager may change that.
    let off = crate::modules::workspace_state::worker_roles::Team {
        mcp: false,
        ..team_store::load(&team_path(&c)).unwrap()
    };
    team_store::save(&team_path(&c), off).unwrap();
    h.grant = owner;
    let a = access(&w, &h, &c);
    assert!(a.ready && !a.rights.delegate && !a.rights.terminal_mcp);
    assert!(matches!(a.delegation, ChatDelegation::AllowCommands));
    h.grant.manage = false;
    let a = access(&w, &h, &c);
    assert!(matches!(a.delegation, ChatDelegation::AskOwner));
}

#[test]
fn unavailable_default_reports_alternatives_without_switching() {
    for alternate in [false, true] {
        let (_dir, c, w) = setup();
        let h = Profile {
            missing_default: true,
            alternate,
            ..Default::default()
        };
        let a = access(&w, &h, &c);
        assert!(!a.ready && a.rights.manage && a.rights.send);
        assert!(matches!(a.reason, Some(ChatReason::LauncherUnavailable)));
        assert_eq!(a.active.agent_id, registry::DEFAULT);
        assert_eq!(a.agents.iter().any(|agent| agent.available), alternate);
        assert!(w.journal.page(None).unwrap().records.is_empty());
    }
}

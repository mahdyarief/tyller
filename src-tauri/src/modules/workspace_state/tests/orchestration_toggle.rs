use super::*;
use crate::modules::agent_tasks::*;
use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};
use crate::modules::web_remote::WebRemoteState;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tyller_state::workspace::Orchestration;

struct Fixture {
    app: tauri::App<MockRuntime>,
    service: WorkspaceService,
    scope: AccessScope,
    a: String,
    b: String,
    _dir: tempfile::TempDir,
}

/// Two spaces, both granted to one paired device with `grant` on each.
fn fixture(grant: OrchestrationGrant) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut current = session(dir.path().join("workspace.json"));
    current
        .model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "B".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let [a, b] = [0, 1].map(|i| current.model.spaces()[i].meta.id.clone());
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(current);
    let web = WebRemoteState::default();
    let (device, _) = web.devices().add_with_grant_and_spaces(
        "browser",
        Grant::ALL,
        [a.clone(), b.clone()].into(),
    );
    for id in [&a, &b] {
        let epoch = web.devices().inventory()[0].grant_epoch;
        web.devices()
            .set_orchestration_grant(&device.id, epoch, id, grant)
            .unwrap();
    }
    let scope = AccessScope {
        device_id: device.id,
        grant_epoch: web.devices().inventory()[0].grant_epoch,
        space_ids: [a.clone(), b.clone()].into(),
        session_id: "session".into(),
        document_id: "document".into(),
        tab: "tab".into(),
    };
    let app = mock_builder()
        .manage(service.clone())
        .manage(web)
        .manage(StateStream::default())
        .build(mock_context(noop_assets()))
        .unwrap();
    Fixture {
        app,
        service,
        scope,
        a,
        b,
        _dir: dir,
    }
}

impl Fixture {
    fn stored(&self, id: &str) -> Option<Orchestration> {
        self.service
            .with_session(|s| Ok(stored(&s.model, id)))
            .unwrap()
    }

    fn stamp(&self) -> Stamp {
        self.service.with_session(|s| Ok(s.stamp.clone())).unwrap()
    }

    fn set(&self, id: &str, enabled: bool) -> Result<(), AccessError> {
        let now = self.stored(id).unwrap_or_default();
        self.service.remote_set_orchestration(
            self.app.handle(),
            &self.scope,
            id,
            enabled,
            now.revision,
            now.activation_epoch,
            &self.stamp(),
        )
    }
}

fn stored(model: &Workspace, id: &str) -> Option<Orchestration> {
    model
        .spaces()
        .iter()
        .find(|s| s.meta.id == id)
        .unwrap()
        .meta
        .orchestration
}

fn at(enabled: bool, revision: u32) -> Option<Orchestration> {
    Some(Orchestration {
        enabled,
        revision,
        activation_epoch: revision,
    })
}

fn manage() -> OrchestrationGrant {
    OrchestrationGrant {
        view: true,
        manage: true,
        ..Default::default()
    }
}

#[test]
fn spaces_start_off_and_toggle_independently_in_both_directions() {
    let f = fixture(manage());
    assert_eq!((f.stored(&f.a), f.stored(&f.b)), (None, None));
    assert!(!f.stored(&f.a).unwrap_or_default().enabled);

    f.set(&f.a, true).unwrap();
    assert_eq!((f.stored(&f.a), f.stored(&f.b)), (at(true, 1), None));

    f.set(&f.b, true).unwrap();
    f.set(&f.a, false).unwrap();
    assert_eq!(
        (f.stored(&f.a), f.stored(&f.b)),
        (at(false, 2), at(true, 1))
    );

    f.set(&f.a, true).unwrap();
    f.set(&f.b, false).unwrap();
    assert_eq!(
        (f.stored(&f.a), f.stored(&f.b)),
        (at(true, 3), at(false, 2))
    );
}

#[test]
fn toggle_survives_rename_and_reload_from_disk() {
    let f = fixture(manage());
    f.set(&f.a, true).unwrap();
    f.set(&f.b, true).unwrap();
    f.set(&f.b, false).unwrap();
    let reloaded = f
        .service
        .with_session(|s| {
            s.model
                .apply(
                    WorkspaceCommand::RenameSpace {
                        space_id: f.a.clone(),
                        name: "Renamed".into(),
                    },
                    3.0,
                )
                .unwrap();
            write_workspace(&s.path, &persistence::save_workspace(&s.model).unwrap())?;
            Ok(persistence::load_workspace(&std::fs::read(&s.path).unwrap()).unwrap())
        })
        .unwrap();
    let renamed = reloaded.spaces().iter().find(|s| s.meta.id == f.a).unwrap();
    assert_eq!(renamed.meta.name, "Renamed");
    assert_eq!(
        (stored(&reloaded, &f.a), stored(&reloaded, &f.b)),
        (at(true, 1), at(false, 2))
    );
}

#[test]
fn read_only_device_cannot_toggle_and_refusal_changes_nothing() {
    let f = fixture(OrchestrationGrant {
        view: true,
        ..Default::default()
    });
    // Start from ON so a refused OFF is visible too.
    f.service
        .with_session(|s| {
            s.model
                .apply(
                    WorkspaceCommand::SetOrchestration {
                        space_id: f.a.clone(),
                        enabled: true,
                        expected_revision: 0,
                        activation_epoch: 0,
                    },
                    3.0,
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
    let stamp = f.stamp();
    let denied = AccessError::denied("").code;
    assert_eq!(f.set(&f.a, false).unwrap_err().code, denied);
    assert_eq!(f.set(&f.b, true).unwrap_err().code, denied);
    assert_eq!((f.stored(&f.a), f.stored(&f.b)), (at(true, 1), None));
    assert_eq!(f.stamp(), stamp);
}

/// The view the worker host builds from the stored preference.
fn view<'a>(f: &Fixture, scope: &'a SpaceScope) -> HostView<'a> {
    let pref = f.stored(&f.a).unwrap_or_default();
    HostView {
        scope,
        enabled: pref.enabled,
        activation_epoch: pref.activation_epoch.into(),
        permissions: Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve),
        now_ms: 1_000,
    }
}

fn ask(key: &str, tab: &str) -> ReserveRequest {
    ReserveRequest {
        idempotency_key: key.into(),
        fingerprint: format!("digest-{key}"),
        deadline_ms: 60_000,
        members: vec![MemberSpec {
            tab_name: tab.into(),
            provider: "claude".into(),
            fingerprint: "member".into(),
            replaces: None,
        }],
    }
}

/// `observed`: whether the registry saw the OFF view. The worker host refuses
/// before reaching the registry while OFF, so both histories must be safe.
fn off_keeps_live_and_kills_pending(observed: bool) {
    let f = fixture(manage());
    f.set(&f.a, true).unwrap();
    let first = SpaceScope::new("boot", &f.a, "session").unwrap();
    let reconnected = SpaceScope::new("boot", &f.a, "session-after-reconnect").unwrap();
    let mut registry = Registry::new();

    let on = view(&f, &first);
    let live = registry
        .reserve_batch(&on, ask("live", "live tab"))
        .unwrap();
    registry
        .decide_approval(&on, &live.approval_id, ApprovalDecision::Allow)
        .unwrap();
    let member = &live.members[0].member_id;
    let start = registry
        .begin_member(&on, &live.batch_id, member, |_| true)
        .unwrap();
    let bound = SpawnOutcome::Started(SpawnBinding {
        pane_id: "1".into(),
        pty_instance_id: "7".into(),
        pty_generation: 7,
        boot_id: Some("boot".into()),
        provider_session_id: None,
    });
    let record = registry
        .finish_spawn(&on, &live.batch_id, member, bound)
        .unwrap();
    assert_eq!(record.status, MemberStatus::Started);
    let pending = registry
        .reserve_batch(&on, ask("pending", "pending tab"))
        .unwrap();

    f.set(&f.a, false).unwrap();
    if observed {
        for scope in [&first, &reconnected] {
            let off = view(&f, scope);
            for request in [ask("direct", "new tab"), ask("pending", "pending tab")] {
                assert_eq!(
                    registry.reserve_batch(&off, request),
                    Err(RegistryError::OrchestrationOff)
                );
            }
            assert!(registry
                .decide_approval(&off, &pending.approval_id, ApprovalDecision::Allow)
                .is_err());
            assert_eq!(
                registry.begin_member(
                    &off,
                    &pending.batch_id,
                    &pending.members[0].member_id,
                    |_| true
                ),
                Err(RegistryError::OrchestrationOff)
            );
        }
    }

    f.set(&f.a, true).unwrap();
    assert_eq!(f.stored(&f.a), at(true, 3));
    for (scope, refusal) in [
        (&first, RegistryError::StaleContext),
        (&reconnected, RegistryError::SessionMismatch),
    ] {
        let again = view(&f, scope);
        assert_eq!(
            registry.decide_approval(&again, &pending.approval_id, ApprovalDecision::Allow),
            Err(refusal)
        );
        assert_eq!(
            registry.reserve_batch(&again, ask("pending", "pending tab")),
            Err(refusal)
        );
        assert_eq!(
            registry.begin_member(
                &again,
                &pending.batch_id,
                &pending.members[0].member_id,
                |_| true
            ),
            Err(RegistryError::StaleContext)
        );
    }

    let again = view(&f, &first);
    // The live run still owns its tab name; the dead request does not.
    assert_eq!(
        registry.reserve_batch(&again, ask("clash", "live tab")),
        Err(RegistryError::AmbiguousTab)
    );
    let fresh = registry
        .reserve_batch(&again, ask("fresh", "pending tab"))
        .unwrap();
    assert_ne!(fresh.approval_id, pending.approval_id);
    assert_eq!(registry.record_exit(&again, &start.run_id, "7"), Ok(()));
}

#[test]
fn off_keeps_live_worker_and_on_never_revives_pending_approval() {
    off_keeps_live_and_kills_pending(true);
}

#[test]
fn quick_off_on_unseen_by_registry_still_kills_pending_approval() {
    off_keeps_live_and_kills_pending(false);
}

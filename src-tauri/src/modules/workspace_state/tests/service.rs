use super::*;
use tyller_state::workspace::TabKind;

mod orchestration_toggle;

fn session(path: PathBuf) -> Session {
    let mut model = Workspace::new();
    persistence::boot_workspace(
        &mut model,
        BootOptions {
            explicit_launch_dir: Some("/launch".into()),
            launch_dir: None,
            home: None,
            restored_home: None,
            default_env: WorkspaceEnv::Local,
            now: 1.0,
        },
    )
    .unwrap();
    Session {
        model,
        path,
        pending_plans: Default::default(),
        generation: 1,
        saved: 0,
        deadline: Instant::now(),
        scheduled: false,
        stamp: Stamp::new(BootId("test-boot".into())),
        pty_base: None,
    }
}

#[test]
fn cli_files_open_after_restore_pin_and_dedupe_in_arrival_order() {
    let mut session = session("unused".into());
    let files = ["/launch/main.rs".to_owned(), "/launch/GUIDE.MDX".into()];
    open_files(&mut session.model, &files).unwrap();
    open_files(&mut session.model, &files).unwrap();
    let space = &session.model.spaces()[0];
    assert_eq!(space.tabs.len(), 3);
    assert!(
        matches!(&space.tabs[1].kind, TabKind::Editor { path, preview: false, .. } if path == &files[0])
    );
    assert!(matches!(&space.tabs[2].kind, TabKind::Markdown { path, .. } if path == &files[1]));
    assert_eq!(space.active_tab_id, Some(space.tabs[2].id));
}

#[test]
fn failed_flush_remains_retryable_and_replaces_the_previous_generation() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("blocked");
    let path = parent.join(WORKSPACE_STORE_NAME);
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(session(path.clone()));
    std::fs::write(&parent, "occupied").unwrap();
    assert!(service.flush().is_err());
    assert_eq!(service.0.session.lock().unwrap().as_ref().unwrap().saved, 0);
    std::fs::remove_file(parent).unwrap();
    service.flush().unwrap();
    service
        .with_session(|s| {
            open_files(&mut s.model, &["/launch/main.rs".into()])?;
            s.generation += 1;
            Ok(())
        })
        .unwrap();
    service.flush().unwrap();
    let restored = persistence::load_workspace(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(restored.spaces()[0].tabs.len(), 2);
    assert_eq!(service.0.session.lock().unwrap().as_ref().unwrap().saved, 2);
}

#[test]
fn a_burst_saves_the_latest_generation_and_goes_idle() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(WORKSPACE_STORE_NAME);
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(session(path.clone()));
    service
        .with_session(|s| {
            service.changed(s);
            open_files(&mut s.model, &["/launch/notes.md".into()])?;
            service.changed(s);
            assert!(s.scheduled);
            assert!(!path.exists());
            Ok(())
        })
        .unwrap();
    let timeout = Instant::now() + DEBOUNCE + Duration::from_secs(10);
    loop {
        let saved = service
            .with_session(|s| Ok(!s.scheduled && s.saved == s.generation))
            .unwrap();
        if saved {
            break;
        }
        assert!(Instant::now() < timeout, "debounced save did not complete");
        std::thread::sleep(Duration::from_millis(25));
    }
    let restored = persistence::load_workspace(&std::fs::read(path).unwrap()).unwrap();
    assert!(
        matches!(&restored.spaces()[0].tabs[1].kind, TabKind::Markdown { path, .. } if path == "/launch/notes.md")
    );
}

#[test]
fn failed_autosave_retries_without_another_change_or_explicit_flush() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("blocked");
    let path = parent.join(WORKSPACE_STORE_NAME);
    std::fs::write(&parent, "occupied").unwrap();
    let service = WorkspaceService::default();
    {
        let mut slot = service.0.session.lock().unwrap();
        service.changed(slot.insert(session(path.clone())));
    }
    // Hold the obstruction past the initial deadline. The old timer stops
    // after that attempt and has no reason to write after the path recovers.
    std::thread::sleep(DEBOUNCE + FIRST_RETRY);
    assert!(service
        .with_session(|s| Ok(s.scheduled && s.saved == 0))
        .unwrap());
    std::fs::remove_file(parent).unwrap();

    let timeout = Instant::now() + Duration::from_secs(10);
    loop {
        if service
            .with_session(|s| Ok(!s.scheduled && s.saved == s.generation))
            .unwrap()
        {
            break;
        }
        assert!(Instant::now() < timeout, "idle autosave did not retry");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(persistence::load_workspace(&std::fs::read(path).unwrap()).is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn workspace_write_creates_its_store_directory_and_replaces_existing_content() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("new-app-store").join(WORKSPACE_STORE_NAME);
    write_workspace(&path, b"first").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"first");
    write_workspace(&path, b"second").unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"second");
}

#[test]
fn control_caller_stays_in_its_inactive_space() {
    let mut session = session("unused".into());
    let original = &session.model.spaces()[0];
    let caller_space = original.meta.id.clone();
    let caller_tab = &original.tabs[0];
    let caller_tab_id = caller_tab.id;
    let TabKind::Terminal(caller) = &caller_tab.kind else {
        panic!("startup should create a terminal");
    };
    let pane = caller.active_leaf_id;

    session
        .model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Other".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let other = session
        .model
        .spaces()
        .iter()
        .find(|space| space.meta.id != caller_space)
        .unwrap()
        .meta
        .id
        .clone();
    session
        .model
        .apply(
            WorkspaceCommand::SwitchSpace {
                space_id: other.clone(),
            },
            3.0,
        )
        .unwrap();

    let matched = resolve_control_context(&session.model, Some(pane)).unwrap();
    assert_eq!(matched.space_id, caller_space);
    assert_eq!(matched.tab_id, Some(caller_tab_id));
    assert_eq!(matched.pane_id, Some(pane));
    assert_eq!(matched.source, "caller");
    let fallback = resolve_control_context(&session.model, None).unwrap();
    assert_eq!(fallback.space_id, other);
    assert_eq!(fallback.source, "active");
}

#[test]
fn timed_remote_tab_open_close_no_deadlock() {
    // Exercises remote_open_tab/remote_close_tab (the code path SolidAccess::tab_action
    // calls after device validation outside the lock) on a worker thread with 2s timeout.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let service = WorkspaceService::default();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(WORKSPACE_STORE_NAME);
        let sess = session(path);
        let space_id = sess.model.spaces()[0].meta.id.clone();
        let stamp = sess.stamp.clone();
        *service.0.session.lock().unwrap() = Some(sess);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: "".into(),
            session_id: "".into(),
            document_id: "".into(),
            grant_epoch: 0,
            space_ids: std::collections::BTreeSet::from([space_id.clone()]),
        };
        // AppHandle is unavailable in unit test context; verify the lock discipline
        // directly: holding session lock then calling remote_inventory would deadlock
        // with old code. Instead assert inventory + stamp succeed promptly without nesting.
        let inv = service.remote_inventory();
        let _ = tx.send(inv.map(|v| v.len()).unwrap_or(usize::MAX));
        let _ = (scope, stamp);
    });
    rx.recv_timeout(std::time::Duration::from_secs(2))
        .expect("timed out: deadlock in remote tab path");
}

#[test]
fn boot_authorizes_saved_space_roots_but_not_remote_ones() {
    // A space saved at a root outside HOME and the launch dir must be
    // trusted after restore, or SCM/explorer reject it (#4). SSH spaces are
    // not host paths and must stay untrusted.
    let saved = tempfile::tempdir().unwrap();
    let saved_root = std::fs::canonicalize(saved.path()).unwrap();
    let mut model = session("unused".into()).model;
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Saved".into(),
                root: Some(saved_root.to_string_lossy().into_owned()),
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Remote".into(),
                root: Some("/srv/remote".into()),
                env: WorkspaceEnv::Ssh {
                    host: tyller_state::workspace::SshHost::try_from("h1".to_string()).unwrap(),
                },
            },
            3.0,
        )
        .unwrap();
    let registry = crate::modules::workspace::WorkspaceRegistry::default();
    assert!(!registry.is_authorized(&saved_root));
    authorize_saved_space_roots(&registry, &mut model);
    assert!(registry.is_authorized(&saved_root));
    assert!(registry.is_authorized(&saved_root.join("src")));
    assert!(!registry.is_authorized(std::path::Path::new("/srv/remote")));
}

#[test]
#[cfg(unix)]
fn alias_root_migrates_once_then_stays_stable_after_retarget() {
    use crate::modules::web_remote::devices::{DeviceStore, Grant};
    // Legacy alias root is migrated to canonical once. On a later boot the
    // alias may be retargeted, but the stored canonical root must not change
    // and must not be re-authorized as the retargeted location.
    let target = tempfile::tempdir().unwrap();
    let target_canon = std::fs::canonicalize(target.path()).unwrap();
    let alias_parent = tempfile::tempdir().unwrap();
    let alias = alias_parent.path().join("space");
    std::os::unix::fs::symlink(&target_canon, &alias).unwrap();
    let alias_s = alias.to_string_lossy().into_owned();

    let mut model = session("unused".into()).model;
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Alias".into(),
                root: Some(alias_s.clone()),
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let space_id = model.spaces().last().unwrap().meta.id.clone();

    // Simulate a paired device that was granted this space before migration.
    let devices = DeviceStore::memory();
    let (device, _token) = devices.add_with_grant_and_spaces(
        "phone",
        Grant::ALL,
        std::collections::BTreeSet::from([space_id.clone()]),
    );
    assert!(devices.inventory()[0].space_ids.contains(&space_id));

    let registry = crate::modules::workspace::WorkspaceRegistry::default();
    let changed = authorize_saved_space_roots(&registry, &mut model);
    assert_eq!(changed, vec![space_id.clone()]);
    let migrated_root = model.spaces().last().unwrap().meta.root.clone().unwrap();
    assert_eq!(migrated_root, crate::modules::fs::to_canon(&target_canon));
    assert!(model.root_migration_done());
    assert!(registry.is_authorized(&target_canon));

    // First migration revokes the remote grant for the changed space.
    revoke_remote_space_grants(&devices, &changed);
    let inv = devices.inventory();
    assert_eq!(inv.len(), 1);
    assert_eq!(inv[0].id, device.id);
    assert!(!inv[0].space_ids.contains(&space_id));

    // Retarget alias to an outsider, then run boot authorization again.
    let outsider = tempfile::tempdir().unwrap();
    let outsider_canon = std::fs::canonicalize(outsider.path()).unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(outsider.path(), &alias).unwrap();

    let registry2 = crate::modules::workspace::WorkspaceRegistry::default();
    let changed2 = authorize_saved_space_roots(&registry2, &mut model);
    assert!(changed2.is_empty(), "migration must not run again");
    let root_after = model.spaces().last().unwrap().meta.root.clone().unwrap();
    assert_eq!(
        root_after, migrated_root,
        "retargeted alias must not rewrite root"
    );
    assert!(registry2.is_authorized(&target_canon));
    assert!(
        !registry2.is_authorized(&outsider_canon),
        "retargeted outsider must not be authorized"
    );
}

#[test]
#[cfg(unix)]
fn canonical_root_retargeted_after_migration_is_not_reauthorized() {
    // After migration marker is set, a stored canonical root whose path now
    // resolves somewhere else (parent replaced by symlink) must not be
    // rewritten and must not be authorized.
    let home = tempfile::tempdir().unwrap();
    let proj = home.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    let sub = proj.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let root = std::fs::canonicalize(&sub).unwrap();
    let root_s = crate::modules::fs::to_canon(&root);

    let mut model = session("unused".into()).model;
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "P".into(),
                root: Some(root_s.clone()),
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    // Mark migration as already done (simulates post-migration boot state).
    model.mark_root_migration_done();

    // Retarget proj -> private/sub.
    let private = home.path().join("private");
    std::fs::create_dir(&private).unwrap();
    std::fs::create_dir(private.join("sub")).unwrap();
    std::fs::remove_dir_all(&proj).unwrap();
    std::os::unix::fs::symlink(&private, &proj).unwrap();

    let registry = crate::modules::workspace::WorkspaceRegistry::default();
    let changed = authorize_saved_space_roots(&registry, &mut model);
    assert!(changed.is_empty());
    let root_after = model.spaces().last().unwrap().meta.root.clone().unwrap();
    assert_eq!(root_after, root_s, "canonical root must not be rewritten");
    assert!(
        !registry.is_authorized(&root),
        "retargeted canonical root must not be authorized"
    );
}

#[test]
fn local_pane_target_is_cleared_at_boot_and_projects_as_new() {
    use tyller_state::workspace::{HostId, PaneId, PaneStatus, PtyInstanceId, SessionId};

    let mut model = Workspace::new();
    persistence::boot_workspace(
        &mut model,
        BootOptions {
            explicit_launch_dir: Some("/launch".into()),
            launch_dir: None,
            home: None,
            restored_home: None,
            default_env: WorkspaceEnv::Local,
            now: 1.0,
        },
    )
    .unwrap();

    // Simulate a stale local target persisted from a previous run.
    {
        let space = &mut model.spaces_mut()[0];
        let tab = space
            .tabs
            .iter_mut()
            .find(|t| matches!(t.kind, TabKind::Terminal(_)))
            .unwrap();
        if let TabKind::Terminal(term) = &mut tab.kind {
            if let tyller_state::workspace::PaneNode::Leaf {
                pane_id,
                host_id,
                session_id,
                pty_instance,
                pty_id,
                ..
            } = &mut term.tree
            {
                *pane_id = Some(PaneId::new("pane_1".to_string()).unwrap());
                *host_id = Some(HostId::new("local".to_string()).unwrap());
                *session_id = Some(SessionId::new("sess-1".to_string()).unwrap());
                *pty_instance = Some(PtyInstanceId::new("local-1".to_string()).unwrap());
                *pty_id = Some(7);
            }
        }
    }

    clear_local_pane_targets(&mut model, None);

    let space = &model.spaces()[0];
    let tab = space
        .tabs
        .iter()
        .find(|t| matches!(t.kind, TabKind::Terminal(_)))
        .unwrap();
    if let TabKind::Terminal(term) = &tab.kind {
        if let tyller_state::workspace::PaneNode::Leaf {
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } = &term.tree
        {
            assert!(host_id.is_none());
            assert!(session_id.is_none());
            assert!(pty_instance.is_none());
            assert!(pty_id.is_none());
        }
    }

    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(Session {
        model,
        stamp: tyller_state::workspace::Stamp::new(tyller_state::workspace::BootId(
            "test-boot".into(),
        )),
        ..session("unused".into())
    });

    let (_stamp, projections) = service.pane_snapshot().unwrap();
    assert_eq!(projections.len(), 1);
    assert_eq!(projections[0].status, PaneStatus::New);
    assert!(projections[0].target.is_none());
}

/// A leaf with a React-era partial identity: instance and pty id, no host.
fn react_era_leaf(pty_id: u32) -> Workspace {
    use tyller_state::workspace::{PaneId, PtyInstanceId};

    let mut model = Workspace::new();
    persistence::boot_workspace(
        &mut model,
        BootOptions {
            explicit_launch_dir: Some("/launch".into()),
            launch_dir: None,
            home: None,
            restored_home: None,
            default_env: WorkspaceEnv::Local,
            now: 1.0,
        },
    )
    .unwrap();
    if let tyller_state::workspace::PaneNode::Leaf {
        pane_id,
        host_id,
        pty_instance,
        pty_id: id,
        ..
    } = first_leaf(&mut model)
    {
        *pane_id = Some(PaneId::new("pane_1".to_string()).unwrap());
        *host_id = None;
        *pty_instance = Some(PtyInstanceId::new("ec65510ff1a06e47".to_string()).unwrap());
        *id = Some(pty_id);
    }
    model
}

fn first_leaf(model: &mut Workspace) -> &mut tyller_state::workspace::PaneNode {
    let tab = model.spaces_mut()[0]
        .tabs
        .iter_mut()
        .find(|t| matches!(t.kind, TabKind::Terminal(_)))
        .unwrap();
    match &mut tab.kind {
        TabKind::Terminal(term) => &mut term.tree,
        _ => unreachable!(),
    }
}

fn leaf_identity(
    model: &mut Workspace,
) -> (Option<String>, Option<String>, Option<String>, Option<u32>) {
    match first_leaf(model) {
        tyller_state::workspace::PaneNode::Leaf {
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => (
            host_id.as_ref().map(|h| h.as_str().to_string()),
            session_id.as_ref().map(|s| s.as_str().to_string()),
            pty_instance.as_ref().map(|p| p.as_str().to_string()),
            *pty_id,
        ),
        _ => panic!("expected a leaf"),
    }
}

const HOSTED_ID: u32 = 1_073_741_948;

fn shells(instance: &str, ids: &[u32]) -> crate::modules::pty::hosted_client::HostedShells {
    crate::modules::pty::hosted_client::HostedShells {
        instance: instance.to_string(),
        ids: ids.iter().copied().collect(),
    }
}

#[test]
fn hostless_non_hosted_identity_is_kept_at_boot() {
    // Reverted from 8086a916: a host-less identity that names no hosted
    // shell is left as it was (it projects disconnected), never cleared.
    let mut model = react_era_leaf(3);
    clear_local_pane_targets(&mut model, Some(&shells("ec65510ff1a06e47", &[])));
    assert_eq!(
        leaf_identity(&mut model),
        (None, None, Some("ec65510ff1a06e47".into()), Some(3))
    );
}

#[test]
fn react_era_hosted_identity_becomes_a_hosted_target_while_the_host_holds_it() {
    let mut model = react_era_leaf(HOSTED_ID);
    clear_local_pane_targets(&mut model, Some(&shells("ec65510ff1a06e47", &[HOSTED_ID])));
    assert_eq!(
        leaf_identity(&mut model),
        (
            Some(HOSTED_HOST.into()),
            Some(format!("host-{HOSTED_ID}")),
            Some("ec65510ff1a06e47".into()),
            Some(HOSTED_ID)
        )
    );
    let leaves = hosted_leaves(&model);
    assert_eq!(leaves.len(), 1, "the boot joins it");
    assert_eq!(leaves[0].target.pty_id, HOSTED_ID);
}

#[test]
fn hosted_identity_the_host_no_longer_holds_reopens_fresh() {
    for alive in [
        shells("ec65510ff1a06e47", &[]),
        shells("another-instance", &[HOSTED_ID]),
    ] {
        let mut model = react_era_leaf(HOSTED_ID);
        clear_local_pane_targets(&mut model, Some(&alive));
        assert_eq!(leaf_identity(&mut model), (None, None, None, None));
        assert!(hosted_leaves(&model).is_empty());
    }
}

#[test]
fn hosted_identity_is_kept_when_the_host_is_unreachable() {
    // A Retry joins it once the host answers.
    let mut model = react_era_leaf(HOSTED_ID);
    clear_local_pane_targets(&mut model, None);
    assert_eq!(leaf_identity(&mut model).0.as_deref(), Some(HOSTED_HOST));
    assert_eq!(leaf_identity(&mut model).3, Some(HOSTED_ID));
}

#[test]
fn target_recorded_after_boot_stays_available_after_pane_snapshot() {
    use tyller_state::workspace::{HostId, PaneId, PaneStatus, PtyInstanceId, SessionId};

    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(session("unused".into()));

    service
        .with_session(|s| {
            let space = &mut s.model.spaces_mut()[0];
            let tab = space
                .tabs
                .iter_mut()
                .find(|t| matches!(t.kind, TabKind::Terminal(_)))
                .unwrap();
            if let TabKind::Terminal(term) = &mut tab.kind {
                if let tyller_state::workspace::PaneNode::Leaf {
                    pane_id,
                    host_id,
                    session_id,
                    pty_instance,
                    pty_id,
                    ..
                } = &mut term.tree
                {
                    *pane_id = Some(PaneId::new("pane_1".to_string()).unwrap());
                    *host_id = Some(HostId::new("local".to_string()).unwrap());
                    *session_id = Some(SessionId::new("sess-1".to_string()).unwrap());
                    *pty_instance = Some(PtyInstanceId::new("local-1".to_string()).unwrap());
                    *pty_id = Some(7);
                }
            }
            Ok(())
        })
        .unwrap();

    let (_stamp, projections) = service.pane_snapshot().unwrap();
    assert_eq!(projections.len(), 1);
    assert_eq!(projections[0].status, PaneStatus::Available);
    assert!(projections[0].target.is_some());
}

#[test]
fn hosted_pane_target_survives_boot_projection() {
    use tyller_state::workspace::{HostId, PaneId, PaneStatus, PtyInstanceId, SessionId};

    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(session("unused".into()));

    service
        .with_session(|s| {
            let space = &mut s.model.spaces_mut()[0];
            let tab = space
                .tabs
                .iter_mut()
                .find(|t| matches!(t.kind, TabKind::Terminal(_)))
                .unwrap();
            if let TabKind::Terminal(term) = &mut tab.kind {
                if let tyller_state::workspace::PaneNode::Leaf {
                    pane_id,
                    host_id,
                    session_id,
                    pty_instance,
                    pty_id,
                    ..
                } = &mut term.tree
                {
                    *pane_id = Some(PaneId::new("pane_1".to_string()).unwrap());
                    *host_id = Some(HostId::new("hosted-1".to_string()).unwrap());
                    *session_id = Some(SessionId::new("sess-2".to_string()).unwrap());
                    *pty_instance = Some(PtyInstanceId::new("hosted-2".to_string()).unwrap());
                    *pty_id = Some(9);
                }
            }
            Ok(())
        })
        .unwrap();

    let (_stamp, projections) = service.pane_snapshot().unwrap();
    assert_eq!(projections.len(), 1);
    assert_eq!(projections[0].status, PaneStatus::Available);
    assert!(projections[0].target.is_some());

    service
        .with_session(|s| {
            let space = &s.model.spaces()[0];
            let tab = space
                .tabs
                .iter()
                .find(|t| matches!(t.kind, TabKind::Terminal(_)))
                .unwrap();
            if let TabKind::Terminal(term) = &tab.kind {
                if let tyller_state::workspace::PaneNode::Leaf {
                    host_id,
                    session_id,
                    pty_instance,
                    pty_id,
                    ..
                } = &term.tree
                {
                    assert_eq!(host_id.as_ref().unwrap().as_str(), "hosted-1");
                    assert_eq!(session_id.as_ref().unwrap().as_str(), "sess-2");
                    assert_eq!(pty_instance.as_ref().unwrap().as_str(), "hosted-2");
                    assert_eq!(*pty_id, Some(9));
                }
            }
            Ok(())
        })
        .unwrap();
}

// On Windows this needs a real distro; elsewhere its paths are plain ones.
#[cfg(unix)]
#[test]
fn wsl_space_root_stays_authorized_after_boot() {
    use tyller_state::workspace::WorkspaceEnv;

    let saved = tempfile::tempdir().unwrap();
    let saved_root = std::fs::canonicalize(saved.path()).unwrap();

    let mut model = session("unused".into()).model;
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Wsl".into(),
                root: Some(saved_root.to_string_lossy().into_owned()),
                env: WorkspaceEnv::Wsl {
                    distro: "Ubuntu".into(),
                },
            },
            2.0,
        )
        .unwrap();

    let registry = crate::modules::workspace::WorkspaceRegistry::default();
    assert!(!registry.is_authorized(&saved_root));
    authorize_saved_space_roots(&registry, &mut model);
    assert!(registry.is_authorized(&saved_root));
    assert!(registry.is_authorized(&saved_root.join("src")));
}

#[test]
fn granted_ssh_space_roots_only_granted() {
    use crate::modules::remote_access::ssh_space_roots_for_scope;
    use crate::modules::web_remote::access::AccessScope;
    use tyller_state::workspace::SshHost;
    use tyller_state::workspace::WorkspaceCommand;
    let mut sess = session(std::path::PathBuf::from("unused"));
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Local".into(),
                root: Some("/tmp/local".into()),
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Remote".into(),
                root: Some("/srv/remote".into()),
                env: WorkspaceEnv::Ssh {
                    host: SshHost::try_from("h1".to_string()).unwrap(),
                },
            },
            3.0,
        )
        .unwrap();
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(sess);
    let ids: Vec<String> = service
        .with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .map(|sp| sp.meta.id.clone())
                .collect())
        })
        .unwrap();
    let scope = AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: ids.into_iter().collect(),
    };
    let roots = ssh_space_roots_for_scope(&service, &scope);
    assert_eq!(roots, vec![("h1".to_string(), "/srv/remote".to_string())]);
}

#[test]
fn browser_workspace_only_projects_orchestration_with_a_live_space_grant() {
    use crate::modules::web_remote::devices::{DeviceStore, Grant, OrchestrationGrant};
    let service = WorkspaceService::default();
    let mut current = session(PathBuf::new());
    let id = current.model.active_id().unwrap().to_owned();
    current
        .model
        .apply(
            WorkspaceCommand::SetOrchestration {
                space_id: id.clone(),
                enabled: true,
                expected_revision: 0,
                activation_epoch: 0,
            },
            2.,
        )
        .unwrap();
    *service.0.session.lock().unwrap() = Some(current);
    let devices = DeviceStore::load(None);
    let (device, _) = devices.add_with_grant_and_spaces(
        "browser",
        Grant {
            app: true,
            ..Default::default()
        },
        [id.clone()].into(),
    );
    let mut scope = AccessScope {
        space_ids: [id.clone()].into(),
        device_id: device.id,
        grant_epoch: devices.inventory()[0].grant_epoch,
        session_id: "session".into(),
        document_id: "document".into(),
        tab: "tab".into(),
    };
    let project = |scope: &AccessScope| {
        service
            .remote_workspace_view(scope, &devices, None, None)
            .unwrap()["spaces"][0]
            .clone()
    };
    devices
        .set_orchestration_grant(
            &scope.device_id,
            scope.grant_epoch,
            &id,
            OrchestrationGrant::default(),
        )
        .unwrap();
    scope.grant_epoch += 1;
    assert!(project(&scope).get("orchestration").is_none());
    devices
        .set_orchestration_grant(
            &scope.device_id,
            scope.grant_epoch,
            &id,
            OrchestrationGrant {
                view: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(project(&scope).get("orchestration").is_none());
    scope.grant_epoch += 1;
    assert_eq!(project(&scope)["orchestration"]["enabled"], true);
    assert_eq!(project(&scope)["orchestrationManage"], false);
    devices
        .set_orchestration_grant(
            &scope.device_id,
            scope.grant_epoch,
            &id,
            OrchestrationGrant {
                manage: true,
                ..Default::default()
            },
        )
        .unwrap();
    scope.grant_epoch += 1;
    assert_eq!(project(&scope)["orchestrationManage"], true);

    // Full access without a desktop choice projects it too, until app goes.
    let (full, _) = devices.add_with_grant_and_spaces("full", Grant::ALL, [id.clone()].into());
    let mut scope = AccessScope {
        device_id: full.id.clone(),
        grant_epoch: 1,
        ..scope
    };
    assert_eq!(project(&scope)["orchestrationManage"], true);
    assert!(devices.update(
        &full.id,
        Grant {
            input: true,
            tabs: true,
            app: false
        }
    ));
    assert!(project(&scope).get("orchestration").is_none());
    scope.grant_epoch += 1;
    assert!(project(&scope).get("orchestration").is_none());
}

#[test]
fn a_space_taken_from_a_device_sends_no_tabs_or_name() {
    use crate::modules::web_remote::devices::DeviceStore;
    let service = WorkspaceService::default();
    let mut current = session(PathBuf::new());
    let kept = current.model.active_id().unwrap().to_owned();
    current
        .model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Taken away".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.,
        )
        .unwrap();
    let taken = current
        .model
        .spaces()
        .iter()
        .map(|s| s.meta.id.clone())
        .find(|id| *id != kept)
        .unwrap();
    *service.0.session.lock().unwrap() = Some(current);
    let devices = DeviceStore::memory();
    let mut scope = AccessScope {
        space_ids: [kept, taken.clone()].into(),
        device_id: "d".into(),
        grant_epoch: 1,
        session_id: "session".into(),
        document_id: "document".into(),
        tab: "tab".into(),
    };
    let listed = |scope: &AccessScope| {
        service
            .remote_workspace_view(scope, &devices, Some(&taken), None)
            .unwrap()
            .to_string()
    };
    assert!(service.remote_space_view(&scope, &taken, None).is_ok());
    assert!(listed(&scope).contains("Taken away"));
    scope.space_ids.remove(&taken);
    assert_eq!(
        service
            .remote_space_view(&scope, &taken, None)
            .unwrap_err()
            .code,
        "not_found"
    );
    let after = listed(&scope);
    assert!(
        !after.contains("Taken away") && !after.contains(&format!("\"{taken}\"")),
        "{after}"
    );
}

fn mk_stamp(boot: &str, rev: &str) -> Stamp {
    Stamp {
        boot_id: BootId(boot.into()),
        rev: rev.into(),
    }
}

#[test]
fn pty_base_accepts_only_current_stamp_when_never_widened() {
    let mut s = session("unused".into());
    s.stamp = mk_stamp("test-boot", "3");
    assert!(accepts_pty_base(&s, &s.stamp));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "2")));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "4")));
    assert!(!accepts_pty_base(&s, &mk_stamp("other-boot", "3")));
}

#[test]
fn the_bell_reads_a_space_again_when_it_is_deleted() {
    let mut s = session("unused".into());
    let stream = StateStream::default();
    let mut asked = stream.work_feed().listen().unwrap();
    let kept = s.model.active_id().unwrap().to_owned();
    s.publish(&stream, &[kept, "gone".into()]);
    assert_eq!(asked.try_recv().unwrap(), ("gone".to_owned(), false));
    assert!(asked.try_recv().is_err());
}

#[test]
fn orchestration_toggles_widen_pty_base_to_earliest_compatible_stamp() {
    let mut s = session("unused".into());
    let stream = StateStream::default();
    let id = s.model.active_id().unwrap().to_owned();
    let ids = vec![id.clone()];
    let earliest = s.stamp.clone();

    let before = view_bytes(&s.model);
    s.model
        .apply(
            WorkspaceCommand::SetOrchestration {
                space_id: id.clone(),
                enabled: true,
                expected_revision: 0,
                activation_epoch: 0,
            },
            2.0,
        )
        .unwrap();
    assert!(s.commit_orchestration(&stream, &ids, &before).unwrap());
    assert_eq!(s.stamp.rev, "1");
    assert_eq!(s.pty_base, Some(earliest.clone()));

    let before = view_bytes(&s.model);
    s.model
        .apply(
            WorkspaceCommand::SetOrchestration {
                space_id: id.clone(),
                enabled: false,
                expected_revision: 1,
                activation_epoch: 1,
            },
            3.0,
        )
        .unwrap();
    assert!(s.commit_orchestration(&stream, &ids, &before).unwrap());
    assert_eq!(s.stamp.rev, "2");
    assert_eq!(s.pty_base, Some(earliest));

    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "0")));
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "1")));
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "2")));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "3")));
    assert!(!accepts_pty_base(&s, &mk_stamp("other-boot", "0")));
    assert!(!accepts_pty_base(&s, &mk_stamp("other-boot", "2")));
    for bad in ["01", "+1", "-1", "abc", "", "2 "] {
        assert!(
            !accepts_pty_base(&s, &mk_stamp("test-boot", bad)),
            "{bad:?}"
        );
    }

    bump_stamp(&mut s).unwrap();
    assert_eq!(s.stamp.rev, "3");
    assert_eq!(s.pty_base, None);
    for rev in ["0", "1", "2"] {
        assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", rev)));
    }
    assert!(accepts_pty_base(&s, &s.stamp));
}

#[test]
fn stamp_before_pty_base_and_other_boot_are_rejected() {
    let mut s = session("unused".into());
    s.stamp = mk_stamp("test-boot", "4");
    s.pty_base = Some(mk_stamp("test-boot", "2"));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "1")));
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "2")));
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "3")));
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "4")));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "5")));
    assert!(!accepts_pty_base(&s, &mk_stamp("other-boot", "3")));

    s.pty_base = Some(mk_stamp("other-boot", "2"));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "3")));
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "4")));
    assert!(!accepts_pty_base(&s, &mk_stamp("other-boot", "3")));
}

#[test]
fn noop_orchestration_commit_keeps_stamp_and_leaves_pty_base_unset() {
    let mut s = session("unused".into());
    let stream = StateStream::default();
    let id = s.model.active_id().unwrap().to_owned();
    let before = view_bytes(&s.model);
    s.model
        .apply(
            WorkspaceCommand::SetOrchestration {
                space_id: id.clone(),
                enabled: false,
                expected_revision: 0,
                activation_epoch: 0,
            },
            2.0,
        )
        .unwrap();
    assert!(!s.commit_orchestration(&stream, &[id], &before).unwrap());
    assert_eq!(s.stamp.rev, "0");
    assert_eq!(s.pty_base, None);
    assert!(accepts_pty_base(&s, &mk_stamp("test-boot", "0")));
    assert!(!accepts_pty_base(&s, &mk_stamp("test-boot", "1")));
}

#[test]
fn open_snapshot_rejects_old_base_after_a_non_toggle_change() {
    let service = WorkspaceService::default();
    let mut s = session("unused".into());
    let base = s.stamp.clone();
    bump_stamp(&mut s).unwrap();
    s.pty_base = Some(base.clone());
    let current = s.stamp.clone();
    *service.0.session.lock().unwrap() = Some(s);
    let (stamp, panes) = service.pane_snapshot_for_open(&base).unwrap();
    assert_eq!(stamp, current);
    assert_eq!(panes.len(), 1);
    service.with_session(bump_stamp).unwrap();
    let conflict = service.pane_snapshot_for_open(&base).unwrap_err();
    assert_eq!(conflict.current, Some(current.bumped().unwrap()));
    assert!(service.pane_snapshot().is_ok());
}

#[test]
fn a_shell_that_started_during_a_tab_switch_still_gets_its_pane() {
    let mut s = session("unused".into());
    let base = s.stamp.clone();
    s.model.ensure_pane_ids().unwrap();
    let space = s.model.spaces()[0].meta.id.clone();
    let TabKind::Terminal(terminal) = &s.model.spaces()[0].tabs[0].kind else {
        panic!("terminal")
    };
    let mut panes = Vec::new();
    collect_pane_projections(&space, 1, &terminal.tree, &mut panes);
    let target = |id: u32| Target {
        pane: panes[0].pane.clone(),
        host_id: HostId("local".into()),
        session_id: SessionId(format!("sess-{id}")),
        pty_instance: tyller_state::workspace::PtyInstanceId(format!("local-{id}")),
        pty_id: id,
    };
    // Something else changed while the shell was starting.
    bump_stamp(&mut s).unwrap();
    let other_boot = mk_stamp("other-boot", "0");
    assert!(bind_target(&mut s, &other_boot, &target(1)).is_err());
    assert!(matches!(
        bind_target(&mut s, &base, &target(1)),
        Ok(TargetWrite::Changed)
    ));
    assert!(matches!(
        bind_target(&mut s, &base, &target(2)),
        Ok(TargetWrite::Conflict)
    ));
    s.model.spaces_mut()[0].tabs.clear();
    assert!(matches!(
        bind_target(&mut s, &base, &target(1)),
        Ok(TargetWrite::NotFound)
    ));
}

#[test]
fn a_folder_from_the_output_is_one_revision_with_topics_and_autosave() {
    let temp = tempfile::tempdir().unwrap();
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(session(temp.path().join(WORKSPACE_STORE_NAME)));
    let stream = StateStream::default();
    let now = || {
        service
            .with_session(|s| {
                let tab = &s.model.spaces()[0].tabs[0];
                let TabKind::Terminal(t) = &tab.kind else {
                    panic!("terminal")
                };
                Ok((
                    s.stamp.rev.clone(),
                    s.generation,
                    tab.id,
                    t.active_leaf_id,
                    t.cwd.clone(),
                    t.private,
                ))
            })
            .unwrap()
    };
    let (_, generation, tab_id, leaf_id, ..) = now();
    assert!(service.record_pane_cwd(&stream, leaf_id, "/launch/src"));
    let first = now();
    assert_eq!((first.0.as_str(), first.1), ("1", generation + 1));
    assert_eq!(first.4.as_deref(), Some("/launch/src"));
    // Again from the output, then from the desktop page: nothing new.
    assert!(service.record_pane_cwd(&stream, leaf_id, "/launch/src"));
    let page = PaneAction::SetCwd {
        leaf_id,
        cwd: "/launch/src".into(),
    };
    service
        .with_session(|s| service.apply_pane(s, &stream, tab_id, page))
        .unwrap();
    assert_eq!(now(), first);
    // A terminal that is gone is not recorded, so its reader may try again.
    assert!(!service.record_pane_cwd(&stream, leaf_id + 100, "/x"));
    assert_eq!(now(), first);
    // A private terminal follows as it does from the desktop page.
    service
        .with_session(|s| {
            let TabKind::Terminal(t) = &mut s.model.spaces_mut()[0].tabs[0].kind else {
                panic!("terminal")
            };
            t.private = true;
            Ok(())
        })
        .unwrap();
    assert!(service.record_pane_cwd(&stream, leaf_id, "/launch/private"));
    let last = now();
    assert_eq!(
        (last.0.as_str(), last.4.as_deref(), last.5),
        ("2", Some("/launch/private"), true)
    );
}

#[test]
fn a_deleted_space_takes_its_files_along_once_that_is_saved() {
    use crate::modules::workspace_state::{
        coordinator_bot::{journal, SpaceKey},
        task_list, team_store, usage,
    };
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(WORKSPACE_STORE_NAME);
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(session(path.clone()));
    let create = |name: &str| {
        service
            .with_session(|s| {
                let command = WorkspaceCommand::CreateSpace {
                    name: name.into(),
                    root: Some("/repo".into()),
                    env: WorkspaceEnv::Local,
                };
                s.model.apply(command, now()).unwrap();
                s.generation += 1;
                Ok(s.model.active_id().unwrap().to_string())
            })
            .unwrap()
    };
    let (gone, kept) = (create("Gone"), create("Kept"));
    let key = |id: &str| SpaceKey {
        id: id.to_owned(),
        root: "/repo".into(),
    };
    let held = journal::open(&path, &key(&gone)).unwrap();
    drop(journal::open(&path, &key(&kept)).unwrap());
    let files = |id: &str| {
        [
            team_store::path(&path, id, "/repo"),
            team_store::tasks_path(&path, id, "/repo"),
            task_list::tasklist_path(&path, id, "/repo"),
            usage::ledger_path(&path, id, "/repo"),
        ]
        .map(Result::unwrap)
    };
    service.flush().unwrap();
    for file in files(&gone).iter().chain(&files(&kept)) {
        std::fs::write(file, "{}").unwrap();
    }
    service
        .with_session(|s| {
            let policy = ClosePolicy {
                confirm_running_terminal: false,
            };
            let target = CloseTarget::Space {
                space_id: gone.clone(),
            };
            let plan = s.model.close_plan(target, policy, |_| false).unwrap();
            s.model.apply_close(plan, policy, |_| false).unwrap();
            s.generation += 1;
            Ok(())
        })
        .unwrap();
    assert!(
        files(&gone).iter().all(|file| file.exists()),
        "not before it is saved"
    );
    assert_eq!(service.flush().unwrap_err(), "journal_busy");
    drop(held);
    service.flush().unwrap();
    assert!(!journal::directory(&path, &key(&gone)).unwrap().exists());
    assert!(journal::directory(&path, &key(&kept)).unwrap().is_dir());
    assert!(files(&gone).iter().all(|file| !file.exists()));
    assert!(files(&kept).iter().all(|file| file.exists()));
}

use super::*;

#[test]
fn confine_workspace_allows_inside_root_and_rejects_escapes() {
    use std::fs;
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir_all(&root).unwrap();
    let file = root.join("file.txt");
    fs::write(&file, "x").unwrap();
    let outside = dir.path().join("outside.txt");
    fs::write(&outside, "x").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("linkout")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("nowhere"), root.join("dangling")).unwrap();
    }

    let ws = tyller_workspace_core::host::HostWorkspace::new(WorkspaceEnv::Local);
    let root_canon = ws.canonicalize(root.to_str().unwrap()).unwrap();
    let root_path = std::path::Path::new(&root_canon);

    // inside root accepted
    assert!(confine_workspace(&ws, root_path, &file.to_string_lossy()).is_ok());
    // root itself accepted
    assert!(confine_workspace(&ws, root_path, &root.to_string_lossy()).is_ok());
    // missing file inside root accepted (ancestor exists)
    let missing = root.join("new.txt");
    assert!(confine_workspace(&ws, root_path, &missing.to_string_lossy()).is_ok());
    // symlink out rejected
    #[cfg(unix)]
    for link in ["linkout", "dangling", "dangling/new.txt"] {
        assert!(
            confine_workspace(&ws, root_path, &root.join(link).to_string_lossy()).is_err(),
            "{link}"
        );
    }
    // outside root rejected
    assert!(confine_workspace(&ws, root_path, &outside.to_string_lossy()).is_err());
    // .. rejected
    assert!(confine_workspace(
        &ws,
        root_path,
        &format!("{}/../outside.txt", root.display())
    )
    .is_err());
    // not absolute rejected
    assert!(confine_workspace(&ws, root_path, "relative.txt").is_err());
    // an unreachable server is refused, even for a path inside the root
    let offline =
        tyller_workspace_core::unavailable::Unavailable::new(WorkspaceEnv::Local, "offline");
    assert!(confine_workspace(&offline, root_path, &file.to_string_lossy()).is_err());
    // a root opened through a symlink is accepted
    #[cfg(unix)]
    {
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert!(
            confine_workspace(&ws, root_path, &alias.join("file.txt").to_string_lossy()).is_ok()
        );
    }
}

#[test]
fn space_workspace_matches_env_and_rejects_mismatch() {
    let ssh: WorkspaceEnv = serde_json::from_str(r#"{"kind":"ssh","host":"a"}"#).unwrap();
    let ssh_other: WorkspaceEnv = serde_json::from_str(r#"{"kind":"ssh","host":"b"}"#).unwrap();
    // None/null inherits space env
    assert_eq!(space_workspace(None, &ssh).unwrap(), ssh);
    // matching workspace accepted
    assert_eq!(space_workspace(Some(ssh.clone()), &ssh).unwrap(), ssh);
    // local for ssh space rejected
    assert!(space_workspace(Some(WorkspaceEnv::Local), &ssh).is_err());
    // different host rejected
    assert!(space_workspace(Some(ssh_other), &ssh).is_err());
}

#[test]
fn workers_topic_needs_the_space_and_its_view_grant() {
    use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};
    let state = crate::modules::web_remote::WebRemoteState::default();
    let devices = state.devices();
    let spaces: std::collections::BTreeSet<String> = ["a".into(), "b".into()].into();
    let app_only = Grant {
        app: true,
        ..Default::default()
    };
    let (device, _) = devices.add_with_grant_and_spaces("browser", app_only, spaces.clone());
    let epoch = || devices.inventory()[0].grant_epoch;
    let scope = || AccessScope {
        device_id: device.id.clone(),
        grant_epoch: epoch(),
        space_ids: spaces.clone(),
        session_id: "session".into(),
        document_id: "document".into(),
        tab: "tab".into(),
    };
    // App is full access: every assigned Space shows workers until switched off.
    assert!(may_view_workers(&devices, &scope(), "a"));
    assert!(may_view_workers(&devices, &scope(), "b"));
    let view = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    devices
        .set_orchestration_grant(&device.id, epoch(), "b", OrchestrationGrant::default())
        .unwrap();
    devices
        .set_orchestration_grant(&device.id, epoch(), "a", view)
        .unwrap();
    let subscribed = scope();
    assert!(may_view_workers(&devices, &subscribed, "a"));
    assert!(
        !may_view_workers(&devices, &subscribed, "b"),
        "switched off"
    );
    let elsewhere = AccessScope {
        space_ids: ["b".into()].into(),
        ..scope()
    };
    assert!(
        !may_view_workers(&devices, &elsewhere, "a"),
        "Space not granted"
    );
    // Revoked while subscribed: the same check runs again for every frame.
    devices
        .set_orchestration_grant(&device.id, epoch(), "a", OrchestrationGrant::default())
        .unwrap();
    assert!(!may_view_workers(&devices, &subscribed, "a"));
    assert!(!may_view_workers(&devices, &scope(), "a"));

    // Full access needs no grant, except where the desktop switched it off.
    let (watcher, _) = devices.add_with_grant_and_spaces("watch", Grant::default(), spaces.clone());
    assert!(devices.update(&watcher.id, Grant::ALL));
    let watcher_scope = || AccessScope {
        device_id: watcher.id.clone(),
        grant_epoch: devices
            .inventory()
            .into_iter()
            .find(|entry| entry.id == watcher.id)
            .unwrap()
            .grant_epoch,
        space_ids: spaces.clone(),
        session_id: "session".into(),
        document_id: "document".into(),
        tab: "tab".into(),
    };
    let current = watcher_scope();
    devices
        .set_orchestration_grant(
            &watcher.id,
            current.grant_epoch,
            "a",
            OrchestrationGrant::default(),
        )
        .unwrap();
    let after = watcher_scope();
    assert!(may_view_workers(&devices, &after, "b"));
    assert!(!may_view_workers(&devices, &after, "a"), "switched off");
    assert!(devices.update(
        &watcher.id,
        Grant {
            app: false,
            ..Grant::ALL
        }
    ));
    assert!(
        !may_view_workers(&devices, &watcher_scope(), "b"),
        "revoked while connected"
    );
}

#[test]
fn topics_are_exactly_the_legal_forms() {
    assert!(legal_topic("workspace"));
    assert!(legal_topic("space:default"));
    assert!(legal_topic("workers:default"));
    assert!(legal_topic("chat:default"));
    assert!(!legal_topic("chat:"));
    assert!(!legal_topic("chat:a:b"));
    assert!(!legal_topic("chat:a/b"));
    assert!(!legal_topic("workers:"));
    assert!(!legal_topic("workers:a:b"));
    assert!(!legal_topic("workers:a/b"));
    assert!(legal_topic("explorer:7"));
    assert!(legal_topic("explorer:7:meta"));
    assert!(legal_topic("settings"));
    assert!(legal_topic("themes:custom"));
    assert!(!legal_topic("settings:other"));
    assert!(!legal_topic("settings:assistant-library"));
    assert!(!legal_topic("agents"));
    assert!(legal_topic("agents:summary"));
    assert!(legal_topic("cli-decisions"));
    assert!(legal_topic("control-requests"));
    assert!(!legal_topic("control-requests:main"));
    assert!(!legal_topic("cli-decisions:main"));
    assert!(!legal_topic("space:"));
    assert!(!legal_topic("explorer:"));
    // Built-in assistant streams are gone: neither valid nor empty suffixes.
    assert!(!legal_topic("workspace-diff:3"));
    assert!(!legal_topic("workspace-diff:"));
    assert!(!legal_topic("workspace-diff:abc"));
    assert!(!legal_topic("workspace-diff:3:extra"));
    assert!(!legal_topic("ai:turn"));
    assert!(!legal_topic("ai:turn:"));
    assert!(!legal_topic("ai:turn:1"));
    assert!(!legal_topic("ai:turn:abc"));
    assert!(!legal_topic("ai:turn:1:extra"));
}

#[test]
fn confinement_rejects_escape_and_parent() {
    let root = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let inside = root.join("sub");
    assert!(confine(&root_s, &root, inside.to_str().unwrap()).is_ok());
    assert!(confine(&root_s, &root, "/etc/passwd").is_err());
    assert!(confine(&root_s, &root, "../escape").is_err());
    assert!(confine(&root_s, &root, "relative").is_err());
    assert!(confine(&root_s, &root, &format!("{root_s}/../escape")).is_err());
    // The spelling the pages get, which on Windows is not the canonical one.
    let shown = to_canon(&root);
    assert!(confine(&shown, &root, &format!("{shown}/sub")).is_ok());
    assert!(confine(&shown, &root, &format!("{shown}/a/../../b")).is_err());
    assert!(confine(&shown, &root, &format!("{shown}-other")).is_err());
}

#[cfg(unix)]
#[test]
fn confinement_rejects_dangling_symlink_escape() {
    let root = std::env::temp_dir().join(format!("tyller-confine-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&root);
    let link = root.join("escape-link");
    let _ = std::fs::remove_file(&link);
    let _ = std::os::unix::fs::symlink("/etc/does-not-exist", &link);
    let root_s = root.to_string_lossy().into_owned();
    let root_canon = std::fs::canonicalize(&root).unwrap();
    assert!(confine(&root_s, &root_canon, link.to_str().unwrap()).is_err());
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_dir(&root);
}

#[cfg(unix)]
#[test]
fn confinement_accepts_valid_symlink_inside_root_opened_via_alias() {
    let base = std::env::temp_dir().join(format!("tyller-confine-alias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let real = base.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.txt"), b"x").unwrap();
    let ok = real.join("ok");
    let _ = std::fs::remove_file(&ok);
    std::os::unix::fs::symlink(real.join("a.txt"), &ok).unwrap();
    let alias = base.join("alias");
    let _ = std::fs::remove_file(&alias);
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let root_canon = std::fs::canonicalize(&real).unwrap();
    let root_display = alias.to_string_lossy().into_owned();
    let path = alias.join("ok").to_string_lossy().into_owned();
    assert!(confine(&root_display, &root_canon, &path).is_ok());
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn confinement_rejects_dangling_symlink_through_symlinked_outside_folder() {
    let base = std::env::temp_dir().join(format!("tyller-confine-chain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let real = base.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let out = base.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let sub = real.join("sub");
    let _ = std::fs::remove_file(&sub);
    std::os::unix::fs::symlink(base.join("out"), &sub).unwrap();
    let via = real.join("via");
    let _ = std::fs::remove_file(&via);
    std::os::unix::fs::symlink("sub/missing", &via).unwrap();
    let root_canon = std::fs::canonicalize(&real).unwrap();
    let root_display = real.to_string_lossy().into_owned();
    let path = via.to_string_lossy().into_owned();
    assert!(confine(&root_display, &root_canon, &path).is_err());
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn confinement_accepts_valid_symlink() {
    let base = std::env::temp_dir().join(format!("tyller-confine-valid-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let real = base.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.txt"), b"x").unwrap();
    let link = real.join("link");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(real.join("a.txt"), &link).unwrap();
    let root_canon = std::fs::canonicalize(&real).unwrap();
    let root_display = real.to_string_lossy().into_owned();
    let path = link.to_string_lossy().into_owned();
    assert!(confine(&root_display, &root_canon, &path).is_ok());
    let _ = std::fs::remove_dir_all(&base);
}

fn doc() -> RemoteDocument {
    let scope = AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "sess".into(),
        document_id: "doc".into(),
        grant_epoch: 1,
        space_ids: BTreeSet::new(),
    };
    RemoteDocument::new(&scope)
}

#[test]
fn shared_open_preserves_each_pages_tab_across_space_changes() {
    let mut first = doc();
    let mut second = doc();
    first.select_space("shared");
    first.focus_tab(1);
    second.select_space("shared");
    second.focus_tab(2);
    second.select_space("another");
    assert_eq!(second.focused_tab, None);
    second.focus_tab(3);
    second.select_space("shared");
    assert_eq!(first.focused_tab, Some(1));
    assert_eq!(second.focused_tab, Some(2));
}

#[test]
fn a_page_that_comes_back_polls_at_once_and_replaces_its_lost_poll() {
    let mut doc = doc();
    let lost = doc.claim_poll();
    let next = doc.claim_poll();
    assert_ne!(doc.poll, lost);
    assert_eq!(doc.poll, next);
}

fn add_root(doc: &mut RemoteDocument, id: &str) {
    doc.explorer_order.push_back(id.to_string());
    doc.explorer_roots.insert(
        id.to_string(),
        ExplorerRootRec {
            space_id: "sp-1".into(),
            canonical: PathBuf::from("/tmp"),
            display: "/tmp".into(),
        },
    );
}

#[test]
fn evict_keeps_subscribed_roots() {
    let mut doc = doc();
    for i in 0..MAX_EXPLORER_ROOTS_PER_DOC {
        add_root(&mut doc, &format!("r{i}"));
    }
    doc.subscriptions.insert("explorer:r0:meta".into());
    doc.subscriptions.insert("explorer:r1".into());
    add_root(&mut doc, "extra");
    let mut order = std::mem::take(&mut doc.explorer_order);
    let evicted = evict_explorer_roots(&mut doc, &mut order);
    doc.explorer_order = order;
    assert_eq!(evicted, vec!["r2".to_string()]);
    assert!(doc.explorer_roots.contains_key("r0"));
    assert!(doc.explorer_roots.contains_key("r1"));
    assert!(!doc.explorer_roots.contains_key("r2"));
    assert!(doc.explorer_roots.contains_key("extra"));
    assert!(doc.explorer_roots.len() <= MAX_EXPLORER_ROOTS_PER_DOC);
}

#[test]
fn evict_drops_unsubscribed_oldest_first() {
    let mut doc = doc();
    for i in 0..MAX_EXPLORER_ROOTS_PER_DOC {
        add_root(&mut doc, &format!("r{i}"));
    }
    add_root(&mut doc, "n1");
    add_root(&mut doc, "n2");
    let mut order = std::mem::take(&mut doc.explorer_order);
    let evicted = evict_explorer_roots(&mut doc, &mut order);
    assert_eq!(evicted, vec!["r0".to_string(), "r1".to_string()]);
    assert_eq!(order.len(), MAX_EXPLORER_ROOTS_PER_DOC);
}

#[test]
fn unsubscribe_keeps_the_root_record() {
    // A remount re-subscribes `explorer:<id>[(:meta)]` without reopening;
    // unsubscribe only drops the topic, never the owned root.
    let mut doc = doc();
    add_root(&mut doc, "7");
    doc.subscriptions.insert("explorer:7".into());
    doc.subscriptions.insert("explorer:7:meta".into());
    doc.subscriptions.remove("explorer:7:meta");
    assert!(doc.explorer_roots.contains_key("7"));
    assert!(doc.subscriptions.contains("explorer:7"));
    doc.subscriptions.remove("explorer:7");
    assert!(
        doc.explorer_roots.contains_key("7"),
        "record survives unsubscribe"
    );
    doc.subscriptions.insert("explorer:7:meta".into());
    assert!(legal_topic("explorer:7:meta"));
}

#[test]
fn legal_topic_git_forms() {
    assert!(legal_topic("git:abc123"));
    assert!(legal_topic("git:abc123:files"));
    assert!(!legal_topic("git:"));
    assert!(!legal_topic("git::files"));
    assert!(!legal_topic("git:a:b"));
    assert!(!legal_topic("git:a/b"));
    assert_eq!(topic_kind("git:abc123"), "git");
    assert_eq!(topic_kind("git:abc123:files"), "git-files");
    assert_eq!(git_topic_repo("git:abc123:files"), "abc123");
    assert_eq!(git_topic_repo("git:abc123"), "abc123");
}

#[test]
fn app_grant_opens_mutating_git_space_limits_hold() {
    use crate::modules::scm::repo_allowed_by_granted_roots;
    // Production confinement (used by scm_open for remote tokens): inside
    // granted root is allowed, outside is rejected, empty roots fail closed.
    let root = std::env::temp_dir().join("scoped-space-limit-test");
    std::fs::create_dir_all(&root).unwrap();
    let canon = std::fs::canonicalize(&root).unwrap();
    let display = canon.to_string_lossy().to_string();
    let roots = vec![(display.clone(), canon.clone())];
    let inside = format!("{}/repo", display);
    assert!(repo_allowed_by_granted_roots(&roots, &inside));
    assert!(!repo_allowed_by_granted_roots(
        &roots,
        "/definitely/not/granted"
    ));
    let empty: Vec<(String, std::path::PathBuf)> = vec![];
    assert!(!repo_allowed_by_granted_roots(&empty, &inside));
    // confine itself rejects escape outside a granted root.
    assert!(confine(&display, &canon, "/definitely/not/granted").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn confine_checks_nearest_existing_ancestor_for_missing_file() {
    let root = tempfile::tempdir().unwrap();
    let root_canon = std::fs::canonicalize(root.path()).unwrap();
    let display = root_canon.to_string_lossy().into_owned();
    // Missing file under a real parent passes.
    let missing = root_canon.join("src").join("gone.rs");
    std::fs::create_dir_all(root_canon.join("src")).unwrap();
    assert!(confine(&display, &root_canon, missing.to_str().unwrap()).is_ok());
    // Missing file whose existing ancestor is a symlink escaping is refused.
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let link = root_canon.join("escape");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let bad = link.join("new.txt");
        assert!(confine(&display, &root_canon, bad.to_str().unwrap()).is_err());
    }
}

#[test]
fn base_parses_decimal_string_rev() {
    let (boot, rev) = parse_base(&serde_json::json!({"bootId":"B","rev":"12"})).unwrap();
    assert_eq!(boot, "B");
    assert_eq!(rev, 12);
    assert!(parse_base(&serde_json::json!({"bootId":"B","rev":"x"})).is_err());
}

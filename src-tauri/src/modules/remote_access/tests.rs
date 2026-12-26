use super::*;
use std::future::Future;

#[cfg(unix)]
use std::os::unix::fs::symlink as create_test_dir_link;
#[cfg(windows)]
use std::os::windows::fs::symlink_dir as create_test_dir_link;

#[test]
fn only_the_granted_app_document_can_move_a_space_to_itself_or_main() {
    let scope = AccessScope {
        session_id: "s1".into(),
        device_id: "d1".into(),
        document_id: "doc1".into(),
        grant_epoch: 1,
        tab: "tab1".into(),
        space_ids: ["sp1".to_string()].into_iter().collect(),
    };
    let own = "remote-d1-tab1";
    for label in [own, "main"] {
        assert!(authorize_space_view(&scope, true, own, "sp1", label).is_ok());
        assert!(authorize_space_view(&scope, false, own, "sp1", label).is_err());
        assert!(authorize_space_view(&scope, true, own, "sp2", label).is_err());
    }
    for label in ["remote-d2-tab1", "remote-d1-tab2", "space-sp1"] {
        assert!(authorize_space_view(&scope, true, own, "sp1", label).is_err());
    }
    assert!(scoped::SCOPED_COMMANDS.contains(&"workspace_set_space_view"));
    for cmd in [
        "workspace_command",
        "workspace_pane",
        "host_detached",
        "host_stop_detached",
        "host_stop_all_detached",
        "host_reattach_detached",
        "mcp_config_diagnostics",
        "mcp_config_read",
        "mcp_config_save",
        "agent_usage_snapshot",
    ] {
        assert!(scoped::SCOPED_COMMANDS.contains(&cmd), "{cmd}");
    }
}

#[test]
fn cli_decision_touch_bumps_only_subscribed_doc() {
    use super::scoped::RemoteDocument;
    use crate::modules::web_remote::access::AccessScope;
    let scope = AccessScope {
        session_id: "s1".into(),
        device_id: "d1".into(),
        document_id: "doc1".into(),
        grant_epoch: 1,
        tab: "tab1".into(),
        space_ids: ["sp1".to_string()].into_iter().collect(),
    };
    let mut owner = RemoteDocument::new(&scope);
    owner.subscriptions.insert("cli-decisions".into());
    let mut other = RemoteDocument::new(&scope);
    other.subscriptions.insert("workspace".into());
    let owner_rev = owner.rev;
    let other_rev = other.rev;
    let mut docs = std::collections::HashMap::new();
    docs.insert("t1".into(), owner);
    docs.insert("t2".into(), other);
    assert!(super::bump_docs_for_topic(&mut docs, "cli-decisions"));
    assert!(docs["t1"].rev > owner_rev);
    assert_eq!(
        docs["t2"].rev, other_rev,
        "unrelated doc must not be bumped"
    );
    assert!(!super::bump_docs_for_topic(&mut docs, "other"));
}

#[test]
fn a_pty_is_streamed_only_as_the_target_it_was_opened_or_joined_as() {
    use tyller_state::workspace::{
        DurableSpaceId, HostId, PaneId, PaneKey, PtyInstanceId, SessionId, Target,
    };
    let target = |host: &str, session: &str, instance: &str, id: u32| Target {
        pane: PaneKey {
            space_id: DurableSpaceId("s".into()),
            pane_id: PaneId("pane_1".into()),
        },
        host_id: HostId(host.into()),
        session_id: SessionId(session.into()),
        pty_instance: PtyInstanceId(instance.into()),
        pty_id: id,
    };
    assert!(target_names_pty(
        &target("local", "sess-7", "local-7", 7),
        7
    ));
    assert!(!target_names_pty(
        &target("local", "sess-7", "local-7", 7),
        8
    ));
    let hosted = 1_073_741_948;
    assert!(target_names_pty(
        &target(
            "tyller-host",
            &format!("host-{hosted}"),
            "ec65510ff1a06e47",
            hosted
        ),
        hosted
    ));
    assert!(!target_names_pty(
        &target("tyller-host", "host-1", "ec65510ff1a06e47", hosted),
        hosted
    ));
}

#[test]
fn agent_command_is_one_short_line() {
    assert_eq!(
        agent_command("  claude --resume ").unwrap(),
        "claude --resume"
    );
    assert!(agent_command("").is_err());
    assert!(agent_command("claude\nrm -rf ~").is_err());
    assert!(agent_command("a\u{1b}[2J").is_err());
    assert!(agent_command(&"x".repeat(257)).is_err());
    assert!(agent_command(&"x".repeat(256)).is_ok());
}

/// A waiting poll parked at `rev` must, once the doc is bumped by a
/// switchSpace-style mutation, answer with a single-`rev` snapshot
/// (never same-rev replaces with `snapshot: false`). `SolidAccess`
/// needs a Wry `AppHandle`, so exercise the watch/bump contract the
/// wake branch of `poll` relies on, plus the `RemoteDocument` bump.
#[test]
fn poll_woken_by_switch_space_returns_fresh_snapshot() {
    tauri::async_runtime::block_on(async {
        let (tx, mut rx) = watch::channel(0u64);
        let scope = AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "sess".into(),
            document_id: "doc".into(),
            grant_epoch: 1,
            space_ids: ["sp-1".to_string(), "sp-2".to_string()]
                .into_iter()
                .collect(),
        };
        let mut doc = scoped::RemoteDocument::new(&scope);
        doc.rev = 5;
        doc.needs_snapshot = false;
        let rev0 = doc.rev;

        // Park like `poll` does after `subscribe()`.
        let mut rx2 = tx.subscribe();
        rx2.borrow_and_update();
        let waiter = async move {
            let _ = rx2.changed().await;
        };
        tokio::pin!(waiter);
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        assert!(waiter.as_mut().poll(&mut cx).is_pending());

        // Wake exactly as switchSpace / explorer_set_expanded do:
        // mutate doc, bump, then signal `touch`.
        doc.selected_space = Some("sp-2".into());
        doc.needs_snapshot = true;
        doc.bump();
        tx.send_modify(|v| *v += 1);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), waiter)
                .await
                .is_ok()
        );

        // Post-wake contract (same block as poll's Ok(Ok(())) branch):
        // bump once more cleared the snapshot flag at the NEW rev and
        // frames built from this live doc carry that rev, snapshot:true.
        doc.needs_snapshot = false;
        doc.bump();
        assert!(
            doc.rev > rev0,
            "woken poll rev must exceed since: {}",
            doc.rev
        );
        assert_eq!(doc.selected_space.as_deref(), Some("sp-2"));
        let _ = &mut rx;
    });
}

/// Regression (Stage 4c): parked poll must wake <100ms after
/// subscribe_toggle / explorer_action bump the doc. Those paths call
/// `touch()` right after `bump()`; a bare bump without touch parks
/// until POLL_WAIT (15s). Exercise the EXACT wake contract of both:
/// mutate+bump+touch on the `changes` watch wakes a parked receiver.
#[test]
fn subscribe_and_explorer_bump_plus_touch_wake_parked_poll_fast() {
    tauri::async_runtime::block_on(async {
        for toggle in [true, false] {
            let (tx, _rx0) = watch::channel(0u64);
            let mut parked = tx.subscribe();
            parked.borrow_and_update();
            let waiter = async move {
                let _ = parked.changed().await;
            };
            tokio::pin!(waiter);
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            assert!(waiter.as_mut().poll(&mut cx).is_pending());
            // EXACT sequence subscribe_toggle / explorer_action use
            // post-fix: bump the doc rev, then touch() (send_modify).
            let scope = AccessScope {
                device_id: "dev".into(),
                tab: String::new(),
                session_id: "sess".into(),
                document_id: "doc".into(),
                grant_epoch: 1,
                space_ids: ["sp-1".into()].into_iter().collect(),
            };
            let mut doc = scoped::RemoteDocument::new(&scope);
            let rev0 = doc.rev;
            if toggle {
                doc.subscriptions.insert("explorer:2".into());
            } else {
                doc.subscriptions.remove("explorer:2");
            }
            doc.needs_snapshot = true;
            doc.bump();
            tx.send_modify(|v| *v += 1); // == Self::touch()
            assert_eq!(doc.rev, rev0 + 1);
            let woke = tokio::time::timeout(std::time::Duration::from_millis(100), waiter).await;
            assert!(
                woke.is_ok(),
                "parked poll must wake <100ms after bump+touch (toggle={toggle})"
            );
        }
    });
}

#[test]
fn snapshot_args_reject_extra_and_missing_keys() {
    let err =
        only_string_arg(&serde_json::json!({"spaceId":"s","path":"/etc"}), "spaceId").unwrap_err();
    assert_eq!(err.code, "invalid_request");
    assert_eq!(
        only_string_arg(&serde_json::json!({}), "spaceId")
            .unwrap_err()
            .code,
        "invalid_request"
    );
    assert_eq!(
        only_string_arg(&serde_json::json!({"spaceId":"sp-1"}), "spaceId").unwrap(),
        "sp-1"
    );
    let both = string_args(
        &serde_json::json!({"spaceId":"sp-1","path":"/tmp/x"}),
        &["spaceId", "path"],
    )
    .unwrap();
    assert_eq!(both, vec!["sp-1".to_string(), "/tmp/x".to_string()]);
}

#[test]
fn snapshot_payload_has_no_host_name_or_disks() {
    let usage = sysmon::ResourceUsage {
        cpu_percent: 12.5,
        mem_used_bytes: 1,
        mem_total_bytes: 2,
        tyller_bytes: 3,
        load1: Some(0.5),
        cpu_count: 8,
        host_name: Some("secret-host".into()),
        disks: vec![sysmon::DiskInfo {
            mount_point: "/".into(),
            name: "sda".into(),
            used_bytes: 4,
            total_bytes: 5,
            removable: false,
        }],
    };
    let value = snapshot_payload(&usage, 1234, Some((4, 5)), (Some(7), false));
    let obj = value.as_object().unwrap();
    assert!(!obj.keys().any(|k| k == "hostName" || k == "disks"));
    assert!(!value.to_string().contains("secret-host"));
    assert_eq!(value["sampledAt"], 1234);
    assert_eq!(value["cpuPercent"], 12.5);
    assert_eq!(value["disk"]["usedBytes"], 4);
    assert_eq!(value["folderBytes"], 7);
    assert_eq!(value["folderTruncated"], false);
}

#[test]
fn folder_walk_is_cached_inside_60s() {
    let mut walks = HashMap::new();
    assert!(folder_walk_hit(&walks, "sp-1").is_none());
    walks.insert(
        "sp-1".to_string(),
        FolderWalk {
            started: Instant::now(),
            done: true,
            bytes: Some(42),
            truncated: false,
        },
    );
    assert_eq!(folder_walk_hit(&walks, "sp-1"), Some((Some(42), false)));
    assert_eq!(folder_walk_hit(&walks, "sp-2"), None);
    walks.insert(
        "sp-1".to_string(),
        FolderWalk {
            started: Instant::now() - RESOURCE_WALK_WINDOW - std::time::Duration::from_secs(1),
            done: true,
            bytes: Some(42),
            truncated: true,
        },
    );
    assert_eq!(folder_walk_hit(&walks, "sp-1"), None);
}

#[test]
fn scoped_read_confines_and_classifies() {
    let root = tempfile::tempdir().unwrap();
    let root_path = std::fs::canonicalize(root.path()).unwrap();
    let display = root_path.to_string_lossy().into_owned();
    let text = root_path.join("main.rs");
    std::fs::write(&text, b"fn main() {}").unwrap();
    let text_s = text.to_string_lossy().into_owned();
    let value = read_scoped_path(&display, &root_path, &text_s).unwrap();
    assert_eq!(value["kind"], "text");
    assert_eq!(value["content"], "fn main() {}");
    assert_eq!(value["language"], "rs");

    let binary = root_path.join("blob.png");
    std::fs::write(&binary, [0u8, 1, 2, 3]).unwrap();
    let binary_s = binary.to_string_lossy().into_owned();
    let value = read_scoped_path(&display, &root_path, &binary_s).unwrap();
    assert_eq!(value["kind"], "binary");
    assert_eq!(value["mime"], "image/png");

    let big = root_path.join("big.txt");
    std::fs::write(&big, vec![b'a'; MAX_SCOPED_READ as usize + 1]).unwrap();
    let big_s = big.to_string_lossy().into_owned();
    let value = read_scoped_path(&display, &root_path, &big_s).unwrap();
    assert_eq!(value["kind"], "tooLarge");
    assert_eq!(value["limit"], MAX_SCOPED_READ);

    // Directory, outside-root, `..` and symlink-out all fail.
    let err = read_scoped_path(&display, &root_path, &display).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let err = read_scoped_path(&display, &root_path, "/etc/passwd").unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let escape = root_path.join("..").join("escape.txt");
    let err = read_scoped_path(&display, &root_path, escape.to_str().unwrap()).unwrap_err();
    assert_eq!(err.code, "invalid_request");

    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, b"secret").unwrap();
        let link = root_path.join("link.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let err = read_scoped_path(&display, &root_path, link.to_str().unwrap()).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }
}

fn doc_with_repo(root: &std::path::Path, space_id: &str) -> scoped::RemoteDocument {
    let scope = AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "sess".into(),
        document_id: "doc".into(),
        grant_epoch: 1,
        space_ids: [space_id.to_string()].into_iter().collect(),
    };
    let mut doc = scoped::RemoteDocument::new(&scope);
    doc.scm_repos.insert(
        "repo1".into(),
        scoped::ScmRepoRec {
            space_id: space_id.to_string(),
            repo_root: root.to_path_buf(),
        },
    );
    doc
}

#[test]
fn scm_open_scoped_no_path_arg() {
    // The command takes only {token, spaceId}; a caller-supplied path
    // (or any other key) is rejected before any I/O.
    let err = string_args(
        &serde_json::json!({"token":"t","spaceId":"sp","path":"/tmp"}),
        &["token", "spaceId"],
    )
    .unwrap_err();
    assert_eq!(err.code, "invalid_request");
    assert!(string_args(
        &serde_json::json!({"token":"t","spaceId":"sp"}),
        &["token", "spaceId"]
    )
    .is_ok());
}

#[test]
fn scm_open_scoped_repo_above_space_unavailable() {
    let space = tempfile::tempdir().unwrap();
    let granted = std::fs::canonicalize(space.path()).unwrap();
    let inside = granted.join("sub");
    std::fs::create_dir(&inside).unwrap();
    assert!(scm_root_within(&granted, inside.to_str().unwrap()).is_ok());
    // A monorepo root above the space root must not be exposed.
    let parent = granted.parent().unwrap();
    let value = scm_root_within(&granted, parent.to_str().unwrap()).unwrap_err();
    assert_eq!(
        value["unavailable"],
        "repository root is outside this space"
    );
}

#[test]
fn git_topic_requires_owned_repo() {
    let root = tempfile::tempdir().unwrap();
    let doc = doc_with_repo(root.path(), "sp-1");
    assert!(owned_repo_root(&doc, "repo1", "sp-1").is_ok());
    // Unknown repo and a foreign space both read as not owned.
    assert_eq!(
        owned_repo_root(&doc, "nope", "sp-1").unwrap_err().code,
        "not_found"
    );
    assert_eq!(
        owned_repo_root(&doc, "repo1", "sp-2").unwrap_err().code,
        "not_found"
    );
}

#[test]
fn git_diff_scoped_rejects_abs_and_parent() {
    let root = tempfile::tempdir().unwrap();
    let granted = std::fs::canonicalize(root.path()).unwrap();
    for bad in ["/etc/passwd", "../escape", "", "a/../../b"] {
        let err = repo_relative_path(&granted, &granted, bad).unwrap_err();
        assert_eq!(err.code, "invalid_request", "{bad:?}");
    }
    let file = granted.join("src").join("main.rs");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"x").unwrap();
    assert!(repo_relative_path(&granted, &granted, "src/main.rs").is_ok());
}

#[test]
fn explorer_anchors_at_space_root_and_rejects_foreign_cwd() {
    // #3: the client may open the explorer at its launch cwd. The server
    // always anchors at the space root, so a cwd outside the root cannot
    // widen the scope; the client falls back to this root on that error.
    let space = tempfile::tempdir().unwrap();
    let anchor = std::fs::canonicalize(space.path()).unwrap();
    let display = anchor.to_string_lossy().into_owned();
    assert!(scoped::confine(&display, &anchor, &display).is_ok());
    let inside = anchor.join("sub");
    std::fs::create_dir(&inside).unwrap();
    assert!(scoped::confine(&display, &anchor, inside.to_str().unwrap()).is_ok());
    let err = scoped::confine(&display, &anchor, "/home/ada").unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn deleted_path_confines_through_ancestor() {
    let root = tempfile::tempdir().unwrap();
    let granted = std::fs::canonicalize(root.path()).unwrap();
    std::fs::create_dir_all(granted.join("src")).unwrap();
    // A removed file resolves via its deepest existing ancestor.
    let resolved = repo_relative_path(&granted, &granted, "src/gone.txt").unwrap();
    assert_eq!(resolved, granted.join("src/gone.txt"));
    // A removed subtree still lands under the granted root.
    let resolved = repo_relative_path(&granted, &granted, "a/b/c/gone.txt").unwrap();
    assert_eq!(resolved, granted.join("a/b/c/gone.txt"));
    // An escaping ancestor is refused, and an empty tail never resolves.
    let err = resolve_deleted_path(&granted, &granted.join("..").join("x")).unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn trusted_root_rejects_retargeted_symlink() {
    let space = tempfile::tempdir().unwrap();
    let granted = std::fs::canonicalize(space.path()).unwrap();
    let registry = super::super::workspace::WorkspaceRegistry::default();
    registry.authorize(&granted).unwrap();
    // A stored canonical root passes the identity + grant check.
    let canon = crate::modules::fs::to_canon(&granted);
    assert_eq!(trusted_root(&registry, &canon).unwrap(), granted);

    #[cfg(unix)]
    {
        let alias_parent = tempfile::tempdir().unwrap();
        let alias = alias_parent.path().join("space");
        std::os::unix::fs::symlink(&granted, &alias).unwrap();
        let alias_s = alias.to_string_lossy().into_owned();
        // An alias is not the stored canonical root: rejected even before
        // it is retargeted.
        let err = trusted_root(&registry, &alias_s).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        // Retargeting keeps it rejected.
        let outsider = tempfile::tempdir().unwrap();
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(outsider.path(), &alias).unwrap();
        let err = trusted_root(&registry, &alias_s).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }
}

#[test]
#[cfg(unix)]
fn trusted_root_rejects_retargeted_proj_symlink() {
    let home = tempfile::tempdir().unwrap();
    let home_canon = std::fs::canonicalize(home.path()).unwrap();
    let registry = super::super::workspace::WorkspaceRegistry::default();
    registry.authorize(&home_canon).unwrap();
    let proj = home.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    let sub = proj.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let root = std::fs::canonicalize(&sub).unwrap();
    let root_s = crate::modules::fs::to_canon(&root);
    assert_eq!(trusted_root(&registry, &root_s).unwrap(), root);

    let private = home.path().join("private");
    std::fs::create_dir(&private).unwrap();
    std::fs::create_dir(private.join("sub")).unwrap();
    std::fs::remove_dir_all(&proj).unwrap();
    std::os::unix::fs::symlink(&private, &proj).unwrap();
    let err = trusted_root(&registry, &root_s).unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn git_diff_scoped_rejects_foreign_repo_id() {
    let root = tempfile::tempdir().unwrap();
    let doc = doc_with_repo(root.path(), "sp-1");
    assert_eq!(
        owned_repo_root(&doc, "repo1", "sp-2").unwrap_err().code,
        "not_found"
    );
    // `staged` must be a bool and unknown keys are refused.
    assert_eq!(
        git_diff_args(&serde_json::json!({
            "spaceId":"sp-1","repoId":"repo1","path":"a","staged":"yes"
        }))
        .unwrap_err()
        .code,
        "invalid_request"
    );
    assert_eq!(
        git_diff_args(&serde_json::json!({
            "spaceId":"sp-1","repoId":"repo1","path":"a","root":"/"
        }))
        .unwrap_err()
        .code,
        "invalid_request"
    );
    let ok = git_diff_args(&serde_json::json!({
        "spaceId":"sp-1","repoId":"repo1","path":"a"
    }))
    .unwrap();
    assert!(!ok.3);
}

#[test]
fn list_dirs_parent_null_at_root() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let display = crate::modules::fs::to_canon(&canonical);
    std::fs::create_dir(canonical.join("src")).unwrap();
    let value = list_scoped_dirs(&display, &canonical, None).unwrap();
    assert_eq!(value["parent"], serde_json::Value::Null);
    assert_eq!(value["dirs"][0]["name"], "src");
    assert_eq!(value["dirs"][0]["path"], format!("{display}/src"));
    let child = list_scoped_dirs(&display, &canonical, Some(&format!("{display}/src"))).unwrap();
    assert_eq!(child["parent"], display);
    assert_eq!(child["path"], format!("{display}/src"));
}

#[test]
fn list_dirs_rejects_escape() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let display = canonical.to_string_lossy().into_owned();
    for bad in ["/etc", "../up", "relative/path"] {
        let err = list_scoped_dirs(&display, &canonical, Some(bad)).unwrap_err();
        assert_eq!(err.code, "invalid_request", "{bad:?}");
    }
}

#[test]
fn list_dirs_skips_symlink_out_and_dotdirs() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let display = canonical.to_string_lossy().into_owned();
    std::fs::create_dir(canonical.join("keep")).unwrap();
    std::fs::create_dir(canonical.join(".hidden")).unwrap();
    std::fs::write(canonical.join("file.txt"), b"x").unwrap();
    #[cfg(unix)]
    let outside = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), canonical.join("escape")).unwrap();
        std::fs::create_dir(canonical.join("target")).unwrap();
        std::os::unix::fs::symlink(canonical.join("target"), canonical.join("inside")).unwrap();
    }
    let value = list_scoped_dirs(&display, &canonical, None).unwrap();
    let names: Vec<&str> = value["dirs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"keep"));
    assert!(!names.contains(&".hidden"));
    assert!(!names.contains(&"file.txt"));
    #[cfg(unix)]
    {
        assert!(!names.contains(&"escape"), "symlink out is skipped");
        assert!(names.contains(&"inside"), "symlink in is kept");
    }
}

#[test]
fn list_dirs_no_cap() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let display = canonical.to_string_lossy().into_owned();
    for i in 0..(MAX_DIR_ENTRIES + 5) {
        std::fs::create_dir(canonical.join(format!("d{i:04}"))).unwrap();
    }
    let value = list_scoped_dirs(&display, &canonical, None).unwrap();
    assert_eq!(value["dirs"].as_array().unwrap().len(), MAX_DIR_ENTRIES + 5);
}

// `/` is the root of the whole machine only on Unix.
#[cfg(unix)]
#[test]
fn list_dirs_host_root_allows_absolute_path_and_walks_to_root() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let child = canonical.join("child");
    std::fs::create_dir(&child).unwrap();
    let host = std::path::Path::new("/");
    let value = list_scoped_dirs("/", host, Some(child.to_str().unwrap())).unwrap();
    assert_eq!(
        value["path"],
        serde_json::Value::String(child.to_string_lossy().into_owned())
    );
    assert_eq!(
        value["parent"],
        serde_json::Value::String(canonical.to_string_lossy().into_owned())
    );
    // Walking up to / yields null parent.
    let top = list_scoped_dirs("/", host, Some("/")).unwrap();
    assert_eq!(top["parent"], serde_json::Value::Null);
}

// `/` is the root of the whole machine only on Unix.
#[cfg(unix)]
#[test]
fn list_dirs_host_rejects_file_missing_and_relative() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let file = canonical.join("file.txt");
    std::fs::write(&file, b"x").unwrap();
    let host = std::path::Path::new("/");
    let err = list_scoped_dirs("/", host, Some(file.to_str().unwrap())).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let err = list_scoped_dirs("/", host, Some("/no/such/tyller-dir")).unwrap_err();
    assert_eq!(err.code, "not_found");
    // Relative path is rejected (confine-style check happens before canonicalize).
    let err = list_scoped_dirs("/", host, Some("relative/path")).unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn only_a_lost_space_the_page_does_not_show_is_null() {
    let scope = AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "sess".into(),
        document_id: "doc".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let mut doc = scoped::RemoteDocument::new(&scope);
    assert!(!names_other_space("space:b", &doc), "nothing shown yet");
    // A page that never switched: the host chose what it shows.
    doc.shown_space = Some("a".into());
    assert!(names_other_space("space:b", &doc));
    assert!(!names_other_space("space:a", &doc));
    doc.selected_space = Some("c".into());
    assert!(names_other_space("space:b", &doc));
    assert!(!names_other_space("space:c", &doc));
    assert!(!names_other_space("workspace", &doc));
    assert!(!names_other_space("workers:b", &doc));
}

#[test]
fn a_tab_is_found_in_another_space_only_when_that_space_is_granted() {
    let view = |id: &str| match id {
        "a" => Ok(serde_json::json!({ "tabs": [{ "id": 1 }] })),
        "b" => Ok(serde_json::json!({ "tabs": [{ "id": 2 }] })),
        _ => Err(AccessError::not_found("No such space.")),
    };
    let both = ["a".to_string(), "b".to_string(), "gone".to_string()];
    let found = |granted: &[String], tab| {
        space_with_tab("a", granted, tab, view)
            .unwrap()
            .map(|(id, _)| id.to_string())
    };
    assert_eq!(found(&both, 1).as_deref(), Some("a"));
    assert_eq!(found(&both, 2).as_deref(), Some("b"));
    assert_eq!(found(&both[..1], 2), None);
    assert_eq!(found(&both, 9), None);
    assert!(space_with_tab("gone", &both, 2, view).is_err());
}

#[test]
fn null_on_topic_error_covers_workspace_diff() {
    assert!(!null_on_topic_error("workspace-diff:3"));
    assert!(null_on_topic_error("explorer:1"));
    assert!(null_on_topic_error("git:r"));
    assert!(!null_on_topic_error("workspace"));
    assert!(!null_on_topic_error("space:x"));
}

#[test]
fn ssh_space_root_allows_prefix_and_host_rules() {
    let granted = vec![
        ("h1".to_string(), "/srv/app".to_string()),
        ("h2".to_string(), "/srv/other".to_string()),
    ];
    assert!(ssh_space_root_allows("h1", "/srv/app", &granted));
    assert!(ssh_space_root_allows("h1", "/srv/app/sub", &granted));
    assert!(ssh_space_root_allows("h1", "/srv/app/", &granted));
    assert!(!ssh_space_root_allows("h1", "/srv/app2", &granted));
    assert!(!ssh_space_root_allows("h3", "/srv/app", &granted));
    assert!(!ssh_space_root_allows("h2", "/srv/app", &granted));
    assert!(!ssh_space_root_allows("h1", "/srv/app/../etc", &granted));
    assert!(!ssh_space_root_allows("h1", "srv/app", &granted));
    assert!(!ssh_space_root_allows("h1", "", &granted));
}

#[test]
fn verify_local_space_root_accepts_inside_and_rejects_outside() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("file.txt");
    std::fs::write(&file, "x").unwrap();
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, "x").unwrap();
    let canon = std::fs::canonicalize(&root).unwrap();
    assert!(verify_local_space_root(&root.to_string_lossy(), &canon).is_ok());
    assert!(verify_local_space_root(&outside.to_string_lossy(), &canon).is_err());
    assert!(verify_local_space_root("/tmp/does-not-exist-tyller", &canon).is_err());
    // regular file rejected
    let f = root.join("regular.txt");
    std::fs::write(&f, "x").unwrap();
    // file itself is not a dir but canonicalize ok; filter requires is_dir, so rejected
    assert!(verify_local_space_root(&f.to_string_lossy(), &canon).is_err());
}

#[test]
fn decide_local_folder_access_cases() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    // A page names folders as the host listed them, never through an alias.
    let base = dunce::canonicalize(dir.path()).unwrap();
    let space_root = base.join("space");
    let inside = space_root.join("inner");
    let outside = base.join("outside");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let space_canon = std::fs::canonicalize(&space_root).unwrap();
    let inside_canon = std::fs::canonicalize(&inside).unwrap();
    let granted = vec![space_canon];

    // all-spaces device (can create): may open any real folder
    let ok = decide_local_folder_access(true, &outside.to_string_lossy(), &[]).unwrap();
    assert_eq!(
        ok,
        crate::modules::fs::to_canon(std::fs::canonicalize(&outside).unwrap())
    );

    // limited device: only its own space folder
    let ok = decide_local_folder_access(false, &inside.to_string_lossy(), &granted).unwrap();
    assert_eq!(ok, crate::modules::fs::to_canon(&inside_canon));
    let err = decide_local_folder_access(false, &outside.to_string_lossy(), &granted).unwrap_err();
    assert_eq!(err.code, "forbidden");

    // monitor-only / no granted roots: denied
    let err = decide_local_folder_access(false, &inside.to_string_lossy(), &[]).unwrap_err();
    assert_eq!(err.code, "forbidden");

    // .. rejected
    let dotdot = space_root.join("..").join("outside");
    assert!(decide_local_folder_access(true, &dotdot.to_string_lossy(), &[]).is_err());
    assert!(decide_local_folder_access(false, &dotdot.to_string_lossy(), &granted).is_err());

    // symlink escaping the granted root rejected
    let link_out = space_root.join("link_out");
    create_test_dir_link(&outside, &link_out).unwrap();
    let err = decide_local_folder_access(false, &link_out.to_string_lossy(), &granted).unwrap_err();
    assert_eq!(err.code, "forbidden");
}

#[test]
fn verify_local_space_root_extra_cases() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    let canon = std::fs::canonicalize(&root).unwrap();
    // real folder outside permission
    let outside_dir = dir.path().join("outside_dir");
    std::fs::create_dir_all(&outside_dir).unwrap();
    assert!(verify_local_space_root(&outside_dir.to_string_lossy(), &canon).is_err());
    // root/../luar
    let escape = root.join("..").join("outside_dir");
    assert!(verify_local_space_root(&escape.to_string_lossy(), &canon).is_err());
    // symlink inside pointing out -> rejected
    let link_out = root.join("link_out");
    create_test_dir_link(&outside_dir, &link_out).unwrap();
    assert!(verify_local_space_root(&link_out.to_string_lossy(), &canon).is_err());
    // symlink inside pointing in -> saved as canonical path
    let inner = root.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    let inner_canon = std::fs::canonicalize(&inner).unwrap();
    let link_in = root.join("link_in");
    create_test_dir_link(&inner, &link_in).unwrap();
    let res = verify_local_space_root(&link_in.to_string_lossy(), &canon);
    assert!(res.is_ok());
    assert_eq!(res.unwrap(), crate::modules::fs::to_canon(&inner_canon));
}

struct ScopedHostFixture {
    app: tauri::App<tauri::test::MockRuntime>,
    scope: AccessScope,
    root: String,
    space_a: String,
    space_b: String,
    _dir: tempfile::TempDir,
}

fn scoped_host_fixture(grant: crate::modules::web_remote::Grant) -> ScopedHostFixture {
    use crate::modules::pty::PtyState;
    use crate::modules::state_stream::StateStream;
    use crate::modules::web_remote::WebRemoteState;
    use crate::modules::workspace_state::{install_test_session, WorkspaceService};
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tyller_state::workspace::{
        persistence::{boot_workspace, BootOptions},
        Workspace, WorkspaceCommand, WorkspaceEnv,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let root_b = dir.path().join("root-b");
    std::fs::create_dir_all(&root_b).unwrap();
    let root_b = std::fs::canonicalize(&root_b).unwrap();
    let mut model = Workspace::new();
    boot_workspace(
        &mut model,
        BootOptions {
            explicit_launch_dir: Some(root_s.clone()),
            launch_dir: None,
            home: None,
            restored_home: None,
            default_env: WorkspaceEnv::Local,
            now: 1.0,
        },
    )
    .unwrap();
    let space_a = model.spaces()[0].meta.id.clone();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Other".into(),
                root: Some(root_b.to_string_lossy().into_owned()),
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let space_b = model.spaces()[1].meta.id.clone();
    let service = WorkspaceService::default();
    install_test_session(&service, model, dir.path().join("ws.json"));
    let web = WebRemoteState::default();
    let devices = web.devices();
    let (device, token) = devices.add_with_grant_and_spaces(
        "browser",
        grant,
        [space_a.clone(), space_b.clone()].into(),
    );
    let epoch = devices.authenticate(&token).unwrap().grant_epoch;
    let scope = AccessScope {
        device_id: device.id,
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch: epoch,
        space_ids: [space_a.clone(), space_b.clone()].into(),
    };
    let app = mock_builder()
        .manage(service)
        .manage(web)
        .manage(StateStream::default())
        .manage(PtyState::default())
        .build(mock_context(noop_assets()))
        .unwrap();
    ScopedHostFixture {
        app,
        scope,
        root: root_s,
        space_a,
        space_b,
        _dir: dir,
    }
}

#[tokio::test]
async fn browser_mcp_diagnostics_requires_the_same_granted_space_as_read() {
    use crate::modules::web_remote::Grant;
    let fixture = scoped_host_fixture(Grant::ALL);
    let app = fixture.app.handle();
    let args = serde_json::json!({"spaceId":fixture.space_a});
    std::fs::write(
        std::path::Path::new(&fixture.root).join(".mcp.json"),
        r#"{"mcpServers":{"docs":{"command":"./FAKE"}}}"#,
    )
    .unwrap();
    let result = browser_mcp_config_diagnostics(app, &fixture.scope, &args)
        .await
        .unwrap();
    assert_eq!(result[0]["agent"], "claude");
    assert_eq!(result[0]["name"], "docs");
    assert_eq!(result[0]["status"], "Missing");
    assert!(!result.to_string().contains("FAKE"));
    let other = serde_json::json!({"spaceId":fixture.space_b});
    assert_eq!(
        browser_mcp_config_diagnostics(app, &fixture.scope, &other)
            .await
            .unwrap(),
        serde_json::json!([])
    );
    let legacy = serde_json::json!({"root":fixture.root});
    assert!(browser_mcp_config_diagnostics(app, &fixture.scope, &legacy)
        .await
        .is_err());
    for scope in [
        AccessScope {
            space_ids: [fixture.space_b.clone()].into(),
            ..fixture.scope.clone()
        },
        AccessScope {
            grant_epoch: fixture.scope.grant_epoch + 1,
            ..fixture.scope.clone()
        },
    ] {
        assert!(browser_mcp_config_diagnostics(app, &scope, &args)
            .await
            .is_err());
    }
    let denied = scoped_host_fixture(Grant {
        app: false,
        ..Grant::ALL
    });
    let args = serde_json::json!({"spaceId":denied.space_a});
    assert!(
        browser_mcp_config_diagnostics(denied.app.handle(), &denied.scope, &args)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn browser_mcp_read_save_mask_secrets_and_require_granted_local_root() {
    use crate::modules::web_remote::Grant;
    let fixture = scoped_host_fixture(Grant::ALL);
    let config = serde_json::json!({
        "mcpServers": {
            "local": {
                "command": "node",
                "args":["--token","FAKE"],
                "env": {"API_KEY": "sk-real"}
            },
            "remote": {
                "url": "https://FAKE@example.test/mcp?key=FAKE",
                "headers": {"Authorization": "Bearer real"}
            }
        }
    });
    let mut text = serde_json::to_string_pretty(&config).unwrap();
    text.push('\n');
    std::fs::write(std::path::Path::new(&fixture.root).join(".mcp.json"), &text).unwrap();

    let view = browser_mcp_config_read(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({"spaceId": fixture.space_a}),
    )
    .await
    .unwrap();
    let shown = view.to_string();
    assert!(!shown.contains("sk-real"), "{shown}");
    assert!(!shown.contains("Bearer real"), "{shown}");
    assert_eq!(
        view["files"][0]["servers"]["remote"]["url"],
        "https://example.test"
    );
    assert!(view["files"][0]["servers"]["local"].get("env").is_none());
    assert!(!shown.contains("FAKE"));
    let saved = browser_mcp_config_save(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({
            "spaceId": fixture.space_a,
            "changes": [{
                "v":2,
                "agent": "claude",
                "revision": view["files"][0]["revision"],
                "set": {"local":{"fields":{"env":{"op":"keep"}}}},
            }],
        }),
    )
    .await
    .unwrap();
    assert!(!saved.to_string().contains("sk-real"));
    assert!(!saved.to_string().contains("FAKE"));
    let raw =
        std::fs::read_to_string(std::path::Path::new(&fixture.root).join(".mcp.json")).unwrap();
    assert!(raw.contains("sk-real"));
    assert!(raw.contains("Bearer real"));

    let legacy = browser_mcp_config_read(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({"root":fixture.root}),
    )
    .await;
    assert!(legacy.is_err());
    for scope in [
        AccessScope {
            grant_epoch: fixture.scope.grant_epoch + 1,
            ..fixture.scope.clone()
        },
        AccessScope {
            device_id: "unpaired".into(),
            ..fixture.scope.clone()
        },
    ] {
        let args = serde_json::json!({"spaceId":fixture.space_a});
        assert!(browser_mcp_config_read(fixture.app.handle(), &scope, &args)
            .await
            .is_err());
        assert!(browser_mcp_config_save(fixture.app.handle(), &scope, &args)
            .await
            .is_err());
    }
    // Wrong and ungranted Spaces are refused.
    let wrong = browser_mcp_config_read(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({"spaceId": "missing"}),
    )
    .await
    .unwrap_err();
    assert_eq!(wrong.code, "forbidden");
    let narrowed = AccessScope {
        space_ids: [fixture.space_b.clone()].into(),
        ..fixture.scope.clone()
    };
    let err = browser_mcp_config_read(
        fixture.app.handle(),
        &narrowed,
        &serde_json::json!({"spaceId": fixture.space_a}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "forbidden");

    // Full access needs App; App carries Type and Tabs, so an old page's
    // {app:true, input:false} is full while {app:false} is refused.
    let old_page = scoped_host_fixture(Grant {
        input: false,
        tabs: false,
        app: true,
    });
    let read = browser_mcp_config_read(
        old_page.app.handle(),
        &old_page.scope,
        &serde_json::json!({"spaceId": old_page.space_a}),
    )
    .await
    .unwrap();
    assert!(read.is_object(), "{read}");
    let refused = scoped_host_fixture(Grant {
        app: false,
        ..Grant::ALL
    });
    for cmd in ["read", "save"] {
        let args = if cmd == "read" {
            serde_json::json!({"spaceId": refused.space_a})
        } else {
            serde_json::json!({
                "spaceId": refused.space_a,
                "changes": [{
                    "agent": "claude",
                    "revision": view["files"][0]["revision"],
                    "set": {"local":{"fields":{"env":{"op":"keep"}}}},
                }],
            })
        };
        let err = if cmd == "read" {
            browser_mcp_config_read(refused.app.handle(), &refused.scope, &args)
                .await
                .unwrap_err()
        } else {
            browser_mcp_config_save(refused.app.handle(), &refused.scope, &args)
                .await
                .unwrap_err()
        };
        assert_eq!(err.code, "forbidden", "{cmd}");
    }
}

#[test]
fn browser_host_commands_need_full_access_and_granted_reattach_space() {
    use crate::modules::pty::hosted_client::lock_host_test;
    use crate::modules::web_remote::Grant;
    let _serial = lock_host_test();
    let fixture = scoped_host_fixture(Grant::ALL);
    let detached = browser_host_detached(fixture.app.handle(), &fixture.scope).unwrap();
    assert!(detached.is_array(), "{detached}");
    let stopped = browser_host_stop_all_detached(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({"selected": []}),
    )
    .unwrap();
    assert_eq!(stopped, serde_json::json!(0));
    // Full access reaches the host layer for stop/reattach (no fake host
    // here, so the host operation itself may fail, never with forbidden).
    if let Err(stop_err) = browser_host_stop_detached(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({"id": 1, "startedMs": 1, "instance": "host"}),
    ) {
        assert_ne!(stop_err.code, "forbidden");
    }
    let args = serde_json::json!({
        "spaceId": fixture.space_a,
        "id": 1,
        "startedMs": 1,
        "instance": "host",
    });
    let parsed = browser_reattach_args(fixture.app.handle(), &fixture.scope, &args).unwrap();
    assert_eq!(parsed.0, fixture.space_a);

    let narrowed = AccessScope {
        space_ids: [fixture.space_b.clone()].into(),
        ..fixture.scope.clone()
    };
    let err = browser_reattach_args(fixture.app.handle(), &narrowed, &args).unwrap_err();
    assert_eq!(err.code, "not_found");
    let missing = browser_reattach_args(
        fixture.app.handle(),
        &fixture.scope,
        &serde_json::json!({"id": 1, "startedMs": 1, "instance": "host"}),
    )
    .unwrap_err();
    assert_eq!(missing.code, "invalid_request");

    let old_page = scoped_host_fixture(Grant {
        input: false,
        tabs: false,
        app: true,
    });
    let detached = browser_host_detached(old_page.app.handle(), &old_page.scope).unwrap();
    assert!(detached.is_array(), "{detached}");
    let refused = scoped_host_fixture(Grant {
        app: false,
        ..Grant::ALL
    });
    assert_eq!(
        browser_host_detached(refused.app.handle(), &refused.scope)
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert_eq!(
        browser_host_stop_detached(
            refused.app.handle(),
            &refused.scope,
            &serde_json::json!({"id": 1, "startedMs": 1, "instance": "host"}),
        )
        .unwrap_err()
        .code,
        "forbidden"
    );
    assert_eq!(
        browser_host_stop_all_detached(
            refused.app.handle(),
            &refused.scope,
            &serde_json::json!({"selected": []}),
        )
        .unwrap_err()
        .code,
        "forbidden"
    );
    assert_eq!(
        browser_reattach_args(
            refused.app.handle(),
            &refused.scope,
            &serde_json::json!({
                "spaceId": refused.space_a,
                "id": 1,
                "startedMs": 1,
                "instance": "host",
            }),
        )
        .unwrap_err()
        .code,
        "forbidden"
    );
}

#[test]
fn reattach_selects_space_and_tab_only_for_calling_page_documents() {
    let scope = AccessScope {
        session_id: "s1".into(),
        device_id: "d1".into(),
        document_id: "doc1".into(),
        grant_epoch: 1,
        tab: "tab1".into(),
        space_ids: ["sp-1".to_string()].into_iter().collect(),
    };
    let other_scope = AccessScope {
        document_id: "doc2".into(),
        ..scope.clone()
    };
    let mut docs = std::collections::HashMap::new();
    let mut owner = scoped::RemoteDocument::new(&scope);
    owner.rev = 40;
    owner.needs_snapshot = false;
    owner.selected_space = Some("sp-old".into());
    let mut other = scoped::RemoteDocument::new(&other_scope);
    other.rev = 10;
    other.needs_snapshot = false;
    other.selected_space = Some("sp-other".into());
    docs.insert("owner".to_string(), owner);
    docs.insert("other".to_string(), other);

    select_docs_for_scope(&mut docs, &scope, "sp-2", 77).unwrap();
    assert_eq!(docs["owner"].selected_space.as_deref(), Some("sp-2"));
    assert_eq!(docs["owner"].focused_tab, Some(77));
    assert!(docs["owner"].needs_snapshot);
    assert_eq!(docs["owner"].rev, 41);
    assert_eq!(docs["other"].selected_space.as_deref(), Some("sp-other"));
    assert_eq!(docs["other"].focused_tab, None);
    assert!(!docs["other"].needs_snapshot);
    assert_eq!(docs["other"].rev, 10);

    let missing = AccessScope {
        document_id: "doc3".into(),
        ..scope
    };
    assert!(select_docs_for_scope(&mut docs, &missing, "sp-2", 1).is_err());
}

use std::collections::HashSet;

use serde_json::json;

use super::*;

const V090: &[u8] = include_bytes!("fixtures/v0.9.0-spaces.json");
const MAIN: &[u8] = include_bytes!("fixtures/main-spaces.json");
const REMOTE: &[u8] = include_bytes!("fixtures/remote-spaces.json");

fn from_json(value: Value) -> Workspace {
    load_workspace(&serde_json::to_vec(&value).unwrap()).unwrap()
}

fn disk_value(workspace: &Workspace) -> Value {
    serde_json::from_slice(&save_workspace(workspace).unwrap()).unwrap()
}

fn terminal(tab: &Tab) -> &TerminalTab {
    match &tab.kind {
        TabKind::Terminal(terminal) => terminal,
        kind => panic!("expected terminal, got {kind:?}"),
    }
}

fn launch(cwd: &str) -> BootOptions {
    BootOptions {
        explicit_launch_dir: Some(cwd.into()),
        launch_dir: Some("/ordinary".into()),
        home: Some("/home/example".into()),
        restored_home: Some("/restored".into()),
        ..BootOptions::default()
    }
}

/// Legacy leaves had no `paneId`; the loader allocates one per leaf.
/// Mirror the expected allocation shape so fixture expectations stay
/// value-based (the exact ids are checked through uniqueness/presence).
fn add_missing_pane_ids(state: &mut Value, shared_next: &mut u64) {
    fn walk(node: &mut Value, next: &mut u64) {
        if node.get("kind").and_then(Value::as_str) == Some("leaf") && node.get("paneId").is_none()
        {
            *next += 1;
            node["paneId"] = json!(format!("pane_{next}"));
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                walk(child, next);
            }
        }
    }
    if let Some(tabs) = state["tabs"].as_array_mut() {
        for tab in tabs {
            if let Some(tree) = tab.get_mut("tree") {
                walk(tree, shared_next);
            }
        }
    }
}

#[test]
fn legacy_fixtures_restore_without_format_loss() {
    for bytes in [V090, MAIN] {
        let mut workspace = load_workspace(bytes).unwrap();
        assert!(workspace
            .spaces
            .iter()
            .flat_map(|space| &space.tabs)
            .all(|tab| tab.cold));
        assert_eq!(workspace.space_mru, [workspace.active_id.clone().unwrap()]);
        let mut expected: Value = serde_json::from_slice(bytes).unwrap();
        expected["schemaVersion"] = json!(1);
        expected["version"] = json!(1);
        let mut shared_next = 0u64;
        add_missing_pane_ids(&mut expected["state:default"], &mut shared_next);
        for space in expected["spaces"].as_array_mut().unwrap() {
            for key in ["createdAt", "updatedAt"] {
                space[key] = json!(space[key].as_f64().unwrap());
            }
        }
        for key in expected
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
        {
            if key.starts_with("state:") && key != "state:default" {
                add_missing_pane_ids(&mut expected[key], &mut shared_next);
            }
        }
        assert_eq!(disk_value(&workspace), expected);
        boot_workspace(&mut workspace, BootOptions::default()).unwrap();
        for space in &workspace.spaces {
            for tab in &space.tabs {
                let active = workspace.active_id.as_ref() == Some(&space.meta.id)
                    && space.active_tab_id == Some(tab.id);
                assert_eq!(tab.cold, !active);
            }
        }
        assert_eq!(disk_value(&workspace), expected);
        let upgraded = load_workspace(&serde_json::to_vec(&expected).unwrap()).unwrap();
        assert_eq!(disk_value(&upgraded), expected);
    }
}

#[test]
fn restore_derives_titles_and_regenerates_ids() {
    let workspace = load_workspace(V090).unwrap();
    let tabs = &workspace.spaces[0].tabs;
    assert_eq!(
        tabs.iter()
            .map(|tab| tab.title.as_str())
            .collect::<Vec<_>>(),
        ["Build", "config.json", "README.md", "localhost:5173"]
    );
    let tab = terminal(&tabs[0]);
    assert!(tab.blocks);
    assert_eq!(tab.custom_title.as_deref(), Some("Build"));
    assert_eq!(tab.cwd.as_deref(), Some("/Users/example/work/scripts"));
    assert!(matches!(
        tab.tree,
        PaneNode::Split {
            dir: SplitDir::Col,
            ..
        }
    ));
    match &tab.tree {
        PaneNode::Split { id, children, .. } => {
            let mut ids = children
                .iter()
                .flat_map(PaneNode::leaf_ids)
                .collect::<Vec<_>>();
            assert!(ids[0] < ids[1]);
            assert_eq!(ids[1], tab.active_leaf_id);
            ids.push(*id);
            ids.extend(tabs.iter().map(|tab| tab.id));
            assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
            assert_eq!(ids.iter().copied().collect::<HashSet<_>>().len(), ids.len());
        }
        _ => unreachable!(),
    }
    assert!(matches!(
        tabs[1].kind,
        TabKind::Editor {
            dirty: false,
            preview: false,
            override_language: None,
            ..
        }
    ));
    let serialized = disk_value(&workspace);
    let children = serialized["state:default"]["tabs"][0]["tree"]["children"]
        .as_array()
        .unwrap();
    assert_eq!(children[0].get("active"), None);
    assert_eq!(children[1]["active"], true);
    assert_eq!(children[1].get("id"), None);
}

#[test]
fn restored_cwds_keep_environment_context() {
    let workspace = load_workspace(MAIN).unwrap();
    assert_eq!(
        restored_cwds(&workspace),
        [
            (WorkspaceEnv::Local, "C:/Users/example".into()),
            (
                WorkspaceEnv::Wsl {
                    distro: "Ubuntu".into()
                },
                "/home/example/src".into()
            ),
            (
                WorkspaceEnv::Wsl {
                    distro: "Ubuntu".into()
                },
                "/home/example/src/project".into()
            ),
        ]
    );
}

#[test]
fn skips_corrupted_tabs_and_collapses_empty_and_singleton_splits() {
    let mut disk: Value = serde_json::from_slice(V090).unwrap();
    disk["state:default"]["tabs"] = json!([
        null, {"kind":"unknown"}, {"kind":"editor"}, {"kind":"terminal","tree":null},
        {"kind":"terminal","tree":{"kind":"split","dir":"col","children":[]}},
        {"kind":"terminal","tree":{"kind":"split","dir":"row","children":[{"kind":"leaf","cwd":"/one"}]}}
    ]);
    disk["state:default"]["activeTabIndex"] = json!(99);
    let workspace = from_json(disk.clone());
    let space = &workspace.spaces[0];
    // Unrecognisable tabs stay opaque (blocking save) rather than being
    // silently skipped; the empty split fabricates one leaf and the
    // singleton split collapses to its only child.
    assert_eq!(space.tabs.len(), 2);
    assert_eq!(space.active_tab_id, Some(space.tabs[0].id));
    for (tab, cwd) in space.tabs.iter().zip([None, Some("/one")]) {
        let terminal = terminal(tab);
        assert_eq!(terminal.tree.leaf_ids(), [terminal.active_leaf_id]);
        assert_eq!(terminal.cwd.as_deref(), cwd);
    }
    assert!(save_workspace(&workspace).is_err());

    for invalid in [Value::Null, json!([]), json!({})] {
        disk["state:default"]["tabs"] = invalid;
        assert!(from_json(disk.clone()).spaces[0].tabs.is_empty());
    }
}

#[test]
fn transient_tabs_do_not_replace_the_previous_disk_selection() {
    let mut workspace = load_workspace(V090).unwrap();
    let preview_id = workspace.spaces[0].tabs[3].id;
    workspace.spaces[0].remember_tab(preview_id);
    let saved = active_tab_ids(&workspace);
    assert_eq!(saved, [("default".to_owned(), Some(preview_id))]);
    let original_ed = workspace.spaces[0].tabs[1].id;
    let diff = Tab {
        id: workspace.alloc_tab_id().unwrap(),
        title: "diff".into(),
        cold: false,
        kind: TabKind::GitDiff {
            path: "/repo/file".into(),
            repo_root: "/repo".into(),
            mode: super::super::GitDiffMode::Staged,
            original_path: None,
            preview: true,
        },
    };
    let diff_id = diff.id;
    let space = &mut workspace.spaces[0];
    space.tabs.insert(0, diff);
    space.remember_tab(diff_id);
    record_saved_active_tab_ids(&mut workspace, saved);
    let disk = disk_value(&workspace);
    assert_eq!(disk["state:default"]["activeTabIndex"], 3);
    let tabs = disk["state:default"]["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 4);
    assert_eq!(tabs[1]["kind"], "editor");
    workspace.spaces[0].remember_tab(original_ed);
    assert_eq!(disk_value(&workspace)["state:default"]["activeTabIndex"], 1);
}

#[test]
fn private_terminal_tabs_round_trip_and_stay_private() {
    let mut workspace = load_workspace(V090).unwrap();
    let private = workspace
        .fresh_terminal(Some("/private".into()), false, true, true, None)
        .unwrap();
    let private_id = private.id;
    workspace.spaces[0].tabs.insert(0, private);
    workspace.spaces[0].remember_tab(private_id);
    let disk = disk_value(&workspace);
    let tabs = disk["state:default"]["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 5);
    assert_eq!(tabs[0]["kind"], "terminal");
    assert_eq!(tabs[0]["private"], true);
    assert!(
        tabs[0].get("local").is_none(),
        "never the React window-local marker"
    );
    assert_eq!(disk["state:default"]["activeTabIndex"], 0);

    let restored = from_json(disk.clone());
    let TabKind::Terminal(terminal) = &restored.spaces[0].tabs[0].kind else {
        panic!("a terminal");
    };
    assert!(terminal.private);
    assert_eq!(restored.spaces[0].tabs[0].title, "private");
    let TabKind::Terminal(plain) = &restored.spaces[0].tabs[1].kind else {
        panic!("a terminal");
    };
    assert!(!plain.private);
    assert_eq!(disk_value(&restored), disk);
}

#[test]
fn round_trips_split_ratios_and_falls_back_to_equal_for_bad_values() {
    let mut disk: Value = serde_json::from_slice(V090).unwrap();
    let tree = &mut disk["state:default"]["tabs"][0]["tree"];
    tree["ratios"] = json!([0.25, 0.75]);
    let workspace = from_json(disk.clone());
    assert_eq!(
        disk_value(&workspace)["state:default"]["tabs"][0]["tree"]["ratios"],
        json!([0.25, 0.75])
    );

    disk["state:default"]["tabs"][0]["tree"]["ratios"] = json!([0.0, 1.0]);
    let workspace = from_json(disk);
    let tree = &terminal(&workspace.spaces[0].tabs[0]).tree;
    assert!(matches!(tree, PaneNode::Split { ratios, .. } if ratios == &[0.5, 0.5]));
}

#[test]
fn active_space_resolves_saved_missing_and_unknown_ids() {
    let mut disk: Value = serde_json::from_slice(MAIN).unwrap();
    for (id, expected, env) in [
        (
            json!("sp-example"),
            Some("sp-example"),
            WorkspaceEnv::Wsl {
                distro: "Ubuntu".into(),
            },
        ),
        (json!(null), Some("default"), WorkspaceEnv::Local),
        (json!("unknown"), Some("default"), WorkspaceEnv::Local),
    ] {
        disk["activeId"] = id;
        let workspace = from_json(disk.clone());
        assert_eq!(workspace.active_id.as_deref(), expected);
        let active = workspace
            .spaces
            .iter()
            .find(|space| Some(space.meta.id.as_str()) == expected)
            .unwrap();
        assert_eq!(active.meta.env, env);
    }
    disk["spaces"].as_array_mut().unwrap().remove(0);
    assert!(matches!(
        from_json(disk).spaces[0].meta.env,
        WorkspaceEnv::Wsl { .. }
    ));
    assert!(from_json(json!({ "spaces": [], "activeId": "unknown" }))
        .active_id
        .is_none());
}

#[test]
fn restored_home_and_local_fallback_follow_space_environment() {
    let wsl = WorkspaceEnv::Wsl {
        distro: "Ubuntu".into(),
    };
    let local = WorkspaceEnv::Local;
    assert_eq!(
        fresh_tab_cwd(
            &wsl,
            Some("/home/example".into()),
            Some("C:/work".into()),
            Some("C:/Users/example".into())
        )
        .as_deref(),
        Some("/home/example")
    );
    assert_eq!(
        fresh_tab_cwd(
            &wsl,
            None,
            Some("C:/work".into()),
            Some("C:/Users/example".into())
        ),
        None
    );
    assert_eq!(
        fresh_tab_cwd(
            &local,
            None,
            Some("C:/work".into()),
            Some("C:/Users/example".into())
        )
        .as_deref(),
        Some("C:/work")
    );
    assert_eq!(
        fresh_tab_cwd(&local, None, None, Some("C:/Users/example".into())).as_deref(),
        Some("C:/Users/example")
    );
    assert_eq!(fresh_tab_cwd(&local, None, None, None), None);
}

#[test]
fn explicit_launch_overrides_restored_editor_or_opens_in_empty_space() {
    let mut workspace = load_workspace(V090).unwrap();
    let initial_count = workspace.spaces[0].tabs.len();
    boot_workspace(&mut workspace, launch("D:/work")).unwrap();
    let space = &workspace.spaces[0];
    assert_eq!(space.tabs.len(), initial_count + 1);
    let tab = space.tabs.last().unwrap();
    assert_eq!(Some(tab.id), space.active_tab_id);
    assert_eq!(terminal(tab).cwd.as_deref(), Some("D:/work"));
    assert_eq!(space.persisted_active_tab_id, Some(tab.id));

    workspace.spaces[0].tabs.clear();
    boot_workspace(&mut workspace, launch(r"/tmp/my\project")).unwrap();
    assert_eq!(
        terminal(&workspace.spaces[0].tabs[0]).cwd.as_deref(),
        Some(r"/tmp/my\project")
    );
}

#[test]
fn explicit_launch_reuses_terminal_by_active_leaf_in_the_active_space() {
    let mut disk: Value = serde_json::from_slice(MAIN).unwrap();
    disk["activeId"] = json!("default");
    disk["spaces"][1]["env"] = json!({"kind":"local"});
    disk["state:default"]["tabs"][0]["tree"] = json!({
        "kind":"split","dir":"row","children":[
            {"kind":"leaf","cwd":"/inactive"},
            {"kind":"leaf","cwd":"/matching","active":true}
        ]
    });
    disk["state:sp-example"]["tabs"][0]["tree"] =
        json!({"kind":"leaf","cwd":"/inactive","active":true});
    let mut workspace = from_json(disk);
    let matching_id = workspace.spaces[0].tabs[0].id;
    boot_workspace(&mut workspace, launch("/matching/")).unwrap();
    assert_eq!(workspace.spaces[0].active_tab_id, Some(matching_id));
    assert_eq!(workspace.spaces[0].tabs.len(), 2);

    boot_workspace(&mut workspace, launch("/inactive")).unwrap();
    assert_eq!(workspace.spaces[0].tabs.len(), 3);
    assert_eq!(workspace.spaces[1].tabs.len(), 1);
}

#[test]
fn launch_matching_preserves_literal_posix_backslashes_and_drive_roots() {
    for (saved, target, same) in [
        (r"D:\work\", "D:/work", true),
        ("D:\\", "D:/", true),
        (r"\\server\share\", "//server/share", true),
        ("/home/project/", "/home/project", true),
        ("D:", "D:/", false),
        ("D:/", "E:/", false),
        ("/home/Project", "/home/project", false),
        (r"/home/a\b", "/home/a/b", false),
        (r"//home/a\b", "//home/a/b", false),
    ] {
        assert_eq!(
            comparable_cwd(saved) == comparable_cwd(target),
            same,
            "{saved} and {target}"
        );
    }
}

#[test]
fn ordinary_boot_preserves_active_tab_and_explicit_launch_uses_local_space() {
    let mut local = load_workspace(V090).unwrap();
    let local_id = local.spaces[0].active_tab_id;
    boot_workspace(
        &mut local,
        BootOptions {
            launch_dir: Some("/ordinary".into()),
            ..BootOptions::default()
        },
    )
    .unwrap();
    assert_eq!(local.spaces[0].active_tab_id, local_id);
    assert_eq!(local.spaces[0].tabs.len(), 4);
    let mut wsl = load_workspace(MAIN).unwrap();
    let wsl_id = wsl.spaces[1].active_tab_id;
    boot_workspace(&mut wsl, launch("D:/work")).unwrap();
    assert_eq!(wsl.spaces[1].active_tab_id, wsl_id);
    assert_eq!(wsl.spaces[1].tabs.len(), 1);
    assert_eq!(wsl.active_id(), Some(DEFAULT_SPACE_ID));
    let local = &wsl.spaces[0];
    assert_eq!(
        terminal(local.tabs.last().unwrap()).cwd.as_deref(),
        Some("D:/work")
    );
    assert_eq!(local.active_tab_id, local.tabs.last().map(|tab| tab.id));
}

#[test]
fn empty_store_boot_creates_a_default_space_and_terminal() {
    let mut workspace = from_json(json!({}));
    boot_workspace(&mut workspace, launch("D:/work")).unwrap();
    assert_eq!(workspace.active_id.as_deref(), Some(DEFAULT_SPACE_ID));
    let space = &workspace.spaces[0];
    assert_eq!(space.meta.name, "Default");
    assert_eq!(space.meta.root.as_deref(), Some("D:/work"));
    assert_eq!(terminal(&space.tabs[0]).cwd.as_deref(), Some("D:/work"));
    assert_eq!(space.active_tab_id, Some(space.tabs[0].id));
}

#[test]
fn unknown_schema_is_rejected() {
    assert!(matches!(
        load_workspace(br#"{"schemaVersion":2,"spaces":[]}"#),
        Err(PersistenceError::UnsupportedVersion(_))
    ));
}

#[test]
fn invalid_space_metadata_or_unrecognized_store_cannot_seed_defaults() {
    let original: Value = serde_json::from_slice(V090).unwrap();
    for store in [
        json!({"settings": {}}),
        json!({"activeId": "default"}),
        json!({"schemaVersion": 1}),
        json!({"spaces": null}),
        json!({"spaces": [{"id": "default"}]}),
        json!({"spaces": [], "settings": {}}),
        json!({"spaces": [original["spaces"][0].clone(), original["spaces"][0].clone()]}),
    ] {
        let bytes = serde_json::to_vec(&store).unwrap();
        assert!(load_workspace(&bytes).is_err(), "{store}");
    }
}

#[test]
fn explicit_launch_creates_a_local_space_if_only_wsl_is_restored() {
    let mut workspace = load_workspace(MAIN).unwrap();
    workspace.spaces.remove(0);
    let wsl = workspace.spaces[0].clone();
    boot_workspace(&mut workspace, launch("D:/work")).unwrap();
    assert_eq!(workspace.spaces[0], wsl);
    let local = &workspace.spaces[1];
    assert_eq!(workspace.active_id(), Some(local.meta.id.as_str()));
    assert_eq!(local.meta.env, WorkspaceEnv::Local);
    assert_eq!(terminal(&local.tabs[0]).cwd.as_deref(), Some("D:/work"));
}

#[test]
fn inactive_space_saves_the_selected_id_at_its_new_position() {
    let mut workspace = load_workspace(MAIN).unwrap();
    let local = &mut workspace.spaces[0];
    let editor = local.active_tab_id.unwrap();
    local.tabs.swap(0, 1);
    let disk = disk_value(&workspace);
    assert_eq!(disk["state:default"]["activeTabIndex"], 0);
    assert_eq!(
        active_tab_ids(&workspace)[0],
        ("default".into(), Some(editor))
    );
    let restored = from_json(disk);
    let local = &restored.spaces[0];
    assert!(matches!(local.tabs[0].kind, TabKind::Editor { .. }));
    assert_eq!(local.active_tab_id, Some(local.tabs[0].id));
}

#[test]
fn both_markers_absent_one_or_mixed_versions_validate_independently() {
    let mut base: Value = serde_json::from_slice(V090).unwrap();
    for version in [None, Some(json!(1))] {
        for schema in [None, Some(json!(1))] {
            let mut doc = base.clone();
            match &version {
                Some(v) => doc["version"] = v.clone(),
                None => {
                    doc.as_object_mut().unwrap().remove("version");
                }
            }
            match &schema {
                Some(v) => doc["schemaVersion"] = v.clone(),
                None => {
                    doc.as_object_mut().unwrap().remove("schemaVersion");
                }
            }
            let workspace = from_json(doc.clone());
            let saved = disk_value(&workspace);
            assert_eq!(saved["version"], json!(1));
            assert_eq!(saved["schemaVersion"], json!(1));
        }
    }
    // Unequal or future markers are rejected before anything is written.
    for (version, schema) in [
        (json!(1), json!(2)),
        (json!(2), json!(1)),
        (json!(0), json!(1)),
        (json!("1"), json!(1)),
        (json!(1.0), json!(1)),
    ] {
        let mut doc = base.clone();
        doc["version"] = version;
        doc["schemaVersion"] = schema;
        assert!(
            load_workspace(&serde_json::to_vec(&doc).unwrap()).is_err(),
            "{doc}"
        );
    }
    base["version"] = json!(2);
    assert!(matches!(
        load_workspace(&serde_json::to_vec(&base).unwrap()),
        Err(PersistenceError::UnsupportedVersion(_))
    ));
}

#[test]
fn remote_fixture_preserves_raw_env_unknown_fields_and_hints() {
    let workspace = load_workspace(REMOTE).unwrap();
    assert!(workspace.is_remote_preserved("sp-ssh"));
    assert!(!workspace.is_remote_preserved("default"));
    let terminal = terminal(&workspace.spaces[0].tabs[0]);
    let leaf = terminal.tree.leaf_ids().len();
    assert_eq!(leaf, 2);
    let sizes = match &terminal.tree {
        PaneNode::Split { sizes, .. } => sizes.clone(),
        _ => unreachable!(),
    };
    assert_eq!(sizes, [60.0, 40.0]);
    let saved = disk_value(&workspace);
    assert_eq!(saved["version"], json!(1));
    assert_eq!(saved["schemaVersion"], json!(1));
    assert_eq!(saved["state:orphan-space"]["tabs"], json!([]));
    assert_eq!(saved["futureRootField"], json!([1, 2, 3]));
    assert!(saved["spaces"][1]["env"]["kind"] == json!("ssh"));
    assert_eq!(saved["spaces"][0]["view"], json!("main"));
    assert_eq!(saved["spaces"][0]["hostWindowLabel"], json!("main"));
    assert_eq!(saved["spaces"][0]["futureSpaceField"]["kept"], true);
    let tabs = saved["state:default"]["tabs"].as_array().unwrap();
    assert_eq!(tabs[0]["kind"], json!("terminal"));
    assert_eq!(tabs[0]["futureTabField"], true);
    let children = tabs[0]["tree"]["children"].as_array().unwrap();
    assert_eq!(children[0]["paneId"], json!("pane_7"));
    assert_eq!(children[0]["futureLeafField"], json!("x"));
    assert_eq!(children[0]["session"]["sessionId"], json!("sess-1"));
    assert_eq!(children[1]["ptyId"], json!(42));
    assert_eq!(saved["state:default"]["futureStateField"], json!("kept"));
    // Remote cwd candidates are never authorized as local paths.
    assert!(restored_cwds(&workspace)
        .iter()
        .all(|(_, path)| path != "/srv/app"));
    // Second save is byte-stable after the first conversion.
    assert_eq!(
        save_workspace(&from_json(saved.clone())).unwrap(),
        save_workspace(&from_json(saved)).unwrap()
    );
}

#[test]
fn malformed_docs_are_rejected_without_booting_a_fresh_model() {
    let doc: Value = serde_json::from_slice(V090).unwrap();
    for bad in [
        {
            let mut d = doc.clone();
            d["state:default"]["tabs"][0]["tree"]["children"][0]["paneId"] = json!("pane_1");
            d["state:default"]["tabs"][0]["tree"]["children"][1]["paneId"] = json!("pane_1");
            d
        },
        {
            let mut d = doc.clone();
            d["state:default"]["tabs"][1]["id"] = json!(7);
            d["state:default"]["tabs"][2]["id"] = json!(7);
            d
        },
        {
            let mut d = doc.clone();
            d["spaces"][0]["view"] = json!("a");
            d["spaces"][0]["hostWindowLabel"] = json!("b");
            d
        },
        {
            let mut d = doc.clone();
            d["state:default"]["tabs"][0]["local"] = json!(true);
            d
        },
        {
            let mut d = doc.clone();
            d["state:default"]["tabs"][0]["tree"]["ratios"] = json!([0.5]);
            d
        },
    ] {
        assert!(
            load_workspace(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "{bad}"
        );
    }
    for non_object in [json!([]), json!("spaces"), json!(42), json!(null)] {
        assert!(load_workspace(&serde_json::to_vec(&non_object).unwrap()).is_err());
    }
    assert!(load_workspace(b"{not json").is_err());
    assert!(load_workspace(b"").is_err());
}

#[test]
fn backup_path_and_exclusive_create_are_disposable_dir_safe() {
    let dir = std::env::temp_dir().join(format!(
        "tyller-workspace-backup-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let store = dir.join("tyller-spaces.json");
    std::fs::write(&store, REMOTE).unwrap();
    let backup = crate::workspace::persistence::backup_path(&store);
    crate::workspace::persistence::ensure_backup(&store, REMOTE).unwrap();
    assert_eq!(std::fs::read(&backup).unwrap(), REMOTE);
    // A different existing backup is never overwritten.
    assert!(crate::workspace::persistence::ensure_backup(&store, V090).is_err());
    // Same bytes are an idempotent no-op.
    crate::workspace::persistence::ensure_backup(&store, REMOTE).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

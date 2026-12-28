use super::*;
use std::path::PathBuf;

fn session(path: PathBuf) -> Session {
    let mut model = tyller_state::workspace::Workspace::new();
    tyller_state::workspace::persistence::boot_workspace(
        &mut model,
        tyller_state::workspace::persistence::BootOptions {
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
        deadline: std::time::Instant::now(),
        scheduled: false,
        stamp: tyller_state::workspace::Stamp::new(tyller_state::workspace::BootId(
            "test-boot".into(),
        )),
        pty_base: None,
    }
}

#[test]
fn path_open_answer_uses_close_plan_and_hides_other_spaces() {
    use tyller_state::workspace::{OpenTab, WorkspaceCommand};
    let temp = tempfile::tempdir().unwrap();
    let mut sess = session(temp.path().join("ws.json"));
    let a = sess.model.spaces()[0].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::OpenTab {
                space_id: a.clone(),
                tab: OpenTab::Editor {
                    path: "/a".into(),
                    pin: true,
                },
                activate: true,
            },
            1.0,
        )
        .unwrap();
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Other".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let b = sess.model.spaces()[1].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::OpenTab {
                space_id: b.clone(),
                tab: OpenTab::Markdown {
                    path: "/work/notes.md".into(),
                },
                activate: false,
            },
            3.0,
        )
        .unwrap();
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Dirty".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            4.0,
        )
        .unwrap();
    let c = sess.model.spaces()[2].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::OpenTab {
                space_id: c.clone(),
                tab: OpenTab::Editor {
                    path: "/dirty.ts".into(),
                    pin: true,
                },
                activate: false,
            },
            5.0,
        )
        .unwrap();
    let dirty_tab = sess.model.spaces()[2]
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, tyller_state::workspace::TabKind::Editor { .. }))
        .unwrap()
        .id;
    sess.model
        .apply(
            WorkspaceCommand::SetEditorDirty {
                tab_id: dirty_tab,
                dirty: true,
            },
            6.0,
        )
        .unwrap();
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Remote".into(),
                root: None,
                env: WorkspaceEnv::Ssh {
                    host: tyller_state::workspace::SshHost::try_from("box".to_string()).unwrap(),
                },
            },
            7.0,
        )
        .unwrap();
    let d = sess.model.spaces()[3].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::OpenTab {
                space_id: d.clone(),
                tab: OpenTab::Editor {
                    path: "/remote.ts".into(),
                    pin: true,
                },
                activate: false,
            },
            8.0,
        )
        .unwrap();

    let granted: BTreeSet<String> = [a.clone(), b.clone()].into_iter().collect();
    assert_eq!(
        path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/a").unwrap(),
        PathOpenAnswer {
            open: true,
            another_space: false
        }
    );
    assert_eq!(
        path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/work").unwrap(),
        PathOpenAnswer {
            open: true,
            another_space: false
        }
    );
    assert_eq!(
        path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/dirty.ts").unwrap(),
        PathOpenAnswer {
            open: true,
            another_space: true
        }
    );
    assert_eq!(
        path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/remote.ts").unwrap(),
        PathOpenAnswer {
            open: false,
            another_space: false
        }
    );
    let ssh_env = WorkspaceEnv::Ssh {
        host: tyller_state::workspace::SshHost::try_from("box".to_string()).unwrap(),
    };
    assert_eq!(
        path_open_answer(&sess.model, &granted, &ssh_env, "/a").unwrap(),
        PathOpenAnswer {
            open: false,
            another_space: false
        }
    );
    assert_eq!(
        path_open_answer(&sess.model, &granted, &ssh_env, "/remote.ts").unwrap(),
        PathOpenAnswer {
            open: true,
            another_space: true
        }
    );
    let ssh_granted: BTreeSet<String> = [d.clone()].into_iter().collect();
    assert_eq!(
        path_open_answer(&sess.model, &ssh_granted, &ssh_env, "/remote.ts").unwrap(),
        PathOpenAnswer {
            open: true,
            another_space: false
        }
    );
    assert_eq!(
        path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "")
            .unwrap_err()
            .code,
        "invalid_request"
    );

    let unbooted = WorkspaceService::default();
    let scope = AccessScope {
        device_id: "d1".into(),
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch: 0,
        space_ids: granted,
    };
    assert_eq!(
        unbooted
            .remote_path_open(&scope, &WorkspaceEnv::Local, "/a")
            .unwrap_err()
            .code,
        "workspace_unavailable"
    );
}

#[test]
fn app_gap_maps_past_hidden_tabs() {
    // Full list: 0 visible, 1 private, 2 visible, 3 private.
    let visible = [0, 2];
    assert_eq!(full_gap(&visible, 0), Some(0));
    assert_eq!(full_gap(&visible, 1), Some(2));
    assert_eq!(full_gap(&visible, 2), Some(3));
    assert_eq!(full_gap(&visible, 3), None);
    assert_eq!(full_gap(&[], 0), None);
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

#[test]
fn reorder_must_list_exactly_granted() {
    let live = ids(&["a", "b", "c", "d"]);
    let granted: BTreeSet<String> = ids(&["a", "c"]).into_iter().collect();
    // Missing one granted, extra ungranted, duplicate -> all invalid.
    let err = reorder_full(&live, &granted, &ids(&["a"])).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let err = reorder_full(&live, &granted, &ids(&["a", "b", "c"])).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let err = reorder_full(&live, &granted, &ids(&["a", "a"])).unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn reorder_keeps_ungranted_slots() {
    let live = ids(&["a", "b", "c", "d"]);
    let granted: BTreeSet<String> = ids(&["a", "c"]).into_iter().collect();
    let full = reorder_full(&live, &granted, &ids(&["c", "a"])).unwrap();
    assert_eq!(full, ids(&["c", "b", "a", "d"]));
}

#[test]
fn a_page_takes_the_spaces_of_a_closed_tab_of_its_device_only() {
    let (old, new, other) = ("remote-aa-1", "remote-aa-2", "remote-bb-1");
    let mut model = Workspace::new();
    for name in ["one", "two", "three"] {
        let (name, root, env) = (name.into(), None, WorkspaceEnv::Local);
        model
            .apply(WorkspaceCommand::CreateSpace { name, root, env }, 1.0)
            .unwrap();
    }
    let id: Vec<String> = model.spaces().iter().map(|s| s.meta.id.clone()).collect();
    let mut views = [None, Some(old), Some(other)].into_iter();
    for space in model.spaces_mut() {
        space.meta.view = views.next().flatten().map(String::from);
    }
    let mut seen = HashMap::new();
    let mut look = |model: &mut Workspace, label: &str, closed: &[&str]| {
        let closed = ids(closed);
        let page = PageLooks {
            label,
            device_id: "aa",
            headless: false,
            closed: &closed,
            shown: None,
        };
        page_spaces(model, &page, &mut seen, |_| true)
    };
    assert_eq!(look(&mut model, old, &[]), PageSpaces::Shown);
    // The first tab is still connected: nothing of it, main or the other device.
    assert_eq!(look(&mut model, new, &[]), PageSpaces::None);
    assert_eq!(
        look(&mut model, new, &[old]),
        PageSpaces::Took(vec![id[1].clone()])
    );
    assert_eq!(look(&mut model, new, &[]), PageSpaces::Shown);
    // The first tab wakes: it is told, also when the new one sleeps by now.
    assert_eq!(
        look(&mut model, old, &[new]),
        PageSpaces::Taken(id[1].clone())
    );
    // Back on main it is nobody's in particular: no question any more.
    model.reset_space_views_of(new);
    assert_eq!(look(&mut model, old, &[]), PageSpaces::None);
    let windows: Vec<&str> = model.spaces().iter().map(|s| s.meta.window()).collect();
    assert_eq!(windows, ["main", "main", other]);
}

#[test]
fn remote_remove_space_stale_epoch_deletes_nothing() {
    use crate::modules::pty::PtyState;
    use crate::modules::state_stream::StateStream;
    use crate::modules::web_remote::access::AccessScope;
    use crate::modules::web_remote::WebRemoteState;
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tyller_state::workspace::{BootId, Stamp, WorkspaceCommand, WorkspaceEnv};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ws.json");
    let mut sess = session(path.clone());
    // Add a second space so removal is not "last space".
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Other".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let space_id = sess.model.spaces()[0].meta.id.clone();
    let stamp = sess.stamp.clone();

    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(sess);

    let web_state = WebRemoteState::default();
    let (device, _) = web_state.devices().add_with_grant_and_spaces(
        "phone",
        crate::modules::web_remote::Grant::ALL,
        std::collections::BTreeSet::from([space_id.clone()]),
    );

    let app = mock_builder()
        .manage(service.clone())
        .manage(web_state)
        .manage(StateStream::default())
        .manage(PtyState::default())
        .build(mock_context(noop_assets()))
        .unwrap();

    let scope = AccessScope {
        device_id: device.id.clone(),
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch: 0, // stale
        space_ids: std::collections::BTreeSet::from([space_id.clone()]),
    };
    let err = service
        .remote_remove_space(app.handle(), &scope, &space_id, true, &stamp)
        .unwrap_err();
    assert_eq!(err.code, "grant_changed");
    // space still present
    let present = service
        .with_session(|s| Ok(s.model.spaces().iter().any(|sp| sp.meta.id == space_id)))
        .unwrap();
    assert!(present);

    let scope_ok = AccessScope {
        device_id: device.id.clone(),
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch: 1,
        space_ids: std::collections::BTreeSet::from([space_id.clone()]),
    };
    let err = service
        .remote_remove_space(app.handle(), &scope_ok, &space_id, false, &stamp)
        .unwrap_err();
    assert_eq!(
        (err.code.as_str(), err.message.as_str()),
        ("confirmation_required", "1 open tabs")
    );
    let result = service
        .remote_remove_space(app.handle(), &scope_ok, &space_id, true, &stamp)
        .unwrap();
    assert_eq!(result, serde_json::Value::Null);
    let present = service
        .with_session(|s| Ok(s.model.spaces().iter().any(|sp| sp.meta.id == space_id)))
        .unwrap();
    assert!(!present);
    // epoch rose
    let epoch = app
        .state::<WebRemoteState>()
        .devices()
        .authenticate("")
        .map(|c| c.grant_epoch);
    // device epoch via inventory
    let inv = app.state::<WebRemoteState>().devices().inventory();
    // Self-deletion keeps the grant epoch unchanged.
    assert_eq!(inv[0].grant_epoch, 1);
    let _ = epoch;
    let _ = Stamp::new(BootId("x".into()));
}

#[test]
fn remote_close_tab_confirmation_contract() {
    use crate::modules::pty::PtyState;
    use crate::modules::state_stream::StateStream;
    use crate::modules::web_remote::access::AccessScope;
    use crate::modules::web_remote::WebRemoteState;
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tempfile::tempdir;
    use tyller_state::workspace::WorkspaceCommand;

    let temp = tempdir().unwrap();
    let path = temp.path().join("ws.json");
    let mut sess = session(path.clone());
    // open a file so there is an editor tab
    let space_id = sess.model.spaces()[0].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::OpenTab {
                space_id: space_id.clone(),
                tab: tyller_state::workspace::OpenTab::Editor {
                    path: "/launch/main.rs".to_owned(),
                    pin: true,
                },
                activate: true,
            },
            1.0,
        )
        .unwrap();
    let tab_id = sess.model.spaces()[0]
        .tabs
        .iter()
        .find(|t| matches!(t.kind, tyller_state::workspace::TabKind::Editor { .. }))
        .unwrap()
        .id;
    sess.model
        .apply(
            WorkspaceCommand::SetEditorDirty {
                tab_id,
                dirty: true,
            },
            0.0,
        )
        .unwrap();
    let stamp = sess.stamp.clone();

    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(sess);

    let web_state = WebRemoteState::default();
    let (device, token) = web_state.devices().add_with_grant_and_spaces(
        "phone",
        crate::modules::web_remote::Grant::ALL,
        std::collections::BTreeSet::from([space_id.clone()]),
    );
    let caller = web_state.devices().authenticate(&token).unwrap();
    let grant_epoch = caller.grant_epoch;

    let settings_dir = tempdir().unwrap();
    let settings_store =
        tyller_state::settings_store::SettingsStore::load(settings_dir.path(), |_, _| {}).unwrap();
    let app = mock_builder()
        .manage(service.clone())
        .manage(web_state)
        .manage(StateStream::default())
        .manage(PtyState::default())
        .manage(settings_store)
        .build(mock_context(noop_assets()))
        .unwrap();

    let scope = AccessScope {
        device_id: device.id.clone(),
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch,
        space_ids: std::collections::BTreeSet::from([space_id.clone()]),
    };

    // tab in a space not granted to the device is rejected even with confirmed
    let err = service
        .remote_close_tab(
            app.handle(),
            &scope,
            Some("space-other"),
            tab_id,
            &stamp,
            true,
        )
        .unwrap_err();
    assert_eq!(err.code, "not_found");

    // without confirmed: rejected, tab remains
    let err = service
        .remote_close_tab(app.handle(), &scope, Some(&space_id), tab_id, &stamp, false)
        .unwrap_err();
    assert_eq!(err.code, "confirmation_required");
    let still_there = service
        .with_session(|s| Ok(s.model.spaces()[0].tabs.iter().any(|t| t.id == tab_id)))
        .unwrap();
    assert!(still_there);

    // with confirmed: closed
    service
        .remote_close_tab(app.handle(), &scope, Some(&space_id), tab_id, &stamp, true)
        .unwrap();
    let gone = !service
        .with_session(|s| Ok(s.model.spaces()[0].tabs.iter().any(|t| t.id == tab_id)))
        .unwrap();
    assert!(gone);

    // a second page closes the same tab: nothing is left to close
    let stamp = service.remote_stamp().unwrap();
    let err = service
        .remote_close_tab(app.handle(), &scope, Some(&space_id), tab_id, &stamp, true)
        .unwrap_err();
    assert_eq!(err.code, "tab_gone");
}

#[test]
fn remote_name_trims_and_rejects_bad_names() {
    assert_eq!(remote_name("  Space 1 ").unwrap(), "Space 1");
    for bad in ["", "   ", &"x".repeat(65), "bad\nname"] {
        assert_eq!(remote_name(bad).unwrap_err().code, "invalid_request");
    }
    assert_eq!(remote_name(&"x".repeat(64)).unwrap().len(), 64);
}

struct PaneFixture {
    app: tauri::App<tauri::test::MockRuntime>,
    service: WorkspaceService,
    scope: AccessScope,
    space_a: String,
    space_b: String,
    tab_a: u32,
    tab_b: u32,
    stamp: Stamp,
    _dir: tempfile::TempDir,
}

fn pane_fixture(grant: crate::modules::web_remote::Grant) -> PaneFixture {
    use crate::modules::pty::PtyState;
    use crate::modules::web_remote::WebRemoteState;
    use tauri::test::{mock_builder, mock_context, noop_assets};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ws.json");
    let mut sess = session(path);
    let space_a = sess.model.spaces()[0].meta.id.clone();
    let tab_a = sess.model.spaces()[0].tabs[0].id;
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Other".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let space_b = sess.model.spaces()[1].meta.id.clone();
    let tab_b = sess.model.spaces()[1].tabs[0].id;
    let stamp = sess.stamp.clone();
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(sess);
    let web = WebRemoteState::default();
    let (device, token) = web.devices().add_with_grant_and_spaces(
        "browser",
        grant,
        [space_a.clone(), space_b.clone()].into(),
    );
    let epoch = web.devices().authenticate(&token).unwrap().grant_epoch;
    let scope = AccessScope {
        device_id: device.id,
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch: epoch,
        space_ids: [space_a.clone(), space_b.clone()].into(),
    };
    let app = mock_builder()
        .manage(service.clone())
        .manage(web)
        .manage(StateStream::default())
        .manage(PtyState::default())
        .build(mock_context(noop_assets()))
        .unwrap();
    PaneFixture {
        app,
        service,
        scope,
        space_a,
        space_b,
        tab_a,
        tab_b,
        stamp,
        _dir: dir,
    }
}

#[test]
fn a_closed_tab_is_gone_and_one_out_of_reach_is_not() {
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    let app = fixture.app.handle();
    let focus = PaneAction::Cycle { forward: true };
    let only_b = AccessScope {
        space_ids: [fixture.space_b.clone()].into(),
        ..fixture.scope.clone()
    };
    for (scope, tab, code) in [
        (&fixture.scope, 999, "tab_gone"),
        (&only_b, fixture.tab_a, "not_found"),
    ] {
        let (service, stamp) = (&fixture.service, &fixture.stamp);
        let edge = tyller_state::workspace::TabEdge::Before;
        for error in [
            service
                .remote_pane(app, scope, tab, focus.clone(), stamp)
                .unwrap_err(),
            service
                .remote_move_tab(app, scope, tab, &fixture.space_b, stamp)
                .unwrap_err(),
            service
                .remote_place_tab(app, scope, tab, fixture.tab_b, edge, stamp)
                .unwrap_err(),
            service
                .remote_place_tab(app, scope, fixture.tab_b, tab, edge, stamp)
                .unwrap_err(),
            service.remote_missing_tab(tab),
        ] {
            assert_eq!(error.code, code, "{}", error.message);
            assert!(error.message.ends_with('.'), "{}", error.message);
        }
    }
}

#[test]
fn remote_pane_splits_with_tabs_grant_and_refuses_without_it() {
    use tyller_state::workspace::pane::SplitDir;
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    let leaf = fixture
        .service
        .remote_pane(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            PaneAction::Split {
                direction: SplitDir::Row,
            },
            &fixture.stamp,
        )
        .unwrap();
    assert!(leaf.split);
    assert!(leaf.leaf.is_some());
    let leaves = fixture
        .service
        .with_session(|s| {
            let space = s
                .model
                .spaces()
                .iter()
                .find(|s| s.meta.id == fixture.space_a)
                .unwrap();
            let tyller_state::workspace::TabKind::Terminal(terminal) = &space.tabs[0].kind else {
                panic!("terminal tab");
            };
            Ok(terminal.tree.leaf_ids().len())
        })
        .unwrap();
    assert_eq!(leaves, 2);

    let refused = pane_fixture(crate::modules::web_remote::Grant {
        input: true,
        tabs: false,
        app: false,
    });
    let err = refused
        .service
        .remote_pane(
            refused.app.handle(),
            &refused.scope,
            refused.tab_a,
            PaneAction::Split {
                direction: SplitDir::Row,
            },
            &refused.stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "forbidden");
    let leaves = refused
        .service
        .with_session(|s| {
            let space = s
                .model
                .spaces()
                .iter()
                .find(|s| s.meta.id == refused.space_a)
                .unwrap();
            let tyller_state::workspace::TabKind::Terminal(terminal) = &space.tabs[0].kind else {
                panic!("terminal tab");
            };
            Ok(terminal.tree.leaf_ids().len())
        })
        .unwrap();
    assert_eq!(leaves, 1);
}

#[test]
fn remote_pane_refuses_ungranted_space_stale_stamp_and_set_cwd() {
    use tyller_state::workspace::pane::SplitDir;
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    let other_only = AccessScope {
        space_ids: [fixture.space_b.clone()].into_iter().collect(),
        ..fixture.scope.clone()
    };
    let err = fixture
        .service
        .remote_pane(
            fixture.app.handle(),
            &other_only,
            fixture.tab_a,
            PaneAction::Cycle { forward: true },
            &fixture.stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "not_found");
    let stale = Stamp {
        rev: "999".into(),
        ..fixture.stamp.clone()
    };
    let err = fixture
        .service
        .remote_pane(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            PaneAction::Cycle { forward: true },
            &stale,
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_revision");
    let err = fixture
        .service
        .remote_pane(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            PaneAction::SetCwd {
                leaf_id: 1,
                cwd: "/elsewhere".into(),
            },
            &fixture.stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "invalid_request");
    assert!(fixture
        .service
        .remote_pane(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            PaneAction::Cycle { forward: true },
            &fixture.stamp,
        )
        .is_ok());
    let _ = SplitDir::Row;
}

#[test]
fn a_page_splits_cards_of_granted_spaces_only() {
    use tyller_state::workspace::pane::PaneDirection;
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    let (service, app) = (&fixture.service, fixture.app.handle());
    service
        .remote_move_tab(
            app,
            &fixture.scope,
            fixture.tab_a,
            &fixture.space_b,
            &fixture.stamp,
        )
        .unwrap();
    let stamp = service.with_session(|s| Ok(s.stamp.clone())).unwrap();
    let edge = PaneDirection::Right;
    let only_a = AccessScope {
        space_ids: [fixture.space_a.clone()].into_iter().collect(),
        ..fixture.scope.clone()
    };
    for (scope, stamp, code) in [
        (&only_a, &stamp, "not_found"),
        (&fixture.scope, &fixture.stamp, "stale_revision"),
    ] {
        let refused =
            service.remote_split_card(app, scope, fixture.tab_a, fixture.tab_b, edge, stamp);
        assert_eq!(refused.unwrap_err().code, code);
    }
    service
        .remote_split_card(
            app,
            &fixture.scope,
            fixture.tab_a,
            fixture.tab_b,
            edge,
            &stamp,
        )
        .unwrap();
    let view = service
        .remote_space_view(&fixture.scope, &fixture.space_b, Some(fixture.tab_a))
        .unwrap();
    assert_eq!(view["activeTabId"], fixture.tab_a);
    let group = &view["tabGroups"][0];
    assert_eq!(group["activeTabId"], fixture.tab_a);
    assert_eq!(group["layout"]["children"][1]["activeTabId"], fixture.tab_a);
    assert_eq!(group["layout"]["children"][0]["activeTabId"], fixture.tab_b);

    let stamp = service.with_session(|s| Ok(s.stamp.clone())).unwrap();
    let join = || WorkspaceCommand::JoinCard {
        tab_id: fixture.tab_a,
        activate: false,
    };
    let refused = service.remote_edit_tab(app, &only_a, fixture.tab_a, join(), &stamp);
    assert_eq!(refused.unwrap_err().code, "not_found");
    service
        .remote_edit_tab(app, &fixture.scope, fixture.tab_a, join(), &stamp)
        .unwrap();
    let view = service
        .remote_space_view(&fixture.scope, &fixture.space_b, Some(fixture.tab_a))
        .unwrap();
    assert!(view["tabGroups"][0].get("layout").is_none());
    assert_eq!(
        view["tabGroups"][0]["tabs"],
        serde_json::json!([fixture.tab_b, fixture.tab_a])
    );
}

#[test]
fn a_page_orders_and_closes_main_tabs_of_granted_spaces_only() {
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    let (service, app) = (&fixture.service, fixture.app.handle());
    let stamp = || service.with_session(|s| Ok(s.stamp.clone())).unwrap();
    let settings_dir = tempfile::tempdir().unwrap();
    app.manage(
        tyller_state::settings_store::SettingsStore::load(settings_dir.path(), |_, _| {}).unwrap(),
    );
    let (space, tab) = (fixture.space_a.as_str(), fixture.tab_a);
    let own = WorkspaceCommand::OpenWorkspace {
        space_id: space.into(),
        cwd: None,
    };
    let own = service
        .remote_open(app, space, own, &stamp())
        .unwrap()
        .unwrap();
    service.remote_use_card(space, tab).unwrap();
    let shell = tyller_state::workspace::OpenTab::Terminal {
        cwd: None,
        blocks: false,
        private: false,
        shell: None,
    };
    let sub = WorkspaceCommand::OpenTab {
        space_id: space.into(),
        tab: shell,
        activate: false,
    };
    let sub = service
        .remote_open(app, space, sub, &stamp())
        .unwrap()
        .unwrap();
    service
        .with_session(|s| {
            s.model
                .apply(WorkspaceCommand::FocusTab { tab_id: tab }, 0.0)
                .unwrap();
            Ok(())
        })
        .unwrap();
    // A page whose tab is gone comes back on the sub tab it had, not the desktop's.
    let back = |focused, shown: &[u32]| {
        service
            .remote_page_view(&fixture.scope, space, focused, shown)
            .unwrap()["activeTabId"]
            .clone()
    };
    assert_eq!(back(Some(999), &[]), tab);
    assert_eq!(back(Some(999), &[999, own, sub, tab]), sub);
    assert_eq!(back(Some(own), &[own, sub]), own);
    let order = || -> Vec<u64> {
        let view = service
            .remote_space_view(&fixture.scope, space, Some(tab))
            .unwrap();
        view["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tab| tab["id"].as_u64())
            .collect()
    };
    let ids = |tabs: &[u32]| tabs.iter().map(|id| u64::from(*id)).collect::<Vec<_>>();
    assert_eq!(order(), ids(&[tab, sub, own]));

    let only_b = AccessScope {
        space_ids: [fixture.space_b.clone()].into_iter().collect(),
        ..fixture.scope.clone()
    };
    let reorder = WorkspaceCommand::ReorderWorkspaceByGap {
        tab_id: tab,
        gap: 2,
    };
    let close = CloseTarget::Group { tab_id: tab };
    assert!(service
        .remote_edit_tab(app, &only_b, tab, reorder.clone(), &stamp())
        .is_err());
    assert!(service
        .remote_close(app, &only_b, None, tab, close.clone(), &stamp(), true)
        .is_err());
    assert_eq!(order(), ids(&[tab, sub, own]), "nothing changed");

    service
        .remote_edit_tab(app, &fixture.scope, tab, reorder, &stamp())
        .unwrap();
    assert_eq!(order(), ids(&[own, tab, sub]));
    service
        .remote_close(app, &fixture.scope, None, tab, close, &stamp(), true)
        .unwrap();
    assert_eq!(order(), ids(&[own]));
}

#[test]
fn remote_move_and_place_tab_succeed_and_refuse_ungranted_stale_and_env() {
    use tyller_state::workspace::TabEdge;
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    // moveTab across granted spaces
    fixture
        .service
        .remote_move_tab(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            &fixture.space_b,
            &fixture.stamp,
        )
        .unwrap();
    let (in_a, in_b, moved_stamp) = fixture
        .service
        .with_session(|s| {
            Ok((
                s.model
                    .spaces()
                    .iter()
                    .find(|s| s.meta.id == fixture.space_a)
                    .unwrap()
                    .tabs
                    .iter()
                    .any(|t| t.id == fixture.tab_a),
                s.model
                    .spaces()
                    .iter()
                    .find(|s| s.meta.id == fixture.space_b)
                    .unwrap()
                    .tabs
                    .iter()
                    .any(|t| t.id == fixture.tab_a),
                s.stamp.clone(),
            ))
        })
        .unwrap();
    assert!(!in_a);
    assert!(in_b);

    // placeTab next to tab_b (both in space B now)
    fixture
        .service
        .remote_place_tab(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            fixture.tab_b,
            TabEdge::Before,
            &moved_stamp,
        )
        .unwrap();
    let order = fixture
        .service
        .with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .find(|s| s.meta.id == fixture.space_b)
                .unwrap()
                .tabs
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>())
        })
        .unwrap();
    assert_eq!(order, vec![fixture.tab_a, fixture.tab_b]);

    // target space not granted
    let only_a = AccessScope {
        space_ids: [fixture.space_a.clone()].into_iter().collect(),
        ..fixture.scope.clone()
    };
    let err = fixture
        .service
        .remote_move_tab(
            fixture.app.handle(),
            &only_a,
            fixture.tab_a,
            &fixture.space_b,
            &moved_stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "not_found");
    // source tab/space not granted
    let only_b = AccessScope {
        space_ids: [fixture.space_b.clone()].into_iter().collect(),
        ..fixture.scope.clone()
    };
    let err = fixture
        .service
        .remote_move_tab(
            fixture.app.handle(),
            &only_b,
            fixture.tab_b,
            &fixture.space_a,
            &moved_stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "not_found");
    // stale stamp
    let err = fixture
        .service
        .remote_place_tab(
            fixture.app.handle(),
            &fixture.scope,
            fixture.tab_a,
            fixture.tab_b,
            TabEdge::After,
            &fixture.stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_revision");

    // cross-environment move is refused even for a non-terminal tab
    let cross = pane_fixture(crate::modules::web_remote::Grant::ALL);
    cross
        .service
        .with_session(|s| {
            s.model
                .spaces_mut()
                .iter_mut()
                .find(|s| s.meta.id == cross.space_b)
                .unwrap()
                .meta
                .env = WorkspaceEnv::Ssh {
                host: tyller_state::workspace::SshHost::try_from("host-b".to_string()).unwrap(),
            };
            Ok(())
        })
        .unwrap();
    let err = cross
        .service
        .remote_move_tab(
            cross.app.handle(),
            &cross.scope,
            cross.tab_a,
            &cross.space_b,
            &cross.stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let err = cross
        .service
        .remote_place_tab(
            cross.app.handle(),
            &cross.scope,
            cross.tab_a,
            cross.tab_b,
            TabEdge::After,
            &cross.stamp,
        )
        .unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn protected_hosted_ids_includes_a_private_hosted_shell() {
    use crate::modules::pty::hosted_client::HOSTED_HOST;
    use tyller_state::workspace::{HostId, PtyInstanceId, SessionId};
    let mut sess = session(PathBuf::from("unused"));
    sess.model.ensure_pane_ids().unwrap();
    {
        let space = &mut sess.model.spaces_mut()[0];
        let tyller_state::workspace::TabKind::Terminal(terminal) = &mut space.tabs[0].kind else {
            panic!("terminal tab");
        };
        terminal.private = true;
        let tyller_state::workspace::PaneNode::Leaf {
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } = &mut terminal.tree
        else {
            panic!("leaf pane");
        };
        *host_id = Some(HostId(HOSTED_HOST.to_owned()));
        *session_id = Some(SessionId("host-123".into()));
        *pty_instance = Some(PtyInstanceId("inst".into()));
        *pty_id = Some(123);
    }
    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(sess);
    assert!(service.protected_hosted_ids().contains(&123));
}

#[test]
fn moving_only_tab_of_active_space_from_browser_keeps_active_id() {
    use crate::modules::pty::PtyState;
    use tauri::test::{mock_builder, mock_context, noop_assets};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ws.json");
    let mut sess = session(path);
    let a = sess.model.spaces()[0].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Other".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            2.0,
        )
        .unwrap();
    let b = sess.model.spaces()[1].meta.id.clone();
    sess.model
        .apply(
            WorkspaceCommand::SwitchSpace {
                space_id: a.clone(),
            },
            3.0,
        )
        .unwrap();
    let tab = sess.model.spaces()[0].tabs[0].id;
    let stamp = sess.stamp.clone();

    let service = WorkspaceService::default();
    *service.0.session.lock().unwrap() = Some(sess);
    let app = mock_builder()
        .manage(service.clone())
        .manage(StateStream::default())
        .manage(PtyState::default())
        .build(mock_context(noop_assets()))
        .unwrap();
    let scope = AccessScope {
        device_id: "d1".into(),
        tab: String::new(),
        session_id: String::new(),
        document_id: String::new(),
        grant_epoch: 0,
        space_ids: [a.clone(), b.clone()].into(),
    };

    service
        .remote_move_tab(app.handle(), &scope, tab, &b, &stamp)
        .unwrap();
    let (active, holding) = service
        .with_session(|session| {
            Ok((
                session.model.active_id().map(str::to_owned),
                session
                    .model
                    .space_for_tab(tab)
                    .map(|space| space.meta.id.clone()),
            ))
        })
        .unwrap();
    assert_eq!(active, Some(a));
    assert_eq!(holding, Some(b));
}

#[test]
fn shared_open_keeps_the_selected_space_and_focus_per_page() {
    let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
    let web = fixture
        .app
        .state::<crate::modules::web_remote::WebRemoteState>();
    let mut lock = fixture.service.0.session.lock().unwrap();
    let model = &mut lock.as_mut().unwrap().model;
    model.spaces_mut()[0].meta.view = Some("remote-device-first".into());
    model.spaces_mut()[1].meta.view = Some("remote-device-second".into());
    let active = model.active_id().unwrap().to_owned();
    let before = serde_json::to_value(&model.spaces()[0].tabs).unwrap();
    drop(lock);
    for label in [
        "remote-device-first",
        "remote-device-second",
        "remote-other-first",
    ] {
        let workspace = fixture
            .service
            .remote_workspace_view(
                &fixture.scope,
                &web.devices(),
                Some(&fixture.space_a),
                Some(label),
            )
            .unwrap();
        assert_eq!(workspace["activeId"], fixture.space_a);
        let page = fixture
            .service
            .remote_page_view(&fixture.scope, &fixture.space_a, Some(fixture.tab_a), &[])
            .unwrap();
        assert_eq!(page["activeTabId"], fixture.tab_a);
        assert_eq!(page["tabs"], before);
    }
    let lock = fixture.service.0.session.lock().unwrap();
    let model = &lock.as_ref().unwrap().model;
    assert_eq!(model.active_id(), Some(active.as_str()));
    assert_eq!(model.spaces()[0].meta.window(), "remote-device-first");
    assert_eq!(model.spaces()[1].meta.window(), "remote-device-second");
}

#[test]
fn space_confirmation_covers_memory_or_chat_even_with_no_tabs() {
    use super::super::coordinator_bot::{journal, SpaceKey};
    let temp = tempfile::tempdir().unwrap();
    let s = session(temp.path().join("ws.json"));
    let meta = &s.model.spaces()[0].meta;
    let target = CloseTarget::Space {
        space_id: meta.id.clone(),
    };
    let key = SpaceKey {
        id: meta.id.clone(),
        root: meta.root.clone().unwrap_or_default(),
    };
    let dir = journal::directory(&s.path, &key).unwrap();
    assert!(!s.confirm_space(&target, 0));
    assert!(s.confirm_space(&target, 1));
    assert!(!dir.exists());
    std::fs::create_dir_all(dir.join("memory")).unwrap();
    assert!(s.confirm_space(&target, 0));
    assert!(dir.join("memory").exists());
    assert!(!s.confirm_space(&CloseTarget::Window, 0));
}

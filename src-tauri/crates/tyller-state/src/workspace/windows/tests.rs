use super::super::close::{ClosePolicy, CloseTarget};
use super::*;

fn add(w: &mut Workspace, name: &str) -> String {
    w.apply(
        WorkspaceCommand::CreateSpace {
            name: name.into(),
            root: None,
            env: WorkspaceEnv::Local,
        },
        1.,
    )
    .unwrap();
    w.active_id().unwrap().into()
}

#[test]
fn a_headless_page_hosts_every_space_and_can_delete_them_until_the_last() {
    let mut w = Workspace::new();
    let a = add(&mut w, "A");
    let b = add(&mut w, "B");
    let c = add(&mut w, "C");
    let page = "remote-d-t";
    w.transfer_space(&c, &format!("space-{c}"), true, 2.)
        .unwrap();
    assert_eq!(
        w.host_main_spaces(page, |id| id != c),
        [a.clone(), b.clone()]
    );
    assert!(w.host_main_spaces(page, |_| true).is_empty());
    let delete = |w: &mut Workspace, id: &str| {
        let policy = ClosePolicy {
            confirm_running_terminal: false,
        };
        let target = CloseTarget::Space {
            space_id: id.into(),
        };
        let plan = w.close_plan(target, policy, |_| false)?;
        w.apply_close(plan, policy, |_| false)
    };
    let active = w.active_id().unwrap().to_owned();
    let other = if active == a { b } else { a };
    delete(&mut w, &active).unwrap();
    assert_eq!(w.active_id(), Some(other.as_str()));
    // Only the focus window's space is left beside it: main keeps one.
    assert!(matches!(
        delete(&mut w, &other),
        Err(WorkspaceError::LastSpace)
    ));
    let private = OpenTab::Terminal {
        cwd: None,
        blocks: false,
        private: true,
        shell: None,
    };
    let tab = w
        .apply_for_browser(
            WorkspaceCommand::OpenTab {
                space_id: other.clone(),
                tab: private,
                activate: true,
            },
            3.,
        )
        .unwrap()
        .unwrap();
    assert_eq!(w.leave_page(page), Err(1));
    assert_eq!(w.active_for_window("main"), Some(other.as_str()));
    let policy = ClosePolicy {
        confirm_running_terminal: false,
    };
    let plan = w
        .close_plan(CloseTarget::Tab { tab_id: tab }, policy, |_| false)
        .unwrap();
    w.apply_close(plan, policy, |_| false).unwrap();
    assert_eq!(w.leave_page(page), Ok(vec![other.clone()]));
    assert_eq!(w.active_for_window("main"), Some(other.as_str()));
    // A browser may also take main's last space by hand.
    w.transfer_space(&other, page, false, 3.).unwrap();
    assert_eq!(w.active_for_window("main"), Some(other.as_str()));
}

#[test]
fn detached_selection_survives_main_navigation_and_returns_on_reboot() {
    let mut w = Workspace::new();
    let a = add(&mut w, "A");
    assert_eq!(
        w.transfer_space(&a, &format!("space-{a}"), true, 2.),
        Err(WorkspaceError::LastSpace)
    );
    let b = add(&mut w, "B");
    let c = add(&mut w, "C");
    let label = format!("space-{c}");
    w.transfer_space(&c, &label, true, 2.).unwrap();
    assert_eq!(w.active_id(), Some(a.as_str()));
    w.apply_in_window(
        "main",
        WorkspaceCommand::CycleSpace {
            step: Step::Previous,
        },
        3.,
    )
    .unwrap();
    assert_eq!(w.active_id(), Some(b.as_str()));
    let tab = w
        .apply_in_window(
            &label,
            WorkspaceCommand::OpenTab {
                space_id: c.clone(),
                tab: OpenTab::Preview { url: "url".into() },
                activate: true,
            },
            4.,
        )
        .unwrap();
    assert_eq!(w.space_view(&c).unwrap().active_tab_id, tab);
    assert_eq!(w.active_for_window(&label), Some(c.as_str()));
    assert_eq!(w.active_for_window("main"), Some(b.as_str()));
    assert!(w
        .apply_in_window(
            "main",
            WorkspaceCommand::FocusTab {
                tab_id: tab.unwrap()
            },
            5.
        )
        .is_err());
    assert!(w
        .apply_in_window(
            &label,
            WorkspaceCommand::SwitchSpace {
                space_id: a.clone()
            },
            5.
        )
        .is_err());
    let mut restored =
        persistence::load_workspace(&persistence::save_workspace(&w).unwrap()).unwrap();
    restored.reset_window_views();
    assert!(restored.spaces().iter().all(|s| s.meta.window() == "main"));
    w.transfer_space(&c, "main", true, 6.).unwrap();
    assert!(w.active_for_window(&label).is_none());
    assert_eq!(w.active_id(), Some(c.as_str()));
    w.transfer_space(&c, &label, true, 7.).unwrap();
    let policy = ClosePolicy {
        confirm_running_terminal: false,
    };
    let plan = w
        .close_plan(
            CloseTarget::Space {
                space_id: c.clone(),
            },
            policy,
            |_| false,
        )
        .unwrap();
    w.apply_close(plan, policy, |_| false).unwrap();
    assert!(w.active_for_window(&label).is_none());
    assert!(w.space_view(&c).is_none());
    assert_eq!(w.active_id(), Some(a.as_str()));
}

#[test]
fn private_and_dirty_tabs_stay_and_shell_identity_survives_the_round_trip() {
    let mut w = Workspace::new();
    let a = add(&mut w, "A");
    let b = add(&mut w, "B");
    let shell = w.space_view(&b).unwrap().tabs[0].clone();
    let mut blocked = vec![];
    for tab in [
        OpenTab::Terminal {
            cwd: None,
            blocks: false,
            private: true,
            shell: None,
        },
        OpenTab::Editor {
            path: "/file".into(),
            pin: true,
        },
    ] {
        blocked.push(
            w.apply(
                WorkspaceCommand::OpenTab {
                    space_id: b.clone(),
                    tab,
                    activate: true,
                },
                2.,
            )
            .unwrap()
            .unwrap(),
        );
    }
    w.apply(
        WorkspaceCommand::SetEditorDirty {
            tab_id: blocked[1],
            dirty: true,
        },
        3.,
    )
    .unwrap();
    // A shared read never runs transfer's protected-tab relocation.
    let before = serde_json::to_value(w.space_view(&b)).unwrap();
    w.apply_for_browser(
        WorkspaceCommand::SwitchSpace {
            space_id: b.clone(),
        },
        3.,
    )
    .unwrap();
    assert_eq!(serde_json::to_value(w.space_view(&b)).unwrap(), before);
    for id in &blocked {
        assert_eq!(w.space_for_tab(*id).unwrap().meta.id, b);
    }
    let label = format!("space-{b}");
    assert_eq!(w.transfer_space(&b, &label, true, 4.).unwrap().1, 2);
    for id in blocked {
        assert_eq!(w.space_for_tab(id).unwrap().meta.id, a);
    }
    w.reset_space_views_of(&label);
    assert_eq!(w.space_view(&b).unwrap().tabs, &[shell]);
    assert_eq!(w.active_id(), Some(a.as_str()));
}
#[test]
fn closing_a_focus_window_only_ends_private_shells_and_prompts_for_its_dirty_tabs() {
    let mut w = Workspace::new();
    let a = add(&mut w, "A");
    let b = add(&mut w, "B");
    let label = format!("space-{b}");
    w.transfer_space(&b, &label, true, 2.).unwrap();
    let shell = w.space_view(&b).unwrap().tabs[0].clone();
    let private = w
        .apply_in_window(
            &label,
            WorkspaceCommand::OpenTab {
                space_id: b.clone(),
                tab: OpenTab::Terminal {
                    cwd: None,
                    blocks: false,
                    private: true,
                    shell: None,
                },
                activate: true,
            },
            3.,
        )
        .unwrap()
        .unwrap();
    let mut dirty = vec![];
    for id in [&a, &b] {
        let tab_id = w
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: id.clone(),
                    tab: OpenTab::Editor {
                        path: format!("/{id}"),
                        pin: true,
                    },
                    activate: true,
                },
                4.,
            )
            .unwrap()
            .unwrap();
        w.apply(
            WorkspaceCommand::SetEditorDirty {
                tab_id,
                dirty: true,
            },
            5.,
        )
        .unwrap();
        dirty.push(tab_id);
    }
    let plan = w.focus_window_plan(&b);
    assert_eq!(plan.dirty_tab_ids, vec![dirty[1]]);
    assert!(plan.busy_leaf_ids.is_empty());
    assert_eq!(plan.close_tab_ids, vec![private, dirty[1]]);
    let out = w.close_focus_window(&b, &plan).unwrap();
    assert!(out.close_window);
    assert_eq!(out.dispose_leaf_ids.len(), 1);
    w.reset_space_views_of(&label);
    assert_eq!(w.space_view(&b).unwrap().tabs, &[shell]);
    assert!(w.space_for_tab(dirty[0]).is_some());
}
#[test]
fn a_browser_uses_main_for_shells_but_keeps_its_own_selection() {
    let mut w = Workspace::new();
    let a = add(&mut w, "A");
    let b = add(&mut w, "B");
    w.transfer_space(&b, "remote-device-tab", false, 3.)
        .unwrap();
    let meta = &w.spaces()[1].meta;
    assert_eq!(meta.window(), "remote-device-tab");
    assert_eq!(meta.terminal_window(), "main");
    w.apply_for_browser(
        WorkspaceCommand::OpenTab {
            space_id: b.clone(),
            tab: OpenTab::Preview {
                url: "http://example.org".into(),
            },
            activate: true,
        },
        4.,
    )
    .unwrap();
    assert_eq!(w.active_for_window("main"), Some(a.as_str()));
    w.reset_space_views_of("remote-device-tab");
    assert_eq!(w.active_for_window("main"), Some(a.as_str()));
    assert_eq!(w.spaces()[1].meta.window(), "main");
    w.transfer_space(&b, &format!("space-{b}"), true, 5.)
        .unwrap();
    assert_eq!(w.spaces()[1].meta.terminal_window(), format!("space-{b}"));
}

#[test]
fn opening_a_browser_space_on_main_does_not_transfer_or_replace_tabs() {
    let mut w = Workspace::new();
    add(&mut w, "first");
    let id = add(&mut w, "shared");
    w.transfer_space(&id, "remote-device-tab", false, 2.)
        .unwrap();
    let before = serde_json::to_value(&w.spaces()[1].tabs).unwrap();
    w.apply_in_window(
        "main",
        WorkspaceCommand::SwitchSpace {
            space_id: id.clone(),
        },
        3.,
    )
    .unwrap();
    assert_eq!(w.active_for_window("main"), Some(id.as_str()));
    assert_eq!(w.spaces()[1].meta.window(), "remote-device-tab");
    assert_eq!(serde_json::to_value(&w.spaces()[1].tabs).unwrap(), before);
}

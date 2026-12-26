use super::*;
use std::collections::BTreeSet;

fn add_space(model: &mut Workspace, name: &str, env: WorkspaceEnv) -> String {
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: name.into(),
                root: Some("/launch".into()),
                env,
            },
            1.0,
        )
        .unwrap();
    model.active_id().unwrap().to_owned()
}

fn first_tab(model: &Workspace, space_id: &str) -> u32 {
    model
        .spaces()
        .iter()
        .find(|space| space.meta.id == space_id)
        .unwrap()
        .tabs[0]
        .id
}

fn hosted_leaf_at(model: &Workspace, space_id: &str, tab_id: u32) -> HostedLeaf {
    let mut panes = Vec::new();
    for tab in model
        .spaces()
        .iter()
        .flat_map(|space| &space.tabs)
        .filter(|tab| tab.id == tab_id)
    {
        if let TabKind::Terminal(terminal) = &tab.kind {
            collect_pane_projections(space_id, tab_id, &terminal.tree, &mut panes);
        }
    }
    let pane = panes.into_iter().next().unwrap();
    HostedLeaf {
        target: Target {
            pane: pane.pane,
            host_id: HostId(HOSTED_HOST.to_owned()),
            session_id: SessionId("host-7".into()),
            pty_instance: tyller_state::workspace::PtyInstanceId("inst".into()),
            pty_id: 7,
        },
        tab_id,
        leaf_id: pane.leaf_id,
        blocks: false,
        private: false,
    }
}

#[test]
fn browser_reattach_focuses_saved_pane_in_space_shown_by_page() {
    let mut model = Workspace::new();
    let a = add_space(&mut model, "A", WorkspaceEnv::Local);
    let tab = first_tab(&model, &a);
    let leaf = hosted_leaf_at(&model, &a, tab);
    let label = "remote-dev-tab";
    assert_eq!(model.host_main_spaces(label, |_| true).len(), 1);
    let before_active = model.active_id().map(str::to_owned);
    let ids = BTreeSet::from([a.clone()]);
    let step = reattach_model_step(
        &mut model,
        ReattachOrigin::Browser {
            space_id: &a,
            space_ids: &ids,
        },
        Some(&leaf),
        7,
        "inst",
        |_| false,
        2.0,
    )
    .unwrap();
    assert_eq!(step.tab_id, tab);
    assert_eq!(step.space_id, a);
    assert_eq!(model.active_id().map(str::to_owned), before_active);
}

#[test]
fn browser_reattach_in_main_space_keeps_active_space() {
    let mut model = Workspace::new();
    let a = add_space(&mut model, "A", WorkspaceEnv::Local);
    let b = add_space(&mut model, "B", WorkspaceEnv::Local);
    let ids = BTreeSet::from([a.clone(), b.clone()]);
    let step = reattach_model_step(
        &mut model,
        ReattachOrigin::Browser {
            space_id: &a,
            space_ids: &ids,
        },
        None,
        7,
        "inst",
        |_| false,
        2.0,
    )
    .unwrap();
    assert_eq!(step.space_id, a);
    assert_eq!(model.space_for_tab(step.tab_id).unwrap().meta.id, a);
    assert_eq!(model.active_id(), Some(b.as_str()));
}

#[test]
fn browser_reattach_refuses_ssh_space_without_changes() {
    let mut model = Workspace::new();
    let ssh = add_space(
        &mut model,
        "Remote",
        WorkspaceEnv::Ssh {
            host: tyller_state::workspace::SshHost::try_from("box").unwrap(),
        },
    );
    let ids = BTreeSet::from([ssh.clone()]);
    let before = view_bytes(&model);
    let err = reattach_model_step(
        &mut model,
        ReattachOrigin::Browser {
            space_id: &ssh,
            space_ids: &ids,
        },
        None,
        7,
        "inst",
        |_| false,
        2.0,
    )
    .unwrap_err();
    assert_eq!(
        err,
        "a terminal of this computer opens only in a local space"
    );
    assert_eq!(view_bytes(&model), before);
}

#[test]
fn desktop_reattach_switches_to_saved_pane_space() {
    let mut model = Workspace::new();
    let a = add_space(&mut model, "A", WorkspaceEnv::Local);
    let tab = first_tab(&model, &a);
    let leaf = hosted_leaf_at(&model, &a, tab);
    let b = add_space(&mut model, "B", WorkspaceEnv::Local);
    assert_eq!(model.active_id(), Some(b.as_str()));
    let step = reattach_model_step(
        &mut model,
        ReattachOrigin::Window("main"),
        Some(&leaf),
        7,
        "inst",
        |_| true,
        3.0,
    )
    .unwrap();
    assert_eq!(step.tab_id, tab);
    assert_eq!(step.space_id, a);
    assert_eq!(model.active_id(), Some(a.as_str()));
}

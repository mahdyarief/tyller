use super::{load_workspace, save_workspace, Workspace, WorkspaceEnv};
use crate::workspace::WorkspaceCommand;
use serde_json::{json, Value};

fn toggle(id: &str, expected: u32, epoch: u32, enabled: bool) -> WorkspaceCommand {
    WorkspaceCommand::SetOrchestration {
        space_id: id.into(),
        expected_revision: expected,
        activation_epoch: epoch,
        enabled,
    }
}

#[test]
fn opt_in_roundtrips_without_enabling_a_neighbor_or_accepting_stale_changes() {
    let mut model = Workspace::new();
    for name in ["A", "B"] {
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: name.into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                1.,
            )
            .unwrap();
    }
    assert!(model
        .spaces()
        .iter()
        .all(|s| s.meta.orchestration.is_none()));
    let id = model.spaces()[0].meta.id.clone();
    let cmd = toggle(&id, 0, 0, true);
    let wire = serde_json::to_value(&cmd).unwrap();
    assert_eq!(
        wire,
        json!({"kind":"setOrchestration","spaceId":id,"enabled":true,"expectedRevision":0,"activationEpoch":0})
    );
    model.apply(cmd, 2.).unwrap();
    model
        .apply(
            WorkspaceCommand::RenameSpace {
                space_id: id.clone(),
                name: "renamed".into(),
            },
            3.,
        )
        .unwrap();
    let bytes = save_workspace(&model).unwrap();
    let mut restored = load_workspace(&bytes).unwrap();
    assert!(
        restored.spaces()[0]
            .meta
            .orchestration
            .as_ref()
            .unwrap()
            .enabled
    );
    assert!(restored.spaces()[1].meta.orchestration.is_none());
    assert!(restored.apply(toggle(&id, 0, 1, false), 4.).is_err());
    assert!(restored.apply(toggle(&id, 1, 0, false), 4.).is_err());
    restored.apply(toggle(&id, 1, 1, false), 4.).unwrap();
    restored.apply(toggle(&id, 2, 2, true), 5.).unwrap();
    assert!(restored.apply(toggle(&id, 1, 1, false), 6.).is_err());
    let mut raw: Value = serde_json::from_slice(&bytes).unwrap();
    raw["spaces"][0]["extension"] = json!(42);
    for (pointer, value) in [
        ("/spaceId", json!("different")),
        ("/env", json!({"kind":"ssh","host":"other"})),
        ("/control/activationEpoch", json!(0)),
        ("/control/enabled", json!("true")),
    ] {
        let mut changed = raw.clone();
        *changed["spaces"][0]["orchestration"]
            .pointer_mut(pointer)
            .unwrap() = value;
        let safe = load_workspace(&serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(safe.spaces()[0].meta.orchestration.is_none());
        let saved: Value = serde_json::from_slice(&save_workspace(&safe).unwrap()).unwrap();
        assert_eq!(saved["spaces"][0]["extension"], 42);
    }
}

#[test]
fn changing_environment_disables_workers_and_invalidates_old_settings() {
    let mut ws = Workspace::new();
    ws.apply(
        WorkspaceCommand::CreateSpace {
            name: "Local".into(),
            root: None,
            env: WorkspaceEnv::Local,
        },
        1.,
    )
    .unwrap();
    let id = ws.active_id().unwrap().to_owned();
    ws.apply(toggle(&id, 0, 0, true), 2.).unwrap();
    ws.switch_environment(
        &id,
        WorkspaceEnv::Wsl {
            distro: "Ubuntu".into(),
        },
        "/home/user".into(),
        3.,
    )
    .unwrap();
    let pref = ws.spaces()[0].meta.orchestration.unwrap();
    assert_eq!(
        (pref.enabled, pref.activation_epoch, pref.revision),
        (false, 2, 2)
    );
    assert!(ws.apply(toggle(&id, 1, 1, true), 4.).is_err());
}

//! Browser decisions are one-shot and restricted to the current public PTY.
use super::*;
use crate::modules::{control::ControlState, pty::hosted_client, web_remote::WebRemoteState};
use serde_json::Value;
use tyller_control_protocol::hook::HookDecision;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    request_id: String,
    decision: HookDecision,
}

fn once(decision: &HookDecision) -> bool {
    matches!(
        decision,
        HookDecision::Allow { remember: None }
            | HookDecision::Deny {
                message: None,
                interrupt: false
            }
            | HookDecision::Ask
    )
}

pub(crate) fn respond(
    app: &AppHandle,
    scope: &AccessScope,
    args: Value,
) -> Result<Value, AccessError> {
    let Answer {
        request_id,
        decision,
    } = serde_json::from_value(args)
        .map_err(|_| AccessError::invalid_request("invalid CLI decision"))?;
    if !once(&decision) {
        return Err(AccessError::denied(
            "only one-time CLI decisions are permitted",
        ));
    }
    let control = app.state::<ControlState>();
    let broker = &control.hooks().broker;
    let Some(id) = broker.pending_pty(&request_id) else {
        return Ok(Value::Bool(false));
    };
    let accepted = visit_allowed(app, scope, Some(id), |_, _, _| {
        broker.respond_for_pty(&request_id, id, decision.clone())
    })?;
    if accepted {
        if let Some(host) = hosted_client::take_host_decision(&request_id) {
            hosted_client::send_host_decision(&host, &decision)
        }
    }
    Ok(Value::Bool(accepted))
}

#[test]
fn browser_cannot_persist_or_interrupt_cli_decisions() {
    assert!(once(&HookDecision::Allow { remember: None }));
    assert!(once(&HookDecision::Deny {
        message: None,
        interrupt: false
    }));
    assert!(!once(&HookDecision::Allow { remember: Some(0) }));
    assert!(!once(&HookDecision::Deny {
        message: None,
        interrupt: true
    }));
}

#[test]
fn browser_decision_requires_current_space_grant_until_consumed() {
    use crate::modules::{
        agent_events::DecisionBroker,
        web_remote::devices::{DeviceStore, Grant, OrchestrationGrant},
    };
    let store = DeviceStore::load(None);
    let (device, _) = store.add_with_grant("test", Grant::ALL);
    let id = &device.id;
    let epoch = store
        .assign_checked(id, 1, ["a".to_owned(), "b".to_owned()].into())
        .unwrap()
        .grant_epoch;
    let broker = DecisionBroker::default();
    broker.set_window_ready("main", true);
    let act = |epoch, space, request: &str, decision| {
        store
            .with_orchestration_grant(id, epoch, space, |grant| {
                grant.cli_decisions && broker.respond_for_pty(request, 7, decision)
            })
            .unwrap_or(false)
    };
    let (first, rx) = broker.register(7, "main").unwrap();
    let allow = HookDecision::Allow { remember: None };
    // Full access decides in its own Space; another Space can be switched off.
    store
        .set_orchestration_grant(id, epoch, "b", OrchestrationGrant::default())
        .unwrap();
    let epoch = epoch + 1;
    assert!(!act(epoch, "b", &first, allow.clone()));
    assert!(act(epoch, "a", &first, allow.clone()));
    assert_eq!(rx.try_recv().unwrap(), allow);
    assert!(!act(epoch, "a", &first, allow.clone()));
    let (second, _rx) = broker.register(7, "main").unwrap();
    store
        .set_orchestration_grant(
            id,
            epoch,
            "a",
            OrchestrationGrant {
                cli_decisions: true,
                ..Default::default()
            },
        )
        .unwrap();
    let epoch = epoch + 1;
    assert!(!act(epoch, "b", &first, allow.clone()));
    assert!(act(epoch, "a", &second, allow.clone()));
    let (third, rx) = broker.register(7, "main").unwrap();
    let deny = HookDecision::Deny {
        message: None,
        interrupt: false,
    };
    assert!(act(epoch, "a", &third, deny.clone()));
    assert_eq!(rx.try_recv().unwrap(), deny);
    let (fourth, _rx) = broker.register(7, "main").unwrap();
    store
        .set_orchestration_grant(id, epoch, "a", Default::default())
        .unwrap();
    assert!(!act(epoch, "a", &fourth, allow.clone()));
    assert!(!act(epoch + 1, "a", &fourth, allow));
    assert_eq!(broker.pending_pty(&fourth), Some(7));
}

#[test]
fn full_access_device_decides_cli_in_its_space_not_another() {
    use crate::modules::{
        agent_events::DecisionBroker,
        web_remote::devices::{DeviceStore, Grant, OrchestrationGrant},
    };
    let store = DeviceStore::load(None);
    let (device, _) = store.add_with_grant("test", Grant::ALL);
    let id = &device.id;
    let epoch = store
        .assign_checked(id, 1, ["a".to_owned(), "b".to_owned()].into())
        .unwrap()
        .grant_epoch;
    let broker = DecisionBroker::default();
    broker.set_window_ready("main", true);
    let act = |epoch, space, request: &str, decision| {
        store
            .with_orchestration_grant(id, epoch, space, |grant| {
                grant.cli_decisions && broker.respond_for_pty(request, 7, decision)
            })
            .unwrap_or(false)
    };
    let (first, rx) = broker.register(7, "main").unwrap();
    let allow = HookDecision::Allow { remember: None };
    assert!(act(epoch, "a", &first, allow.clone()));
    assert_eq!(rx.try_recv().unwrap(), allow);
    let (second, _rx) = broker.register(7, "main").unwrap();
    assert!(!act(epoch, "c", &second, allow.clone()));
    store
        .set_orchestration_grant(id, epoch, "a", OrchestrationGrant::default())
        .unwrap();
    assert!(!act(epoch + 1, "a", &second, allow));
}

fn visit_allowed(
    app: &AppHandle,
    scope: &AccessScope,
    wanted: Option<u32>,
    mut visit: impl FnMut(u32, u32, u32) -> bool,
) -> Result<bool, AccessError> {
    let ptys = app.state::<PtyState>();
    app.state::<WorkspaceService>().with_session_access(|s| {
        for space in s.model.spaces().iter() {
            let meta = &space.meta;
            // A shared terminal can have several authorized viewers. The broker
            // accepts only the first answer for the exact live PTY below.
            if !scope.space_ids.contains(&meta.id) {
                continue;
            }
            for tab in &space.tabs {
                let TabKind::Terminal(term) = &tab.kind else {
                    continue;
                };
                if term.private {
                    continue;
                }
                let mut panes = Vec::new();
                collect_pane_projections(&meta.id, tab.id, &term.tree, &mut panes);
                for pane in panes {
                    let Some(target) = pane.target else { continue };
                    let id = target.pty_id;
                    if Some(id) != wanted && wanted.is_some()
                        || ptys.owner_target(&pane.pane).as_ref() != Some(&target)
                        || ptys.pane_target(pane.leaf_id, Some(id)).is_none()
                    {
                        continue;
                    }
                    let done = app
                        .state::<WebRemoteState>()
                        .devices()
                        .with_orchestration_grant(
                            &scope.device_id,
                            scope.grant_epoch,
                            &meta.id,
                            |grant| grant.cli_decisions && visit(id, tab.id, pane.leaf_id),
                        )
                        .unwrap_or(false);
                    if done {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    })
}

pub(crate) fn pending(
    app: &AppHandle,
    scope: &AccessScope,
) -> Result<Value, AccessError> {
    let devices = app.state::<WebRemoteState>().devices();
    if !scope.space_ids.iter().any(|space| {
        devices
            .orchestration_grant(&scope.device_id, scope.grant_epoch, space)
            .is_some_and(|grant| grant.cli_decisions)
    }) {
        return Ok(Value::Array(vec![]));
    }
    let entities = app
        .state::<StateStream>()
        .topic_value_for("main", "agents")
        .unwrap_or_default();
    let control = app.state::<ControlState>();
    let mut items = Vec::new();
    visit_allowed(app, scope, None, |id, tab, leaf| {
        if let Some(permissions) =
            entities[id.to_string()]["session"]["pendingPermissions"].as_array()
        {
            for permission in permissions {
                let Some(request) = permission["requestId"].as_str() else {
                    continue;
                };
                if control.hooks().broker.pending_pty(request) != Some(id) {
                    continue;
                }
                items.push(serde_json::json!({"tabId":tab,"leafId":leaf,"permission":{
                    "requestId":request,"tool":permission["tool"],"at":permission["at"],
                    "inputPreview":permission["inputPreview"],"suggestions":[]
                }}));
            }
        }
        false
    })?;
    Ok(Value::Array(items))
}

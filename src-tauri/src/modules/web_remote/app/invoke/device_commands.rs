//! The commands that manage paired devices.

use super::*;

/// Device management commands answered directly from the caller and the
/// device store, never relayed (a relayed command does not know its caller).
/// `None` means the command is not one of them.
pub(super) fn handle_device_management(
    deps: &Deps,
    caller: &Caller,
    cmd: &str,
    body: &InvokeRequestBody,
) -> Option<Response<Body>> {
    if !matches!(
        cmd,
        "remote_devices_inventory"
            | "remote_device_update"
            | "remote_device_revoke"
            | "remote_device_set_spaces"
            | "remote_device_set_orchestration"
    ) {
        return None;
    }
    let InvokeRequestBody::Json(args) = body else {
        return Some(secure(text(StatusCode::FORBIDDEN, "403 forbidden")));
    };
    let bad_request = || secure(text(StatusCode::BAD_REQUEST, "Invalid invoke payload."));
    let result: Result<serde_json::Value, String> = match cmd {
        "remote_devices_inventory" => deps
            .devices
            .browser_inventory(&caller.id, caller.grant_epoch)
            .and_then(|rows| serde_json::to_value(rows).map_err(|error| error.to_string())),
        "remote_device_update" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct UpdateArgs {
                id: String,
                expected_epoch: u64,
                grant: Grant,
            }
            let Ok(args) = serde_json::from_value::<UpdateArgs>(args.clone()) else {
                return Some(bad_request());
            };
            match deps.devices.browser_update_checked(
                &caller.id,
                caller.grant_epoch,
                &args.id,
                args.expected_epoch,
                args.grant,
            ) {
                Ok(true) => {
                    if !args.grant.app {
                        if let Some(relay) = &deps.relay {
                            relay.close_for_device(&args.id);
                        }
                    }
                    Ok(serde_json::Value::Null)
                }
                Ok(false) => Err("No such device.".into()),
                Err(error) => Err(error),
            }
        }
        "remote_device_revoke" => {
            #[derive(Deserialize)]
            struct RevokeArgs {
                id: String,
            }
            let Ok(args) = serde_json::from_value::<RevokeArgs>(args.clone()) else {
                return Some(bad_request());
            };
            match deps
                .devices
                .browser_revoke_checked(&caller.id, caller.grant_epoch, &args.id)
            {
                Ok(true) => {
                    if let Some(relay) = &deps.relay {
                        relay.close_for_device(&args.id);
                    }
                    Ok(serde_json::Value::Null)
                }
                Ok(false) => Err("No such device.".into()),
                Err(error) => Err(error),
            }
        }
        "remote_device_set_spaces" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct SpacesArgs {
                id: String,
                expected_epoch: u64,
                space_ids: Vec<String>,
                #[serde(default)]
                all_spaces: bool,
            }
            let Ok(args) = serde_json::from_value::<SpacesArgs>(args.clone()) else {
                return Some(bad_request());
            };
            deps.devices
                .browser_set_spaces(
                    &caller.id,
                    caller.grant_epoch,
                    &args.id,
                    args.expected_epoch,
                    args.space_ids.into_iter().collect(),
                    args.all_spaces,
                )
                .and_then(|assignment| {
                    serde_json::to_value(assignment).map_err(|error| error.to_string())
                })
        }
        "remote_device_set_orchestration" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct OrchestrationArgs {
                id: String,
                expected_epoch: u64,
                space_id: String,
                grant: OrchestrationGrant,
            }
            let Ok(args) = serde_json::from_value::<OrchestrationArgs>(args.clone()) else {
                return Some(bad_request());
            };
            deps.devices
                .browser_set_orchestration_grant(
                    &caller.id,
                    caller.grant_epoch,
                    &args.id,
                    args.expected_epoch,
                    &args.space_id,
                    args.grant,
                )
                .map(|()| serde_json::Value::Null)
        }
        _ => unreachable!(),
    };
    Some(match result {
        Ok(value) => secure(json(StatusCode::OK, &value)),
        Err(error) => secure(text(StatusCode::FORBIDDEN, &error)),
    })
}

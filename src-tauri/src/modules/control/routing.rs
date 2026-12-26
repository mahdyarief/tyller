use super::*;

pub(super) fn route_request(
    mut request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
) -> ControlResponse {
    if request.method == METHOD_ASKPASS {
        return askpass_request(request, state, app);
    }
    let credential = match authenticate(&request, state, &TauriAgentHost(app)) {
        Ok(credential) => credential,
        Err(response) => return response,
    };
    if let Some(pty_id) = credential {
        if request.method != METHOD_HOOK {
            crate::modules::workspace_state::worker_host::contact_changed(app, pty_id);
        }
    }

    match request.method.as_str() {
        METHOD_REMOTE_INVENTORY | METHOD_REMOTE_ASSIGN => {
            if let Err(response) = require_remote_owner(credential, &request.id) {
                return response;
            }
            match local_remote_admin(&request, app) {
                Ok(result) => ControlResponse::success(request.id, result),
                Err((code, message)) => ControlResponse::failure(request.id, code, message),
            }
        }
        METHOD_PING => ControlResponse::success(
            request.id,
            json!({
                "pong": true,
                "app_version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
            }),
        ),
        METHOD_CAPABILITIES => ControlResponse::success(
            request.id.clone(),
            json!({
                "app_version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
                "methods": METHODS,
                "public_ops": public::operations(app, &request, credential),
            }),
        ),
        "public.call" => public::dispatch(request, app, state, credential),
        METHOD_IDENTIFY => forward_to_frontend(request, app, state),
        METHOD_OPEN => {
            let params: OpenParams = match serde_json::from_value(request.params.clone()) {
                Ok(params) => params,
                Err(error) => {
                    return ControlResponse::failure(
                        request.id,
                        "invalid_params",
                        format!("invalid open parameters: {error}"),
                    );
                }
            };
            match validate_open_params(params, app) {
                Ok(params) => match serde_json::to_value(params) {
                    Ok(params) => {
                        request.params = params;
                        forward_to_frontend(request, app, state)
                    }
                    Err(error) => ControlResponse::failure(
                        request.id,
                        "internal_error",
                        format!("serialize open parameters: {error}"),
                    ),
                },
                Err((code, message)) => ControlResponse::failure(request.id, code, message),
            }
        }
        _ => ControlResponse::failure(request.id, "unknown_method", "unknown control method"),
    }
}

/// Remote device administration is owner-only: the runtime control descriptor
/// authenticates as `Ok(None)`, while pane/hook credentials authenticate as
/// `Ok(Some(pty_id))` and must never mint scopes.
pub(super) fn require_remote_owner(
    credential: Option<u32>,
    request_id: &str,
) -> Result<(), ControlResponse> {
    match credential {
        None => Ok(()),
        Some(_) => Err(ControlResponse::failure(
            request_id,
            "forbidden",
            "remote administration requires the local owner descriptor credential",
        )),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoteAssignParams {
    device_id: String,
    expected_epoch: u64,
    space_ids: Vec<String>,
}

fn local_remote_admin(
    request: &ControlRequest,
    app: &tauri::AppHandle,
) -> Result<Value, (String, String)> {
    let state = app.try_state::<WebRemoteState>().ok_or_else(|| {
        (
            "internal_error".to_string(),
            "remote access state is unavailable".to_string(),
        )
    })?;
    match request.method.as_str() {
        METHOD_REMOTE_INVENTORY => {
            let devices = state.devices().inventory();
            let spaces = app
                .try_state::<WorkspaceService>()
                .ok_or_else(|| {
                    (
                        "workspace_unavailable".to_string(),
                        "workspace service is unavailable".to_string(),
                    )
                })?
                .remote_inventory()
                .map_err(|message| ("workspace_unavailable".to_string(), message))?;
            let spaces: Vec<Value> = spaces
                .iter()
                .map(|space| {
                    json!({
                        "id": space.id,
                        "name": space.name,
                        "root": space.root,
                    })
                })
                .collect();
            Ok(json!({ "devices": devices, "spaces": spaces }))
        }
        METHOD_REMOTE_ASSIGN => {
            let params: RemoteAssignParams = serde_json::from_value(request.params.clone())
                .map_err(|error| {
                    (
                        "invalid_params".to_string(),
                        format!("invalid remote.assign parameters: {error}"),
                    )
                })?;
            if params.device_id.trim().is_empty() {
                return Err((
                    "invalid_params".to_string(),
                    "deviceId must not be blank".to_string(),
                ));
            }
            let store = state.devices();
            if !store
                .inventory()
                .iter()
                .any(|device| device.id == params.device_id)
            {
                return Err((
                    "unknown_device".to_string(),
                    format!("no paired device has id {}", params.device_id),
                ));
            }
            for space in &params.space_ids {
                if space.trim().is_empty() {
                    return Err((
                        "invalid_params".to_string(),
                        "spaceIds must not contain blank IDs".to_string(),
                    ));
                }
            }
            let live = app
                .try_state::<WorkspaceService>()
                .ok_or_else(|| {
                    (
                        "workspace_unavailable".to_string(),
                        "workspace service is unavailable".to_string(),
                    )
                })?
                .remote_inventory()
                .map_err(|message| ("workspace_unavailable".to_string(), message))?;
            let live_ids: HashSet<&str> = live.iter().map(|space| space.id.as_str()).collect();
            let mut requested = BTreeSet::new();
            for space in params.space_ids {
                if !live_ids.contains(space.as_str()) {
                    return Err((
                        "unknown_space".to_string(),
                        format!("no live space has id {space}"),
                    ));
                }
                requested.insert(space);
            }
            let assignment = store
                .assign_checked(&params.device_id, params.expected_epoch, requested)
                .map_err(|error| match error.split_once(": ") {
                    Some((code, message))
                        if matches!(
                            code,
                            "unknown_device"
                                | "stale_epoch"
                                | "persist_failed"
                                | "epoch_exhausted"
                                | "invalid_params"
                        ) =>
                    {
                        (code.to_string(), message.to_string())
                    }
                    _ => ("invalid_params".to_string(), error),
                })?;
            if assignment.grant_epoch != params.expected_epoch {
                state.documents.invalidate_device(&params.device_id);
                if let Some(relay) = state.relay_sessions() {
                    relay.close_for_device(&params.device_id);
                }
            }
            serde_json::to_value(assignment)
                .map_err(|error| ("internal_error".to_string(), error.to_string()))
        }
        _ => Err((
            "unknown_method".to_string(),
            "unknown remote administration method".to_string(),
        )),
    }
}

fn validate_open_params(
    params: OpenParams,
    app: &tauri::AppHandle,
) -> Result<OpenParams, (&'static str, String)> {
    let (mut params, canonical) = normalize_open_target(params)?;
    let registry = app
        .try_state::<workspace::WorkspaceRegistry>()
        .ok_or_else(|| {
            (
                "internal_error",
                "workspace registry is unavailable".to_string(),
            )
        })?;
    require_authorized_open_target(&registry, &canonical)?;
    params.path = fs::to_canon(canonical);
    Ok(params)
}

pub(super) fn require_authorized_open_target(
    registry: &workspace::WorkspaceRegistry,
    canonical: &Path,
) -> Result<(), (&'static str, String)> {
    if !registry.is_authorized(canonical) {
        return Err((
            "path_not_accessible",
            format!(
                "path is outside the authorized workspace: {}",
                canonical.display()
            ),
        ));
    }
    Ok(())
}

pub(super) fn normalize_open_target(
    params: OpenParams,
) -> Result<(OpenParams, PathBuf), (&'static str, String)> {
    if params.path.is_empty() || params.path.len() > 16 * 1024 {
        return Err((
            "invalid_params",
            "path must contain 1-16384 bytes".to_string(),
        ));
    }
    if params.line == Some(0) || params.column == Some(0) {
        return Err((
            "invalid_params",
            "line and column are one-based and must be greater than zero".to_string(),
        ));
    }
    let canonical = std::fs::canonicalize(&params.path)
        .map_err(|error| ("path_not_found", format!("cannot open path: {error}")))?;
    let metadata = std::fs::metadata(&canonical)
        .map_err(|error| ("path_not_found", format!("cannot stat path: {error}")))?;
    if !metadata.is_file() {
        return Err((
            "not_a_file",
            format!("path is not a regular file: {}", canonical.display()),
        ));
    }
    Ok((params, canonical))
}

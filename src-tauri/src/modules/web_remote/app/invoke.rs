//! HTTP handlers for `/api/app/session` and `/api/app/invoke`.

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::header::CONTENT_TYPE;
use hyper::{Request, Response, StatusCode};
use serde::Deserialize;

use super::super::server::{caller, json, secure, text, Body, Deps, PeerAddr};
use super::policy::{self, CommandClass, Transport};
use super::sessions::{
    InvokeRequestBody, InvokeResult, SessionError, MAX_APP_TABS_HTTP, MAX_APP_TABS_HTTPS,
    MAX_RELAY_SESSIONS,
};
use crate::modules::web_remote::devices::{Caller, Grant, OrchestrationGrant};

mod device_commands;
mod permission;
mod session;

use device_commands::*;
pub(crate) use permission::*;
pub(crate) use session::*;

mod allowlist;
pub(crate) use allowlist::RELAY_ALLOWLIST;

#[derive(Deserialize)]
struct InvokeJsonPayload {
    session: String,
    cmd: String,
    #[serde(default = "default_args")]
    args: serde_json::Value,
}

fn default_args() -> serde_json::Value {
    serde_json::json!({})
}

use crate::modules::web_remote::server::ReqBody;

pub(crate) async fn handle_invoke(deps: &Deps, mut request: Request<ReqBody>) -> Response<Body> {
    let headers = request.headers().clone();
    let doc_hdr_early = request
        .headers()
        .get(crate::modules::web_remote::http_rules::DOCUMENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let _ = &mut request;
    let caller = match app_caller(deps, request.headers()) {
        Ok(caller) => caller,
        Err(response) => return *response,
    };
    let Some(relay) = &deps.relay else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ));
    };
    let transport = transport_for(deps, &request);
    let invoke_headers: Vec<(String, String)> = request
        .headers()
        .get("x-tyller-invoke-headers")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| serde_json::from_str::<std::collections::HashMap<String, String>>(raw).ok())
        .map(|map| {
            map.into_iter()
                .filter(|(k, _)| k.to_ascii_lowercase().starts_with("x-"))
                .collect()
        })
        .unwrap_or_default();
    let header_cmd = request
        .headers()
        .get("x-tyller-cmd")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let header_session = request
        .headers()
        .get("x-tyller-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // Decode the one binary chat command into a scoped action. Raw relay stays forbidden.
    let (session_id, cmd, class, body, caller) =
        if let (Some(cmd), Some(session_id)) = (header_cmd, header_session) {
            use crate::modules::workspace_state::coordinator_bot::image_ipc;
            if cmd != "coordinator_add_image" {
                return secure(text(StatusCode::FORBIDDEN, "403 forbidden"));
            }
            let cmd = "coordinator_chat".to_owned();
            let Some(class) = policy::class(&cmd) else {
                return secure(text(StatusCode::FORBIDDEN, "Command is not allowed."));
            };
            if !policy::allowed_class(class, &cmd, caller.grant.app, transport) {
                return secure(text(StatusCode::FORBIDDEN, "Command is not allowed."));
            }
            let bytes = match read_limited(request.into_body(), image_ipc::FRAME).await {
                Ok(b) => b,
                Err(resp) => return *resp,
            };
            let caller = match app_caller(deps, &headers) {
                Ok(caller) => caller,
                Err(response) => return *response,
            };
            (
                session_id,
                cmd,
                class,
                InvokeRequestBody::Json(match image_ipc::image_args(&bytes) {
                    Ok(args) => args,
                    Err(_) => return secure(text(StatusCode::BAD_REQUEST, "Invalid image.")),
                }),
                caller,
            )
        } else {
            let bytes = match read_limited(request.into_body(), MAX_CONTROL_BYTES).await {
                Ok(b) => b,
                Err(resp) => return *resp,
            };
            let caller = match app_caller(deps, &headers) {
                Ok(caller) => caller,
                Err(response) => return *response,
            };
            let Ok(payload) = serde_json::from_slice::<InvokeJsonPayload>(&bytes) else {
                return secure(text(StatusCode::BAD_REQUEST, "Invalid invoke payload."));
            };
            let Some(class) = policy::class(&payload.cmd) else {
                return secure(text(StatusCode::FORBIDDEN, "Command is not allowed."));
            };
            if !policy::allowed_class(class, &payload.cmd, caller.grant.app, transport) {
                return secure(text(StatusCode::FORBIDDEN, "Command is not allowed."));
            }
            if bytes.len() > max_body_for(class) {
                return secure(text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "That request body is too large.",
                ));
            }
            (
                payload.session,
                payload.cmd,
                class,
                InvokeRequestBody::Json(payload.args),
                caller,
            )
        };

    if matches!(body, InvokeRequestBody::Raw(_)) {
        return secure(text(StatusCode::FORBIDDEN, "403 forbidden"));
    }
    // Views bypass the per-device budget; see `handoff_exempt`.
    if !super::audit::admits(deps.rate_limit.as_deref(), &caller.id, &cmd) {
        return secure(text(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many commands; slow down.",
        ));
    }

    if let Some(audit) = &deps.audit {
        audit.record(&caller.id, &caller.name, &cmd, class);
    }

    // Mandatory scoped binding before ANY dispatch, raw or JSON, scoped
    // or relayed: the session must be live for (device, document, epoch).
    if let Err(e) = relay.lookup_scoped(&session_id, &caller.id, &doc_hdr_early, caller.grant_epoch)
    {
        return super::super::server::access_error_response(e, 0);
    }

    if let Some(response) = handle_device_management(deps, &caller, &cmd, &body) {
        return response;
    }

    if !super::scoped::SCOPED_COMMANDS.contains(&cmd.as_str())
        && !RELAY_ALLOWLIST.contains(&cmd.as_str())
        && !is_browser_event(&cmd, &body)
    {
        return super::super::server::access_error_response(
            crate::modules::web_remote::access::AccessError::denied(
                "command not permitted for browser sessions",
            ),
            0,
        );
    }

    if matches!(
        cmd.as_str(),
        "task_worktree_action"
            | "git_worktree_remove"
            | "task_worktree_archive"
            | "task_worktree_create"
    ) && caller.grant != Grant::ALL
    {
        return secure(text(
            StatusCode::FORBIDDEN,
            "Worktree changes require full access.",
        ));
    }
    if changes_agent_commands(&cmd, &body) && caller.grant != Grant::ALL {
        return super::super::server::access_error_response(
            crate::modules::web_remote::access::AccessError::denied(
                "changing agents needs full access; set it for this device on the computer running Tyller",
            ),
            0,
        );
    }

    // Scoped Solid table: routed directly to the access provider, never to
    // the generic relay. Exact HTTP codes via `access_error_response`.
    if super::scoped::SCOPED_COMMANDS.contains(&cmd.as_str()) {
        // Mandatory scoped binding already verified above for every
        // invoke; this branch only routes to the access provider.
        let args = match &body {
            InvokeRequestBody::Json(v) => v.clone(),
            InvokeRequestBody::Raw(b) => match serde_json::from_slice::<serde_json::Value>(b) {
                Ok(v) => v,
                Err(_) => {
                    return super::super::server::access_error_response(
                        crate::modules::web_remote::access::AccessError::invalid_request(
                            "args must be JSON",
                        ),
                        0,
                    )
                }
            },
        };
        let doc_hdr = doc_hdr_early.clone();
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: caller.id.clone(),
            tab: String::new(),
            session_id: session_id.clone(),
            document_id: doc_hdr,
            grant_epoch: caller.grant_epoch,
            space_ids: caller.space_ids.clone(),
        };
        return match deps.access.app_invoke(scope, cmd.clone(), args).await {
            Ok(value) => secure(json(StatusCode::OK, &value)),
            Err(error) => super::super::server::access_error_response(error, 0),
        };
    }

    // Confine browser-originated path-bearing commands to the device's
    // granted spaces, even though the command runs on the desktop.
    if cmd == "lsp_spawn" || cmd == "fs_download_grant" {
        let parsed_args: Option<serde_json::Value> = match &body {
            InvokeRequestBody::Json(v) => Some(v.clone()),
            InvokeRequestBody::Raw(b) => serde_json::from_slice(b).ok(),
        };
        let Some(args) = parsed_args else {
            return super::super::server::access_error_response(
                crate::modules::web_remote::access::AccessError::invalid_request(
                    "missing arguments",
                ),
                0,
            );
        };
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: caller.id.clone(),
            tab: String::new(),
            session_id: session_id.clone(),
            document_id: doc_hdr_early.clone(),
            grant_epoch: caller.grant_epoch,
            space_ids: caller.space_ids.clone(),
        };
        if let Err(err) = check_invoke_permission(&*deps.access, &scope, &cmd, &args) {
            return super::super::server::access_error_response(err, 0);
        }
    }

    match relay
        .invoke(&session_id, &caller.id, &cmd, body, invoke_headers)
        .await
    {
        Ok(InvokeResult::OkJson(s)) => secure(
            Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/json")
                .body(Full::new(Bytes::from(s)).boxed())
                .unwrap(),
        ),
        Ok(InvokeResult::OkRaw(b)) => secure(
            Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(Full::new(Bytes::from(b)).boxed())
                .unwrap(),
        ),
        Ok(InvokeResult::Err(err)) => secure(json(StatusCode::BAD_REQUEST, &err)),
        Err(SessionError::NotFound) => secure(text(StatusCode::NOT_FOUND, "Session not found.")),
        Err(SessionError::HostFailed(err)) => secure(text(StatusCode::BAD_GATEWAY, &err)),
        Err(err) => refused_session(err),
    }
}

async fn read_limited(body: ReqBody, limit: usize) -> Result<Vec<u8>, Box<Response<Body>>> {
    let collected = Limited::new(body, limit).collect().await.map_err(|_| {
        Box::new(secure(text(
            StatusCode::PAYLOAD_TOO_LARGE,
            "That request body is too large.",
        )))
    })?;
    Ok(collected.to_bytes().to_vec())
}

#[cfg_attr(not(test), allow(dead_code))]
struct AllowAllAccess;
impl crate::modules::web_remote::access::AccessProvider for AllowAllAccess {
    fn current(&self, _s: &crate::modules::web_remote::access::AccessScope) -> bool {
        true
    }
    fn snapshot(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
    ) -> Result<
        crate::modules::web_remote::tabs::TabSnapshot,
        crate::modules::web_remote::access::AccessError,
    > {
        Ok(crate::modules::web_remote::tabs::TabSnapshot {
            version: 1,
            tabs: vec![],
        })
    }
    fn authorize_pty(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
        _p: u32,
    ) -> Result<(), crate::modules::web_remote::access::AccessError> {
        Ok(())
    }
}
#[cfg(test)]
mod tests;

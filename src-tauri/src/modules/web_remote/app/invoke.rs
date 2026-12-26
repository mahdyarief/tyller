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

/// Positive allowlist: only the scoped contract table and the commands
/// listed here reach the app; each still passes `policy::allowed` (app
/// grant, never Native). Everything else
/// — `pty_stream_open`, `pty_view_drop`, raw generic relay forwarding — is
/// denied by default.
pub(crate) const RELAY_ALLOWLIST: &[&str] = &[
    "agent_command_available",
    "agent_decisions_ready",
    "agent_disable_hooks",
    "agent_enable_hooks",
    "agent_focus",
    "agent_hooks_apply",
    "agent_hooks_plan",
    "agent_hooks_status",
    "agent_installing",
    "agent_session_continue",
    "agent_sessions_list",
    "agent_sessions_search",
    "asset_grant",
    "asset_revoke",
    "explorer_clipboard_set",
    "explorer_copy",
    "explorer_create",
    "explorer_delete",
    "explorer_extract_zip",
    "explorer_move",
    "explorer_paste",
    "explorer_plan_move",
    "explorer_relative_path",
    "explorer_rename",
    "fs_canonicalize",
    "fs_copy",
    "fs_create_dir",
    "fs_create_file",
    "fs_download_grant",
    "fs_delete",
    "fs_delete_batch",
    "fs_drop_html",
    "fs_glob",
    "fs_grep",
    "fs_grep_interactive",
    "fs_list_files",
    "fs_move",
    "fs_publish_html",
    "fs_read_binary",
    "fs_read_dir",
    "fs_read_file",
    "fs_read_head",
    "fs_read_project_memory",
    "fs_rename",
    "fs_search",
    "fs_stat",
    "fs_upload_file",
    "fs_warm_index",
    "fs_watch_add",
    "fs_watch_remove",
    "fs_write_file",
    "get_launch_dir",
    "get_launch_files",
    "git_apply_hunks",
    "git_branch_create",
    "git_branch_rename",
    "git_checkout_branch",
    "git_checkpoint_create",
    "git_checkpoint_list",
    "git_checkpoint_prune",
    "git_checkpoint_restore",
    "git_commit",
    "git_commit_file_diff",
    "git_commit_files",
    "git_diff",
    "git_diff_content",
    "git_diff_file",
    "git_diff_summary",
    "git_discard",
    "git_fetch",
    "git_history_page",
    "git_history_remote_web",
    "git_list_branches",
    "git_log",
    "git_merge_base",
    "git_panel_snapshot",
    "git_pull_ff_only",
    "git_push",
    "git_remote_url",
    "git_resolve_repo",
    "git_show_commit",
    "git_stage",
    "git_status",
    "git_unstage",
    "git_unwatch",
    "git_upstream_info",
    "git_watch",
    "git_worktree_add",
    "git_worktree_list",
    "git_worktree_prune",
    "git_worktree_remove",
    "github_files",
    "github_item",
    "github_merge",
    "github_mine",
    "github_repository",
    "github_search",
    "history_commands",
    "history_list",
    "history_record",
    "history_suggest",
    "host_set_enabled",
    "host_status",
    "host_stop_all",
    "list_subdirs",
    "live_server_list",
    "live_server_start",
    "live_server_stop",
    "lsp_detect",
    "lsp_host_pid",
    "lsp_spawn",
    "lsp_kill",
    "lsp_resolve_root",
    "lsp_send",
    "palette_migrate_legacy",
    "palette_query",
    "palette_record_recent_file",
    "palette_record_use",
    "pty_attach",
    "pty_detach",
    "pty_diagnostics",
    "pty_has_foreground_job",
    "pty_has_foreground_process",
    "pty_list_shells",
    "pty_open",
    "pty_open_view",
    "pty_paste_image",
    "pty_reconcile",
    "pty_resize",
    "pty_session_shell",
    "pty_set_colors",
    "pty_set_presentation",
    "pty_shell_name",
    "pty_stop",
    "pty_stream_open",
    "remote_access_status",
    "remote_audit_log",
    "remote_browse_dirs",
    "remote_connect",
    "remote_devices_list",
    "remote_disconnect",
    "remote_shells",
    "remote_home",
    "remote_log",
    "remote_pairing_start",
    "remote_ssh_hosts",
    "remote_state",
    "review_files",
    "review_follow",
    "review_mark_reviewed",
    "review_page",
    "review_restore",
    "review_restore_preview",
    "review_undo",
    "scm_get_target",
    "scm_open",
    "scm_plan_context",
    "scm_refresh",
    "scm_set_target",
    "settings_reset",
    "settings_set_lsp_activation",
    "settings_update",
    "shell_bg_kill",
    "shell_bg_list",
    "shell_bg_logs",
    "shell_bg_spawn",
    "shell_run_command",
    "shell_session_close",
    "shell_session_open",
    "shell_session_run",
    "sys_folder_size",
    "sys_resource_usage",
    "task_project_config",
    "task_worktree_archive",
    "task_worktree_create",
    "task_worktree_disk_usage",
    "task_worktree_list",
    "task_worktree_prepare_archive",
    "task_worktree_restore",
    "themes_custom_delete",
    "themes_custom_get",
    "themes_custom_save",
    "updater_check_now",
    "updater_dismiss",
    "workspace_authorize",
    "workspace_close_plan",
    "workspace_current_dir",
    "workspace_flush",
    "wsl_default_distro",
    "wsl_home",
    "wsl_list_distros",
    "fs_save_editor_file",
    "fs_save_file_as",
    "fs_read_editor_file",
    "lsp_probe",
];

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

    // Reject ALL raw relay invocations (header-form / InvokeBody::Raw)
    // for remote browser sessions: the positive allowlist must never
    // admit a raw body. WS reaches this same handler via ws::carry/respond,
    // so both transports get 403 ("No raw command ... fallback").
    if header_cmd.is_some() && header_session.is_some() {
        return secure(text(StatusCode::FORBIDDEN, "403 forbidden"));
    }
    let (session_id, cmd, class, body, caller) =
        if let (Some(cmd), Some(session_id)) = (header_cmd, header_session) {
            let Some(class) = policy::class(&cmd) else {
                return secure(text(StatusCode::FORBIDDEN, "Command is not allowed."));
            };
            if !policy::allowed_class(class, &cmd, caller.grant.app, transport) {
                return secure(text(StatusCode::FORBIDDEN, "Command is not allowed."));
            }
            let bytes = match read_limited(request.into_body(), max_body_for(class)).await {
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
                InvokeRequestBody::Raw(bytes),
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

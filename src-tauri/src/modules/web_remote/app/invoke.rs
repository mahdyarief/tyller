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

/// The one backend event a browser may follow: the state of the app's SSH
/// connections, which `remote_state` already lets it read. Every other event
/// may name folders of spaces this device was not given.
fn is_browser_event(cmd: &str, body: &InvokeRequestBody) -> bool {
    matches!(cmd, "plugin:event|listen" | "plugin:event|unlisten")
        && matches!(body, InvokeRequestBody::Json(args)
            if args.get("event").and_then(|e| e.as_str()) == Some(crate::modules::remote::commands::STATE_EVENT))
}

/// A paired device with full access (input, tabs and app all true, the same as
/// [`Grant::ALL`]) may change agent start commands, because it can already
/// type any command in a terminal. Every other device reads them for its
/// picker and is refused.
fn changes_agent_commands(cmd: &str, body: &InvokeRequestBody) -> bool {
    const KEYS: [&str; 2] = ["cliAgents", "agentLaunchCommands"];
    let InvokeRequestBody::Json(args) = body else {
        return false;
    };
    match cmd {
        "settings_update" => KEYS.iter().any(|key| args["patch"].get(key).is_some()),
        "settings_reset" => args["keys"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|k| k.as_str().is_some_and(|k| KEYS.contains(&k)))),
        _ => false,
    }
}

const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_WRITE_BYTES: usize = 1024 * 1024;
const MAX_CONTROL_BYTES: usize = 8 * 1024 * 1024;

/// How the request reached us. Loopback is decided by the connection's peer
/// address, never by the `Host` header, which the client chooses: a device on
/// the tailnet or LAN sending `Host: 127.0.0.1` must stay `PlainRemote`.
pub(crate) fn transport_for<B>(deps: &Deps, request: &Request<B>) -> Transport {
    let peer = request
        .extensions()
        .get::<PeerAddr>()
        .map(|peer| peer.0.ip());
    transport_from(deps.https, peer)
}

pub(crate) fn transport_from(https: bool, peer: Option<std::net::IpAddr>) -> Transport {
    if https {
        return Transport::Https;
    }
    match peer {
        Some(ip) if ip.to_canonical().is_loopback() => Transport::Loopback,
        _ => Transport::PlainRemote,
    }
}

/// The part of the `/api/app` gate every route shares: a paired device, its
/// `app` grant, and a running relay. The caller's device is returned so the
/// route can bind its session or transfer id to it.
pub(crate) fn app_caller(
    deps: &Deps,
    headers: &hyper::header::HeaderMap,
) -> Result<Caller, Box<Response<Body>>> {
    let Some(caller) = caller(deps, headers) else {
        return Err(Box::new(secure(text(
            StatusCode::UNAUTHORIZED,
            "Pair this device first.",
        ))));
    };
    if !caller.grant.app {
        return Err(Box::new(secure(text(
            StatusCode::FORBIDDEN,
            "This device may not use the app.",
        ))));
    }
    if deps.relay.is_none() {
        return Err(Box::new(secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ))));
    }
    Ok(caller)
}

/// The whole gate a full-app route must pass, exactly as `/api/app/invoke`
/// does: paired device, `app` grant, relay, Host/Origin (checked earlier), and
/// the command class for the transport. Upload routes ask for `Write`,
/// download routes for `Read`.
pub(crate) fn authorize_app_request(
    deps: &Deps,
    request: &Request<ReqBody>,
    class: CommandClass,
) -> Result<Caller, Box<Response<Body>>> {
    let caller = app_caller(deps, request.headers())?;
    let transport = transport_for(deps, request);
    if !policy::allowed_class(class, "", caller.grant.app, transport) {
        return Err(Box::new(secure(text(
            StatusCode::FORBIDDEN,
            "This command is not allowed here.",
        ))));
    }
    Ok(caller)
}

fn max_body_for(class: CommandClass) -> usize {
    match class {
        CommandClass::Read => MAX_READ_BYTES,
        CommandClass::Write => MAX_WRITE_BYTES,
        CommandClass::Control => MAX_CONTROL_BYTES,
        CommandClass::Native => 0,
    }
}

#[derive(Deserialize)]
struct SessionRequest {
    #[serde(default)]
    session: Option<String>,
    /// The `/app` tab id this page kept from an earlier load.
    #[serde(default)]
    tab: Option<String>,
}

fn refused_session(err: SessionError) -> Response<Body> {
    match err {
        SessionError::TooManyTabs(cap) => secure(text(
            StatusCode::CONFLICT,
            &format!("This browser already has {cap} Tyller tabs open. Close one, then reload."),
        )),
        SessionError::TooManySessions => secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!(
                "Tyller already serves {MAX_RELAY_SESSIONS} browser tabs. Close one, then reload."
            ),
        )),
        SessionError::NotFound => secure(text(StatusCode::NOT_FOUND, "Session not found.")),
        SessionError::HostFailed(err) => secure(text(StatusCode::INTERNAL_SERVER_ERROR, &err)),
    }
}

pub(crate) async fn handle_session(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.app {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not open the full app.",
        ));
    }
    let Some(relay) = &deps.relay else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ));
    };
    if let Some(limiter) = &deps.rate_limit {
        if !limiter.check(&caller.id) {
            return secure(text(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many commands; slow down.",
            ));
        }
    }
    // Over HTTP/1.1 a browser opens six connections to a host and each tab
    // keeps two; HTTPS multiplexes them.
    let tab_cap = if transport_for(deps, &request) == Transport::Https {
        MAX_APP_TABS_HTTPS
    } else {
        MAX_APP_TABS_HTTP
    };
    // Assigned check: access provider injected via Deps must have >=1 live space.
    {
        let probe = crate::modules::web_remote::access::AccessScope {
            device_id: caller.id.clone(), tab: String::new(), session_id: String::new(),
            document_id: String::new(), grant_epoch: caller.grant_epoch,
            space_ids: caller.space_ids.clone(),
        };
        if let Some(error) = deps.access.refusal(&probe) {
            return super::super::server::access_error_response(error, 0);
        }
    }
    let doc_hdr = request
        .headers()
        .get(crate::modules::web_remote::http_rules::DOCUMENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !crate::modules::web_remote::access::valid_document_nonce(&doc_hdr) {
        return super::super::server::access_error_response(
            crate::modules::web_remote::access::AccessError::invalid_request("missing or invalid document"), 0);
    }
    let body = match read_limited(request.into_body(), 4096).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let (requested, tab) = if body.is_empty() {
        (None, None)
    } else {
        serde_json::from_slice::<SessionRequest>(&body)
            .map(|r| (r.session, r.tab))
            .unwrap_or_default()
    };
    match relay
        .create_or_reuse_scoped(
            &caller.id,
            tab.as_deref(),
            requested.as_deref(),
            tab_cap,
            &doc_hdr,
            caller.grant_epoch,
        )
        .await
    {
        Ok(info) => secure(json(
            StatusCode::OK,
            &serde_json::json!({
                "id": info.id,
                "label": info.label,
                "tab": info.tab,
                // Nobody is at the host: the browser takes over its spaces.
                "headless": super::super::is_headless(),
                "deviceName": caller.name,
                "grant": {"app": caller.grant.app, "input": caller.grant.input, "tabs": caller.grant.tabs},
            }),
        )),
        Err(err) => refused_session(err),
    }
}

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

pub(crate) fn check_invoke_permission(
    access: &dyn crate::modules::web_remote::access::AccessProvider,
    scope: &crate::modules::web_remote::access::AccessScope,
    cmd: &str,
    args: &serde_json::Value,
) -> Result<(), crate::modules::web_remote::access::AccessError> {
    use crate::modules::web_remote::access::AccessError;
    let roots = access.granted_space_roots(scope);
    if cmd == "fs_download_grant" {
        let ws_val = args.get("workspace").cloned();
        let ws: tyller_workspace_core::env::WorkspaceEnv = match ws_val {
            Some(v) if v.is_null() => tyller_workspace_core::env::WorkspaceEnv::Local,
            Some(v) => serde_json::from_value(v).map_err(|_| AccessError::invalid_request("invalid workspace"))?,
            None => tyller_workspace_core::env::WorkspaceEnv::Local,
        };
        match ws {
            tyller_workspace_core::env::WorkspaceEnv::Ssh { host } => {
                let ssh_roots = access.granted_ssh_space_roots(scope);
                if ssh_roots.is_empty() {
                    return Err(AccessError::denied("no granted space"));
                }
                let arr = args
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| AccessError::invalid_request("missing paths"))?;
                let mut to_check: Vec<String> = Vec::new();
                for p in arr {
                    let s = p.as_str().ok_or_else(|| AccessError::invalid_request("invalid path"))?;
                    to_check.push(s.to_string());
                }
                if to_check.is_empty() {
                    return Err(AccessError::invalid_request("missing paths"));
                }
                let host_s = host.to_string();
                for p in to_check {
                    let pb = std::path::Path::new(&p);
                    if !pb.is_absolute()
                        || pb
                            .components()
                            .any(|c| c == std::path::Component::ParentDir)
                    {
                        return Err(AccessError::denied("path outside granted space"));
                    }
                    let allowed = ssh_roots.iter().any(|(h, root)| {
                        h == &host_s
                            && {
                                let root_norm = root.trim_end_matches('/');
                                p == *root_norm || p.starts_with(&format!("{root_norm}/"))
                            }
                    });
                    if !allowed {
                        return Err(AccessError::denied("path outside granted space"));
                    }
                }
            }
            tyller_workspace_core::env::WorkspaceEnv::Local
            | tyller_workspace_core::env::WorkspaceEnv::Wsl { .. } => {
                if roots.is_empty() {
                    return Err(AccessError::denied("no granted space"));
                }
                let arr = args
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| AccessError::invalid_request("missing paths"))?;
                let mut to_check: Vec<String> = Vec::new();
                for p in arr {
                    let s = p
                        .as_str()
                        .ok_or_else(|| AccessError::invalid_request("invalid path"))?;
                    to_check.push(s.to_string());
                }
                if to_check.is_empty() {
                    return Err(AccessError::invalid_request("missing paths"));
                }
                for p in to_check {
                    let resolved = std::path::PathBuf::from(&p);
                    let canon = std::fs::canonicalize(&resolved)
                        .map_err(|_| AccessError::denied("path not accessible"))?;
                    if !roots.iter().any(|r| canon.starts_with(r)) {
                        return Err(AccessError::denied("path outside granted space"));
                    }
                }
            }
        }
    } else {
        // lsp_spawn
        if roots.is_empty() {
            return Err(AccessError::denied("no granted space"));
        }
        let r = args
            .get("root")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing root"))?;
        let resolved = std::path::PathBuf::from(r);
        let canon = std::fs::canonicalize(&resolved)
            .map_err(|_| AccessError::denied("path not accessible"))?;
        if !roots.iter().any(|r| canon.starts_with(r)) {
            return Err(AccessError::denied("path outside granted space"));
        }
    }
    Ok(())
}

/// Device management commands answered directly from the caller and the
/// device store, never relayed (a relayed command does not know its caller).
/// `None` means the command is not one of them.
fn handle_device_management(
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
            (session_id, cmd, class, InvokeRequestBody::Raw(bytes), caller)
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
    if let Err(e) = relay.lookup_scoped(&session_id, &caller.id, &doc_hdr_early, caller.grant_epoch) {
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
    fn current(&self, _s: &crate::modules::web_remote::access::AccessScope) -> bool { true }
    fn snapshot(&self, _s: &crate::modules::web_remote::access::AccessScope) -> Result<crate::modules::web_remote::tabs::TabSnapshot, crate::modules::web_remote::access::AccessError> { Ok(crate::modules::web_remote::tabs::TabSnapshot{version:1,tabs:vec![]}) }
    fn authorize_pty(&self, _s: &crate::modules::web_remote::access::AccessScope, _p: u32) -> Result<(), crate::modules::web_remote::access::AccessError> { Ok(()) }
}
#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    use hyper::header::HOST;

    use super::super::sessions::{RelayHost, SessionManager};
    use super::*;

    struct MockHost {
        calls: Mutex<Vec<(String, String)>>,
    }

    impl MockHost {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl RelayHost for MockHost {
        fn open_relay<'a>(
            &'a self,
            _label: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn close_relay(&self, _label: &str) {}

        fn invoke<'a>(
            &'a self,
            label: &'a str,
            cmd: &'a str,
            body: InvokeRequestBody,
            _headers: Vec<(String, String)>,
            _callback_id: u32,
            _error_id: u32,
        ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
            let label = label.to_string();
            let cmd = cmd.to_string();
            Box::pin(async move {
                self.calls.lock().unwrap().push((label, cmd.clone()));
                match body {
                    InvokeRequestBody::Raw(b) => Ok(InvokeResult::OkRaw(b)),
                    InvokeRequestBody::Json(_) => {
                        if cmd == "pty_list_shells" {
                            Ok(InvokeResult::OkJson("[\"bash\"]".into()))
                        } else if cmd == "settings_update" || cmd == "settings_reset" {
                            Ok(InvokeResult::OkJson("null".into()))
                        } else {
                            Ok(InvokeResult::Err(serde_json::json!("boom")))
                        }
                    }
                }
            })
        }
    }

    #[test]
    fn every_web_command_is_relayed_or_excepted() {
        fn next_invoke(s: &str) -> Option<usize> {
            let a = s.find("invoke");
            let b = s.find("INVOKE");
            match (a, b) {
                (Some(x), Some(y)) => Some(x.min(y)),
                (Some(x), None) => Some(x),
                (None, Some(y)) => Some(y),
                (None, None) => None,
            }
        }
        use std::path::PathBuf;
        fn walk(dir: &PathBuf, out: &mut Vec<PathBuf>) {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out);
                    } else if p.extension().map(|x| x == "ts" || x == "tsx").unwrap_or(false) {
                        out.push(p);
                    }
                }
            }
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("web")
            .join("src");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut cmds: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for f in &files {
            if let Ok(text) = std::fs::read_to_string(f) {
                // Extract invoked command names from both generated bindings
                // (__TAURI_INVOKE) and direct calls (invoke / invoke<T>).
                let mut search = text.as_str();
                while let Some(idx) = next_invoke(search) {
                    let rest = &search[idx..];
                    // Skip `invoke_key`, `invoke_enforces`, etc.
                    let after_word = &rest["invoke".len()..];
                    // optional generics: invoke<T>(...
                    let trimmed = after_word.trim_start();
                    let mut pos = after_word.len() - trimmed.len();
                    if trimmed.starts_with('<') {
                        if let Some(end) = trimmed.find('>') {
                            pos += end + 1;
                        } else {
                            search = &search[idx + 6..];
                            continue;
                        }
                    }
                    let after_gen = &after_word[pos..].trim_start();
                    if !after_gen.starts_with('(') {
                        search = &search[idx + 6..];
                        continue;
                    }
                    let after_paren = after_gen[1..].trim_start();
                    // Only direct string-literal command names, not wrappers.
                    if !after_paren.starts_with('"') {
                        search = &search[idx + 6..];
                        continue;
                    }
                    let after_q = &after_paren[1..];
                    if let Some(q2) = after_q.find('"') {
                        let name = &after_q[..q2];
                        if !name.is_empty()
                            && name.chars().all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
                        {
                            cmds.insert(name.to_string());
                        }
                    }
                    search = &search[idx + 6..];
                }
            }
        }
        assert!(!cmds.is_empty(), "no commands extracted");
        assert!(cmds.len() > 200, "too few commands extracted: {}", cmds.len());
        // Closed (Native / secrets_get) exceptions with reasons.
        let exceptions: std::collections::BTreeSet<&str> = [
            "pty_native_tick",
            "pty_native_intent",
            "pty_native_input",
            "open_settings_window",
            "open_space_window",
            "focus_space_window",
            "window_backdrop_kind",
            "window_set_backdrop",
            "window_presentation_state",
            "fs_save_export",
            "fs_clipboard_paths",
            "workspace_pick_folder",
            // Desktop windows only: a page answers through control_page_turn.
            "control_frontend_ready",
            "control_respond",
            "updater_download_and_install",
            "workspace_boot",
            "workspace_close",
            "workspace_switch_environment",
            "remote_access_start",
            "remote_access_stop",
            "remote_device_update",
            "remote_device_revoke",
            "remote_devices_inventory",
            "remote_device_set_spaces",
            "remote_device_set_orchestration",
            "orchestration_settings_snapshot",
            "remote_report_ports",
            "remote_relay_push",
            "pty_write",
            "bench_config",
            "bench_exit",
            "bench_window",
        ]
        .into_iter()
        .collect();
        let scoped: std::collections::BTreeSet<&str> =
            super::super::scoped::SCOPED_COMMANDS.iter().copied().collect();
        let relay: std::collections::BTreeSet<&str> =
            RELAY_ALLOWLIST.iter().copied().collect();
        let mut missing = Vec::new();
        for cmd in &cmds {
            if exceptions.contains(cmd.as_str()) {
                continue;
            }
            if relay.contains(cmd.as_str()) || scoped.contains(cmd.as_str()) {
                continue;
            }
            missing.push(cmd.clone());
        }
        assert!(
            missing.is_empty(),
            "web commands not relayed/excepted: {}",
            missing.join(", ")
        );
    }

    #[derive(Clone)]
    struct RootedAccess(std::vec::Vec<std::path::PathBuf>, std::vec::Vec<(String, String)>);
    impl crate::modules::web_remote::access::AccessProvider for RootedAccess {
        fn current(&self, _s: &crate::modules::web_remote::access::AccessScope) -> bool { true }
        fn snapshot(&self, _s: &crate::modules::web_remote::access::AccessScope) -> Result<crate::modules::web_remote::tabs::TabSnapshot, crate::modules::web_remote::access::AccessError> { Ok(crate::modules::web_remote::tabs::TabSnapshot{version:1,tabs:vec![]}) }
        fn authorize_pty(&self, _s: &crate::modules::web_remote::access::AccessScope, _p: u32) -> Result<(), crate::modules::web_remote::access::AccessError> { Ok(()) }
        fn granted_space_roots(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> std::vec::Vec<std::path::PathBuf> { self.0.clone() }
        fn granted_ssh_space_roots(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> std::vec::Vec<(String, String)> { self.1.clone() }
    }

    #[test]
    fn a_browser_follows_only_the_ssh_state_event() {
        let ask = |cmd: &str, event: &str| {
            is_browser_event(cmd, &InvokeRequestBody::Json(serde_json::json!({ "event": event })))
        };
        assert!(ask("plugin:event|listen", "remote://state"));
        assert!(ask("plugin:event|unlisten", "remote://state"));
        assert!(!ask("plugin:event|emit", "remote://state"));
        assert!(!ask("plugin:event|listen", "fs:changed"));
        assert!(!is_browser_event(
            "plugin:event|listen",
            &InvokeRequestBody::Json(serde_json::json!({}))
        ));
    }

    #[test]
    fn every_relayed_command_is_classified_and_never_native() {
        for cmd in RELAY_ALLOWLIST {
            let class = super::super::policy::class(cmd);
            assert!(class.is_some(), "{cmd} has no policy class");
            assert_ne!(
                class,
                Some(super::super::policy::CommandClass::Native),
                "{cmd} is native-only"
            );
        }
        for cmd in ["secrets_get", "secrets_get_all", "remote_access_start", "remote_device_revoke"] {
            assert!(!RELAY_ALLOWLIST.contains(&cmd), "{cmd} must not be relayed");
        }
        for cmd in super::super::policy::BUILTIN_ASSISTANT_COMMANDS {
            assert!(!RELAY_ALLOWLIST.contains(cmd), "{cmd} must not be relayed");
            assert!(
                !super::super::scoped::SCOPED_COMMANDS.contains(cmd),
                "{cmd} must not be scoped"
            );
        }
        for cmd in ["settings_update", "palette_query", "explorer_create", "fs_save_editor_file"] {
            assert!(RELAY_ALLOWLIST.contains(&cmd), "{cmd} is part of /app/ parity");
        }
    }

    #[test]
    fn loopback_comes_from_the_peer_address_never_the_host_header() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        let tailnet = IpAddr::V4(Ipv4Addr::new(100, 84, 56, 62));
        assert_eq!(transport_from(false, Some(tailnet)), Transport::PlainRemote);
        assert_eq!(transport_from(false, None), Transport::PlainRemote);
        assert_eq!(
            transport_from(false, Some(IpAddr::V4(Ipv4Addr::LOCALHOST))),
            Transport::Loopback
        );
        assert_eq!(
            transport_from(false, Some(IpAddr::V6(Ipv6Addr::LOCALHOST))),
            Transport::Loopback
        );
        // ::ffff:127.0.0.1, as a dual-stack listener reports it.
        assert_eq!(
            transport_from(
                false,
                Some(IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()))
            ),
            Transport::Loopback
        );
        assert_eq!(transport_from(true, Some(tailnet)), Transport::Https);

        // A tailnet peer naming 127.0.0.1 in Host stays remote.
        let request = Request::builder()
            .header(HOST, "127.0.0.1:18761")
            .extension(PeerAddr(std::net::SocketAddr::new(tailnet, 50000)))
            .body(())
            .unwrap();
        let peer = request.extensions().get::<PeerAddr>().map(|p| p.0.ip());
        assert_eq!(transport_from(false, peer), Transport::PlainRemote);
    }

    #[tokio::test]
    async fn invoke_enforces_grant_policy_and_forwards_json_and_raw() {
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::watch;

        use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
        use crate::modules::web_remote::http_rules::HostPolicy;
        use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
        use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
        use crate::modules::web_remote::tabs::TabRegistry;

        struct NoAssets;
        impl Assets for NoAssets {
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
        }
        struct NoPtys;
        impl PtySessions for NoPtys {
            fn terminal(
                &self,
                _: u32,
            ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
                None
            }
        }
        struct NoEvents;
        impl TabEvents for NoEvents {
            fn open(&self, _: &str, _: &str) -> Option<u32> {
                None
            }
            fn close(&self, _: u32) -> bool {
                false
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let (info, token) = devices.add("browser");
        let host = Arc::new(MockHost::new());
        let relay = Arc::new(SessionManager::new(host.clone()));
        let sessions = relay.clone();
        let (_stop_tx, stop_rx) = watch::channel(false);
        let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());

        let deps = Deps {
            assets: Arc::new(NoAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices: devices.clone(),
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: Some(relay),
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: None,
            transfers: None,
            access: Arc::new(AllowAllAccess),
            documents: documents.clone(),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        };
        tokio::spawn(accept_loop(listener, deps, stop_rx));

        let client = reqwest_free_post(port, &token); let _ = &client;

        // No app grant -> 403
        let (status, _) = client("/api/app/session", &[], b"{}").await;
        assert_eq!(status, 403);

        // Grant app -> 200
        assert!(devices.update(
            &info.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            }
        ));
        let doc = crate::modules::web_remote::access::mint_document_nonce();
        let epoch = devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        assert!(documents.bind(&doc, &info.id, epoch));
        let (status, body) = client("/api/app/session", &[("x-tyller-document", doc.as_str())], b"{}").await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = sess["id"].as_str().unwrap().to_string();
        let tab = sess["tab"].as_str().unwrap().to_string();
        assert_eq!(sess["label"], format!("remote-{}-{tab}", info.id), "{sess}");
        assert_eq!(sess["headless"], serde_json::json!(false), "{sess}");
        assert!(sess["deviceName"].is_string(), "{sess}");

        // Native command -> 403
        let native_body = serde_json::json!({
            "session": session_id,
            "cmd": "open_settings_window",
            "args": {}
        });
        let (status, _) = client(
            "/api/app/invoke",
            &[("x-tyller-document", doc.as_str())],
            serde_json::to_vec(&native_body).unwrap().as_slice(),
        )
        .await;
        assert_eq!(status, 403);

        // Allowed JSON command -> 200
        let ok_body = serde_json::json!({
            "session": session_id,
            "cmd": "pty_list_shells",
            "args": {}
        });
        let (status, body) = client(
            "/api/app/invoke",
            &[("x-tyller-document", doc.as_str())],
            serde_json::to_vec(&ok_body).unwrap().as_slice(),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, b"[\"bash\"]");

        // App on carries Type and Tabs, so this device may change agent commands.
        for (cmd, args) in [
            ("settings_update", serde_json::json!({"patch": {"cliAgents": {"stored": null}}})),
            (
                "settings_update",
                serde_json::json!({"patch": {"showHidden": true, "agentLaunchCommands": {}}}),
            ),
            ("settings_reset", serde_json::json!({"keys": ["showHidden", "cliAgents"]})),
        ] {
            let save = serde_json::json!({"session": session_id, "cmd": cmd, "args": args});
            let (status, _) = client(
                "/api/app/invoke",
                &[("x-tyller-document", doc.as_str())],
                serde_json::to_vec(&save).unwrap().as_slice(),
            )
            .await;
            assert_eq!(status, 200, "{save}");
        }
        assert!(!changes_agent_commands(
            "settings_update",
            &InvokeRequestBody::Json(serde_json::json!({"patch": {"showHidden": true}}))
        ));

        // Error response -> 400
        let err_body = serde_json::json!({
            "session": session_id,
            "cmd": "pty_diagnostics",
            "args": {}
        });
        let (status, body) = client(
            "/api/app/invoke",
            &[("x-tyller-document", doc.as_str())],
            serde_json::to_vec(&err_body).unwrap().as_slice(),
        )
        .await;
        assert_eq!(status, 400);
        assert_eq!(body, b"\"boom\"");

        // Raw invoke -> 403 (ALL raw rejected, HTTP; WS shares handler)
        for raw_cmd in ["pty_list_shells", "sys_resource_usage", "fs_read_dir"] {
            let (status, _) = client(
                "/api/app/invoke",
                &[
                    ("x-tyller-document", doc.as_str()),
                    ("X-Tyller-Session", &session_id),
                    ("X-Tyller-Cmd", raw_cmd),
                ],
                b"\x01\x02\x03",
            )
            .await;
            assert_eq!(status, 403, "raw {raw_cmd} must be 403");
        }

        // Raw filesystem command -> positive allowlist deny (403)
        let (status, _) = client(
            "/api/app/invoke",
            &[
                ("x-tyller-document", doc.as_str()),
                ("X-Tyller-Session", &session_id),
                ("X-Tyller-Cmd", "fs_write_file"),
            ],
            b"\x01\x02\x03",
        )
        .await;
        assert_eq!(status, 403);

        // The tab id comes back on a reload; a second tab gets its own.
        let reload = serde_json::json!({ "tab": tab });
        let (status, body) = client(
            "/api/app/session",
            &[("x-tyller-document", doc.as_str())],
            serde_json::to_vec(&reload).unwrap().as_slice(),
        )
        .await;
        assert_eq!(status, 200);
        let reloaded: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reloaded["tab"], serde_json::json!(tab));
        let doc = crate::modules::web_remote::access::mint_document_nonce();
        let epoch = devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        assert!(documents.bind(&doc, &info.id, epoch));
        let (status, body) = client("/api/app/session", &[("x-tyller-document", doc.as_str())], b"{}").await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let second: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_ne!(second["tab"], serde_json::json!(tab));

        // Both tabs stream: over plain HTTP a third is refused with 409.
        let _a = sessions
            .subscribe(reloaded["id"].as_str().unwrap(), &info.id, None)
            .unwrap();
        let _b = sessions
            .subscribe(second["id"].as_str().unwrap(), &info.id, None)
            .unwrap();
        let (status, body) = client("/api/app/session", &[("x-tyller-document", doc.as_str())], b"{}").await;
        assert_eq!(status, 409, "{}", String::from_utf8_lossy(&body));
    }

    #[tokio::test]
    async fn agent_settings_need_full_access_from_the_current_device_grant() {
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::watch;

        use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
        use crate::modules::web_remote::http_rules::HostPolicy;
        use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
        use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
        use crate::modules::web_remote::tabs::TabRegistry;

        struct NoAssets;
        impl Assets for NoAssets {
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
        }
        struct NoPtys;
        impl PtySessions for NoPtys {
            fn terminal(
                &self,
                _: u32,
            ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
                None
            }
        }
        struct NoEvents;
        impl TabEvents for NoEvents {
            fn open(&self, _: &str, _: &str) -> Option<u32> {
                None
            }
            fn close(&self, _: u32) -> bool {
                false
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let host = Arc::new(MockHost::new());
        let relay = Arc::new(SessionManager::new(host.clone()));
        let (_stop_tx, stop_rx) = watch::channel(false);
        let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());

        let deps = Deps {
            assets: Arc::new(NoAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices: devices.clone(),
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: Some(relay),
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: None,
            transfers: None,
            access: Arc::new(AllowAllAccess),
            documents: documents.clone(),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        };
        tokio::spawn(accept_loop(listener, deps, stop_rx));

        async fn open_session(
            port: u16,
            devices: &DeviceStore,
            documents: &crate::modules::web_remote::access::DocumentRegistry,
            device_id: &str,
            token: &str,
        ) -> (String, String) {
            let doc = crate::modules::web_remote::access::mint_document_nonce();
            let epoch = devices.authenticate(token).map(|c| c.grant_epoch).unwrap_or(0);
            assert!(documents.bind(&doc, device_id, epoch));
            let client = reqwest_free_post(port, token);
            let (status, body) = client(
                "/api/app/session",
                &[("x-tyller-document", doc.as_str())],
                b"{}",
            )
            .await;
            assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
            let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
            (doc, sess["id"].as_str().unwrap().to_string())
        }

        async fn invoke(
            port: u16,
            token: &str,
            doc: &str,
            session: &str,
            cmd: &str,
            args: serde_json::Value,
        ) -> (u16, Vec<u8>) {
            let client = reqwest_free_post(port, token);
            let body = serde_json::json!({"session": session, "cmd": cmd, "args": args});
            client(
                "/api/app/invoke",
                &[("x-tyller-document", doc)],
                serde_json::to_vec(&body).unwrap().as_slice(),
            )
            .await
        }

        let agent_requests = || -> Vec<(&'static str, serde_json::Value)> {
            vec![
                (
                    "settings_update",
                    serde_json::json!({"patch": {"cliAgents": {"stored": null}}}),
                ),
                (
                    "settings_update",
                    serde_json::json!({"patch": {"agentLaunchCommands": {}}}),
                ),
                ("settings_reset", serde_json::json!({"keys": ["cliAgents"]})),
                (
                    "settings_reset",
                    serde_json::json!({"keys": ["agentLaunchCommands"]}),
                ),
            ]
        };

        let (full, full_token) = devices.add_with_grant("full", Grant::ALL);
        let (doc, session) =
            open_session(port, &devices, &documents, &full.id, &full_token).await;
        for (cmd, args) in agent_requests() {
            let (status, body) = invoke(port, &full_token, &doc, &session, cmd, args).await;
            assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        }
        let (status, body) = invoke(
            port,
            &full_token,
            &doc,
            &session,
            "settings_update",
            serde_json::json!({"patch": {"showHidden": true}}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));

        // App on carries Type and Tabs: {app:true, input:false} from an old
        // page is full access.
        let (no_input, no_input_token) =
            devices.add_with_grant("no-input", Grant { input: false, ..Grant::ALL });
        let (no_tabs, no_tabs_token) =
            devices.add_with_grant("no-tabs", Grant { tabs: false, ..Grant::ALL });
        for (id, token) in [
            (no_input.id, no_input_token),
            (no_tabs.id, no_tabs_token),
        ] {
            let (doc, session) = open_session(port, &devices, &documents, &id, &token).await;
            for (cmd, args) in agent_requests() {
                let (status, body) = invoke(port, &token, &doc, &session, cmd, args).await;
                assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
            }
        }

        // Lowering the grant to input and tabs while the browser's session is
        // open is refused at the next request.
        assert!(devices.update(
            &full.id,
            Grant { input: true, tabs: true, app: false }
        ));
        let (status, body) = invoke(
            port,
            &full_token,
            &doc,
            &session,
            "settings_update",
            serde_json::json!({"patch": {"cliAgents": {"stored": null}}}),
        )
        .await;
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
        assert!(
            String::from_utf8_lossy(&body).contains("may not use the app"),
            "{}",
            String::from_utf8_lossy(&body)
        );
    }

    #[tokio::test]
    async fn invoke_rereads_device_grant_after_body_arrives() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::sync::watch;

        use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
        use crate::modules::web_remote::http_rules::HostPolicy;
        use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
        use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
        use crate::modules::web_remote::tabs::TabRegistry;

        struct NoAssets;
        impl Assets for NoAssets {
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
        }
        struct NoPtys;
        impl PtySessions for NoPtys {
            fn terminal(
                &self,
                _: u32,
            ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
                None
            }
        }
        struct NoEvents;
        impl TabEvents for NoEvents {
            fn open(&self, _: &str, _: &str) -> Option<u32> {
                None
            }
            fn close(&self, _: u32) -> bool {
                false
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let host = Arc::new(MockHost::new());
        let relay = Arc::new(SessionManager::new(host.clone()));
        let (_stop_tx, stop_rx) = watch::channel(false);
        let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());

        let deps = Deps {
            assets: Arc::new(NoAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices: devices.clone(),
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: Some(relay),
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: None,
            transfers: None,
            access: Arc::new(AllowAllAccess),
            documents: documents.clone(),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        };
        tokio::spawn(accept_loop(listener, deps, stop_rx));

        let (full, full_token) = devices.add_with_grant("full", Grant::ALL);
        let doc = crate::modules::web_remote::access::mint_document_nonce();
        let epoch = devices.authenticate(&full_token).map(|c| c.grant_epoch).unwrap_or(0);
        assert!(documents.bind(&doc, &full.id, epoch));
        let client = reqwest_free_post(port, &full_token);
        let (status, body) = client(
            "/api/app/session",
            &[("x-tyller-document", doc.as_str())],
            b"{}",
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let session: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = session["id"].as_str().unwrap().to_string();

        let payload = serde_json::json!({
            "session": session_id,
            "cmd": "settings_update",
            "args": {"patch": {"cliAgents": {"stored": null}}}
        });
        let payload = serde_json::to_vec(&payload).unwrap();
        let split = payload.len() / 2;
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let head = format!(
            "POST /api/app/invoke HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={full_token}\r\nContent-Length: {}\r\nConnection: close\r\nx-tyller-document: {doc}\r\n\r\n",
            payload.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&payload[..split]).await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert!(devices.update(&full.id, Grant { input: true, tabs: true, app: false }));
        stream.write_all(&payload[split..]).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let resp_head = String::from_utf8_lossy(&raw[..end]);
        let status: u16 = resp_head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let resp_body = &raw[end + 4..];
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(resp_body));
        assert!(
            String::from_utf8_lossy(resp_body).contains("may not use the app"),
            "{}",
            String::from_utf8_lossy(resp_body)
        );
        assert!(
            host.calls.lock().unwrap().is_empty(),
            "host must not be called: {:?}",
            host.calls.lock().unwrap()
        );
    }

    /// Answers with one refusal, as the host does before and after its boot.
    struct RefusingAccess(&'static str);
    impl crate::modules::web_remote::access::AccessProvider for RefusingAccess {
        fn current(&self, _s: &crate::modules::web_remote::access::AccessScope) -> bool { false }
        fn refusal(&self, _s: &crate::modules::web_remote::access::AccessScope) -> Option<crate::modules::web_remote::access::AccessError> {
            Some(crate::modules::web_remote::access::AccessError::new(self.0, "refused"))
        }
        fn snapshot(&self, _s: &crate::modules::web_remote::access::AccessScope) -> Result<crate::modules::web_remote::tabs::TabSnapshot, crate::modules::web_remote::access::AccessError> { unreachable!() }
        fn authorize_pty(&self, _s: &crate::modules::web_remote::access::AccessScope, _p: u32) -> Result<(), crate::modules::web_remote::access::AccessError> { unreachable!() }
    }

    #[tokio::test]
    async fn a_host_still_loading_its_spaces_does_not_say_unassigned() {
        use crate::modules::web_remote::devices::Grant;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (code, status, assigned) in [("workspace_unavailable", 503, true), ("unassigned", 403, false)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let mut deps = crate::modules::web_remote::server::tests::deps(port);
            deps.relay = Some(Arc::new(SessionManager::new(Arc::new(MockHost::new()))));
            deps.access = Arc::new(RefusingAccess(code));
            let (_, token) = deps.devices.add_with_grant("browser", Grant::ALL);
            let (_stop, stopped) = tokio::sync::watch::channel(false);
            tokio::spawn(crate::modules::web_remote::server::accept_loop(listener, deps, stopped));

            let (got, body) = reqwest_free_post(port, &token)("/api/app/session", &[], b"{}").await;
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!((got, body["code"].as_str()), (status, Some(code)));

            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let head = format!("GET /api/me HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n");
            stream.write_all(head.as_bytes()).await.unwrap();
            let mut me = String::new();
            stream.read_to_string(&mut me).await.unwrap();
            assert!(me.contains(&format!("\"assigned\":{assigned}")), "{code}: {me}");
        }
    }

    #[tokio::test]
    async fn a_full_browser_manages_paired_devices_within_its_own_scope() {
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::watch;

        use crate::modules::web_remote::devices::{DeviceStore, Grant, OrchestrationGrant, Pairing};
        use crate::modules::web_remote::http_rules::HostPolicy;
        use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
        use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
        use crate::modules::web_remote::tabs::TabRegistry;

        struct NoAssets;
        impl Assets for NoAssets {
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
        }
        struct NoPtys;
        impl PtySessions for NoPtys {
            fn terminal(
                &self,
                _: u32,
            ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
                None
            }
        }
        struct NoEvents;
        impl TabEvents for NoEvents {
            fn open(&self, _: &str, _: &str) -> Option<u32> {
                None
            }
            fn close(&self, _: u32) -> bool {
                false
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let host = Arc::new(MockHost::new());
        let relay = Arc::new(SessionManager::new(host.clone()));
        let sessions_relay = relay.clone();
        let (_stop_tx, stop_rx) = watch::channel(false);
        let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());
        let deps = Deps {
            assets: Arc::new(NoAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices: devices.clone(),
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: Some(relay),
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: None,
            transfers: None,
            access: Arc::new(AllowAllAccess),
            documents: documents.clone(),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        };
        tokio::spawn(accept_loop(listener, deps, stop_rx));

        async fn open_session(
            port: u16,
            devices: &DeviceStore,
            documents: &crate::modules::web_remote::access::DocumentRegistry,
            device_id: &str,
            token: &str,
        ) -> (String, String) {
            let doc = crate::modules::web_remote::access::mint_document_nonce();
            let epoch = devices.authenticate(token).map(|c| c.grant_epoch).unwrap_or(0);
            assert!(documents.bind(&doc, device_id, epoch));
            let client = reqwest_free_post(port, token);
            let (status, body) = client(
                "/api/app/session",
                &[("x-tyller-document", doc.as_str())],
                b"{}",
            )
            .await;
            assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
            let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
            (doc, sess["id"].as_str().unwrap().to_string())
        }

        async fn invoke(
            port: u16,
            token: &str,
            doc: &str,
            session: &str,
            cmd: &str,
            args: serde_json::Value,
        ) -> (u16, Vec<u8>) {
            let client = reqwest_free_post(port, token);
            let body = serde_json::json!({"session": session, "cmd": cmd, "args": args});
            client(
                "/api/app/invoke",
                &[("x-tyller-document", doc)],
                serde_json::to_vec(&body).unwrap().as_slice(),
            )
            .await
        }

        let spaces_s1: std::collections::BTreeSet<String> =
            ["s1".to_string()].into_iter().collect();
        let (caller, caller_token) =
            devices.add_with_grant_and_spaces("full", Grant::ALL, spaces_s1.clone());
        let (doc, session) =
            open_session(port, &devices, &documents, &caller.id, &caller_token).await;

        let (other, _other_token) = devices.add_with_grant_and_spaces(
            "other",
            Grant::ALL,
            spaces_s1.clone(),
        );
        let (target, _target_token) =
            devices.add_with_grant_and_spaces("target", Grant::default(), spaces_s1.clone());
        let hidden: std::collections::BTreeSet<String> =
            ["s1".to_string(), "hidden".to_string()].into_iter().collect();
        let (hidden_target, hidden_token) =
            devices.add_with_grant_and_spaces("hidden", Grant::ALL, hidden);

        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_devices_inventory",
            serde_json::json!({}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let rows: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let hidden_row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == hidden_target.id.as_str())
            .unwrap();
        assert_eq!(hidden_row["spaceIds"], serde_json::json!(["s1"]));
        assert!(!String::from_utf8_lossy(&body).contains("token"));

        // A device without App gets 403 for all five.
        let five = [
            ("remote_devices_inventory", serde_json::json!({})),
            (
                "remote_device_update",
                serde_json::json!({"id": target.id, "expectedEpoch": 1, "grant": {"input": true, "tabs": true, "app": true}}),
            ),
            ("remote_device_revoke", serde_json::json!({"id": target.id})),
            (
                "remote_device_set_spaces",
                serde_json::json!({"id": target.id, "expectedEpoch": 1, "spaceIds": ["s1"]}),
            ),
            (
                "remote_device_set_orchestration",
                serde_json::json!({"id": target.id, "expectedEpoch": 1, "spaceId": "s1", "grant": {"view": true}}),
            ),
        ];
        for grant in [
            Grant { input: false, tabs: true, app: false },
            Grant { input: true, tabs: false, app: false },
            Grant { input: true, tabs: true, app: false },
        ] {
            let (weak, weak_token) =
                devices.add_with_grant_and_spaces("weak", grant, spaces_s1.clone());
            let (weak_doc, weak_session) = if grant.app {
                open_session(port, &devices, &documents, &weak.id, &weak_token).await
            } else {
                (doc.clone(), session.clone())
            };
            for (cmd, args) in &five {
                let (status, body) = invoke(
                    port,
                    &weak_token,
                    &weak_doc,
                    &weak_session,
                    cmd,
                    args.clone(),
                )
                .await;
                assert_eq!(status, 403, "{cmd}: {}", String::from_utf8_lossy(&body));
            }
            sessions_relay.close_for_device(&weak.id);
        }

        // Self as target is refused for each write.
        for (cmd, args) in [
            (
                "remote_device_update",
                serde_json::json!({"id": caller.id, "expectedEpoch": 1, "grant": {"input": false, "tabs": false, "app": false}}),
            ),
            ("remote_device_revoke", serde_json::json!({"id": caller.id})),
            (
                "remote_device_set_spaces",
                serde_json::json!({"id": caller.id, "expectedEpoch": 1, "spaceIds": ["s1"]}),
            ),
            (
                "remote_device_set_orchestration",
                serde_json::json!({"id": caller.id, "expectedEpoch": 1, "spaceId": "s1", "grant": {}}),
            ),
        ] {
            let (status, body) =
                invoke(port, &caller_token, &doc, &session, cmd, args).await;
            assert_eq!(status, 403, "{cmd}: {}", String::from_utf8_lossy(&body));
        }

        // Lower, raise and delete another device.
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_update",
            serde_json::json!({"id": other.id, "expectedEpoch": 1, "grant": {"input": true, "tabs": false, "app": false}}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_update",
            serde_json::json!({"id": other.id, "expectedEpoch": 2, "grant": {"input": true, "tabs": true, "app": true}}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_revoke",
            serde_json::json!({"id": other.id}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert!(!devices.contains(&other.id));

        // A Space the caller lacks is refused; a hidden Space survives.
        let target_epoch = devices
            .inventory()
            .into_iter()
            .find(|row| row.id == hidden_target.id)
            .unwrap()
            .grant_epoch;
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_set_spaces",
            serde_json::json!({"id": hidden_target.id, "expectedEpoch": target_epoch, "spaceIds": ["s1", "s2"]}),
        )
        .await;
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_set_spaces",
            serde_json::json!({"id": hidden_target.id, "expectedEpoch": target_epoch, "spaceIds": ["s1"]}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert!(devices
            .authenticate(&hidden_token)
            .unwrap()
            .space_ids
            .contains("hidden"));

        // Explicit orchestration above the caller's ceiling is refused.
        let caller_epoch = devices.authenticate(&caller_token).unwrap().grant_epoch;
        devices
            .set_orchestration_grant(
                &caller.id,
                caller_epoch,
                "s1",
                OrchestrationGrant::default(),
            )
            .unwrap();
        let caller_epoch = devices.authenticate(&caller_token).unwrap().grant_epoch;
        documents.invalidate_device(&caller.id);
        sessions_relay.close_for_device(&caller.id);
        let doc = crate::modules::web_remote::access::mint_document_nonce();
        assert!(documents.bind(&doc, &caller.id, caller_epoch));
        let client = reqwest_free_post(port, &caller_token);
        let (status, body) = client(
            "/api/app/session",
            &[("x-tyller-document", doc.as_str())],
            b"{}",
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session = sess["id"].as_str().unwrap().to_string();
        let target_epoch = devices
            .inventory()
            .into_iter()
            .find(|row| row.id == target.id)
            .unwrap()
            .grant_epoch;
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_set_orchestration",
            serde_json::json!({"id": target.id, "expectedEpoch": target_epoch, "spaceId": "s1", "grant": {"view": true}}),
        )
        .await;
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));

        // Raising to Grant::ALL is capped where the caller is explicitly off.
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_device_update",
            serde_json::json!({"id": target.id, "expectedEpoch": target_epoch, "grant": {"input": true, "tabs": true, "app": true}}),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let row = devices
            .inventory()
            .into_iter()
            .find(|row| row.id == target.id)
            .unwrap();
        assert_eq!(
            devices.orchestration_grant(&target.id, row.grant_epoch, "s1"),
            Some(OrchestrationGrant::default())
        );

        // A grant lowered during the session is refused on the next request.
        assert!(devices.update(&caller.id, Grant { input: true, tabs: true, app: false }));
        let (status, body) = invoke(
            port,
            &caller_token,
            &doc,
            &session,
            "remote_devices_inventory",
            serde_json::json!({}),
        )
        .await;
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
    }

    type PostFuture = Pin<Box<dyn Future<Output = (u16, Vec<u8>)> + Send>>;

    fn reqwest_free_post(
        port: u16,
        token: &str,
    ) -> impl Fn(&str, &[(&str, &str)], &[u8]) -> PostFuture {
        let token = token.to_string();
        move |path: &str, extra: &[(&str, &str)], body: &[u8]| {
            let path = path.to_string();
            let extra: Vec<(String, String)> = extra
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let body = body.to_vec();
            let token = token.clone();
            Box::pin(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                let mut req = format!(
                    "POST {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={token}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in extra {
                    req.push_str(&format!("{k}: {v}\r\n"));
                }
                req.push_str("\r\n");
                stream.write_all(req.as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
                let mut raw = Vec::new();
                stream.read_to_end(&mut raw).await.unwrap();
                let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
                let head = String::from_utf8_lossy(&raw[..split]);
                let status: u16 = head
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse()
                    .unwrap();
                (status, raw[split + 4..].to_vec())
            })
        }
    }

    #[test]
    fn invoke_permission_accepts_inside_and_rejects_outside() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let access = RootedAccess(vec![root.clone()], vec![]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let inside = root.join("file.txt");
        std::fs::write(&inside, b"x").unwrap();
        let args = serde_json::json!({"root": inside.to_str().unwrap()});
        assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_ok());

        let outside = std::env::temp_dir().join("outside.txt");
        std::fs::write(&outside, b"x").unwrap();
        let args = serde_json::json!({"root": outside.to_str().unwrap()});
        assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_err());
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn invoke_permission_rejects_without_root_and_missing_args() {
        let access = RootedAccess(vec![], vec![]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let args = serde_json::json!({"root": "/tmp/x"});
        assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_err());
        let args = serde_json::json!({});
        assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_err());
    }

    #[test]
    fn invoke_permission_ssh_root_and_traversal() {
        let access = RootedAccess(vec![], vec![("host".into(), "/srv/app".into())]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let args = serde_json::json!({"paths": ["/srv/app/file.txt"], "workspace": {"kind":"ssh","host":"host"}});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_ok());

        let args = serde_json::json!({"paths": ["/srv/app2/file.txt"], "workspace": {"kind":"ssh","host":"host"}});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

        let args = serde_json::json!({"paths": ["/srv/app/../secret"], "workspace": {"kind":"ssh","host":"host"}});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

        let args = serde_json::json!({"paths": [42], "workspace": {"kind":"ssh","host":"host"}});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

        let args = serde_json::json!({"paths": ["/srv/app/file.txt"], "workspace": {"kind":"ssh","host":"other"}});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

        let args = serde_json::json!({"paths": ["/srv/app/file.txt"], "workspace": "not json"});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());
    }

    #[test]
    fn invoke_permission_local_text_ssh_still_checked() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let access = RootedAccess(vec![root.clone()], vec![]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        // workspace contains text "Ssh" but is local object -> treated as local, path must be in roots
        let outside = std::env::temp_dir().join("outside2.txt");
        std::fs::write(&outside, b"x").unwrap();
        let args = serde_json::json!({"paths": [outside.to_str().unwrap()], "workspace": {"kind":"local","note":"Ssh"}});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn invoke_permission_null_workspace_is_local() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let inside = root.join("f.txt");
        std::fs::write(&inside, b"x").unwrap();
        let access = RootedAccess(vec![root], vec![]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let args = serde_json::json!({"paths": [inside.to_str().unwrap()], "workspace": null});
        assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_ok());

        let outside_dir = tempfile::tempdir().unwrap();
        let outside = outside_dir.path().join("outside.txt");
        std::fs::write(&outside, b"x").unwrap();
        let outside = std::fs::canonicalize(&outside).unwrap();
        let args = serde_json::json!({"paths": [outside.to_str().unwrap()], "workspace": null});
        let err = check_invoke_permission(&access, &scope, "fs_download_grant", &args).unwrap_err();
        assert_eq!(err.code, "forbidden");
    }

    #[test]
    fn invoke_permission_fs_paths_missing_empty_rejected() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let access = RootedAccess(vec![root], vec![]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let args = serde_json::json!({});
        let err = check_invoke_permission(&access, &scope, "fs_download_grant", &args).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let args = serde_json::json!({"paths": []});
        let err = check_invoke_permission(&access, &scope, "fs_download_grant", &args).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn invoke_permission_lsp_missing_root_rejected() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let access = RootedAccess(vec![root], vec![]);
        let scope = crate::modules::web_remote::access::AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "s".into(),
            document_id: "d".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let args = serde_json::json!({});
        let err = check_invoke_permission(&access, &scope, "lsp_spawn", &args).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }
}

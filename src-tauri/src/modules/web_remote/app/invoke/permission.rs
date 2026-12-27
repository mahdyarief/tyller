//! Who calls, over which transport, and whether the command may run.

use super::*;

/// Allow SSH state and a payload-free worktree invalidation. Browsers must
/// request cards through the scoped command to see any paths.
pub(super) fn is_browser_event(cmd: &str, body: &InvokeRequestBody) -> bool {
    matches!(cmd, "plugin:event|listen" | "plugin:event|unlisten")
        && matches!(body, InvokeRequestBody::Json(args)
            if matches!(args.get("event").and_then(|e| e.as_str()), Some(crate::modules::remote::commands::STATE_EVENT | "tyller:worktree-changed")))
}

/// A paired device with full access (input, tabs and app all true, the same as
/// [`Grant::ALL`]) may change agent start commands, because it can already
/// type any command in a terminal. Every other device reads them for its
/// picker and is refused.
pub(super) fn changes_agent_commands(cmd: &str, body: &InvokeRequestBody) -> bool {
    const KEYS: [&str; 3] = [
        "autoApproveWorkerRequests",
        "cliAgents",
        "agentLaunchCommands",
    ];
    let InvokeRequestBody::Json(args) = body else {
        return false;
    };
    match cmd {
        "settings_update" => KEYS.iter().any(|key| args["patch"].get(key).is_some()),
        "settings_reset" => args["keys"].as_array().is_some_and(|keys| {
            keys.iter()
                .any(|k| k.as_str().is_some_and(|k| KEYS.contains(&k)))
        }),
        _ => false,
    }
}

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

const MAX_READ_BYTES: usize = 64 * 1024;

const MAX_WRITE_BYTES: usize = 1024 * 1024;

pub(super) const MAX_CONTROL_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn max_body_for(class: CommandClass) -> usize {
    match class {
        CommandClass::Read => MAX_READ_BYTES,
        CommandClass::Write => MAX_WRITE_BYTES,
        CommandClass::Control => MAX_CONTROL_BYTES,
        CommandClass::Native => 0,
    }
}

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
            Some(v) => serde_json::from_value(v)
                .map_err(|_| AccessError::invalid_request("invalid workspace"))?,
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
                    let s = p
                        .as_str()
                        .ok_or_else(|| AccessError::invalid_request("invalid path"))?;
                    to_check.push(s.to_string());
                }
                if to_check.is_empty() {
                    return Err(AccessError::invalid_request("missing paths"));
                }
                let host_s = host.to_string();
                for p in to_check {
                    if !crate::modules::remote_access::is_plain_server_path(&p) {
                        return Err(AccessError::denied("path outside granted space"));
                    }
                    let allowed = ssh_roots.iter().any(|(h, root)| {
                        h == &host_s && {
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

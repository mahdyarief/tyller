use super::*;

pub(super) fn authenticate(
    request: &ControlRequest,
    state: &ControlState,
    host: &dyn AgentHost,
) -> Result<Option<u32>, ControlResponse> {
    if !valid_request_id(&request.id) {
        return Err(ControlResponse::failure(
            SERVER_RESPONSE_ID,
            "invalid_request",
            "request id must be 1-128 safe ASCII characters",
        ));
    }
    if request.protocol != PROTOCOL_VERSION {
        return Err(ControlResponse::failure(
            request.id.clone(),
            "unsupported_protocol",
            format!(
                "protocol {} is unsupported; expected {PROTOCOL_VERSION}",
                request.protocol
            ),
        ));
    }
    let Some(runtime) = state.0.runtime.get() else {
        return Err(ControlResponse::failure(
            request.id.clone(),
            "server_unavailable",
            "control server is not initialized",
        ));
    };
    let unauthorized = || {
        ControlResponse::failure(
            request.id.clone(),
            "unauthorized",
            "invalid or expired control credential",
        )
    };
    if state.0.shutting_down.load(Ordering::Acquire) {
        return Err(unauthorized());
    }
    if constant_time_eq(request.token.as_bytes(), runtime.token.as_bytes()) {
        return if request.method == METHOD_HOOK {
            Err(unauthorized())
        } else {
            Ok(None)
        };
    }
    // Shell startup files may call the CLI before spawn returns. Wait for
    // publication (or failed-spawn cleanup), without admitting a pending token.
    let starting = state.0.starting.lock().unwrap_or_else(|e| e.into_inner());
    let (starting, timeout) = state
        .0
        .started
        .wait_timeout_while(starting, FRONTEND_TIMEOUT, |tokens| {
            tokens.iter().any(|token| carries(request, token))
        })
        .unwrap_or_else(|e| e.into_inner());
    if timeout.timed_out() && starting.iter().any(|token| carries(request, token)) {
        return Err(ControlResponse::failure(
            request.id.clone(),
            "server_unavailable",
            "terminal is still starting",
        ));
    }
    drop(starting);
    if state.0.shutting_down.load(Ordering::Acquire) {
        return Err(unauthorized());
    }
    let pane = request.caller.pane_id.ok_or_else(unauthorized)?;
    let mut panes = state.0.panes.lock().unwrap_or_else(|e| e.into_inner());
    if !METHODS.contains(&request.method.as_str()) {
        return Err(unauthorized());
    }
    let credentials = panes.get_mut(&pane).ok_or_else(unauthorized)?;
    let index = credentials
        .iter()
        .position(|credential| carries(request, &credential.token))
        .ok_or_else(unauthorized)?;
    let credential = &mut credentials[index];
    if host.pane(pane, Some(credential.pty_id)).is_none() {
        let gone = credentials.swap_remove(index).pty_id;
        drop(panes);
        state
            .0
            .contacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&gone);
        return Err(unauthorized());
    }
    let pty_id = credential.pty_id;
    if request.method == METHOD_HOOK {
        if !credential.seen.insert(request.id.clone()) {
            return Err(ControlResponse::failure(
                request.id.clone(),
                "duplicate_request",
                "hook request was already handled",
            ));
        }
        credential.order.push_back(request.id.clone());
        if credential.order.len() > RECENT_HOOK_IDS {
            if let Some(oldest) = credential.order.pop_front() {
                credential.seen.remove(&oldest);
            }
        }
    } else {
        drop(panes);
        state.record_contact(pty_id);
    }
    Ok(Some(pty_id))
}

/// The pane a hosted pty belongs to; accepting it also records contact.
#[cfg(unix)]
pub(super) fn hosted_pane(
    ptys: &crate::modules::pty::PtyState,
    state: &ControlState,
    pty: u32,
) -> Option<u32> {
    let pane_id = ptys.session_handle(pty)?.pane_id?;
    state.record_contact(pty);
    Some(pane_id)
}

#[cfg(unix)]
pub(crate) fn hosted_public(
    app: &tauri::AppHandle,
    pty: u32,
    id: &str,
    mut envelope: Value,
) -> ControlResponse {
    let Some(pane_id) = hosted_pane(
        &app.state::<crate::modules::pty::PtyState>(),
        &app.state::<ControlState>(),
        pty,
    ) else {
        return ControlResponse::failure(id, "no_context", "Terminal is not attached");
    };
    crate::modules::workspace_state::worker_host::contact_changed(app, pty);
    let request = ControlRequest {
        protocol: PROTOCOL_VERSION,
        id: id.into(),
        token: String::new(),
        method: String::new(),
        params: envelope["args"].take(),
        caller: tyller_control_protocol::CallerContext {
            pane_id: Some(pane_id),
        },
    };
    match envelope["operation"].as_str() {
        Some("capabilities") => ControlResponse::success(
            id,
            json!({"protocol":PROTOCOL_VERSION,"host":true,"public_ops":public::operations(app,&request,Some(pty))}),
        ),
        Some("public.call") => {
            public::dispatch(request, app, &app.state::<ControlState>(), Some(pty))
        }
        _ => ControlResponse::failure(id, "unsupported", "Invalid public request"),
    }
}

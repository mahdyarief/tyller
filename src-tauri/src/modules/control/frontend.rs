use super::*;

pub(super) fn forward_to_frontend(
    request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
) -> ControlResponse {
    forward_to_frontend_with_timeout(request, app, state, FRONTEND_TIMEOUT)
}

fn forward_to_frontend_with_timeout(
    request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
    timeout: Duration,
) -> ControlResponse {
    let context =
        match crate::modules::workspace_state::control_context(app, request.caller.pane_id) {
            Ok(context) => context,
            Err(error) => return ControlResponse::failure(request.id, "frontend_not_ready", error),
        };

    forward_in_context(request, app, state, timeout, context)
}

pub(super) fn forward_in_context(
    request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
    timeout: Duration,
    mut context: crate::modules::workspace_state::ControlContext,
) -> ControlResponse {
    #[derive(Clone, serde::Serialize)]
    struct UiRequest {
        #[serde(flatten)]
        request: FrontendRequest,
        context: crate::modules::workspace_state::ControlContext,
    }

    let id = request.id;
    let pane = request.caller.pane_id;
    let frontend = FrontendRequest {
        id: id.clone(),
        method: request.method,
        params: request.params,
        caller: request.caller,
    };
    match page::origin(app, pane, &context) {
        Ok(None) => {}
        Ok(Some(client)) => {
            context.window_id = client.label.clone();
            let payload = json!(UiRequest {
                request: frontend,
                context: context.clone()
            });
            let (handle, target) = (app.clone(), client.clone());
            let call = page::PageCall {
                client,
                payload,
                claimed: false,
                still: Arc::new(move || page::unchanged(&handle, pane, &context, &target)),
            };
            return page::ask(state, id, call, timeout, &|| {
                app.state::<StateStream>().touch_remote_topic(page::TOPIC);
            });
        }
        Err(code) => {
            return ControlResponse::failure(
                id,
                code,
                "The page showing this terminal is unavailable",
            )
        }
    }

    if !state.0.frontend_ready.load(Ordering::Acquire) {
        return ControlResponse::failure(
            id,
            "frontend_not_ready",
            "Tyller is still restoring its workspace; try again shortly",
        );
    }
    let receiver = match park(state, &id, None) {
        Ok(receiver) => receiver,
        Err(response) => return *response,
    };
    let window = context.window_id.clone();
    if let Err(error) = app.emit_to(
        window,
        CONTROL_EVENT,
        UiRequest {
            request: frontend,
            context,
        },
    ) {
        state
            .0
            .pending
            .lock()
            .expect("control pending poisoned")
            .remove(&id);
        return ControlResponse::failure(
            id,
            "frontend_unavailable",
            format!("could not reach Tyller UI: {error}"),
        );
    }
    settle(state, id, receiver, timeout)
}

pub(super) fn park(
    state: &ControlState,
    id: &str,
    page: Option<page::PageCall>,
) -> Result<Receiver<FrontendResponse>, Box<ControlResponse>> {
    let mut pending = state.0.pending.lock().expect("control pending poisoned");
    if pending.len() >= MAX_PENDING_REQUESTS {
        return Err(Box::new(ControlResponse::failure(
            id,
            "server_busy",
            "too many pending frontend requests",
        )));
    }
    if pending.contains_key(id) {
        return Err(Box::new(ControlResponse::failure(
            id,
            "duplicate_id",
            "request id is already pending",
        )));
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    pending.insert(id.to_owned(), PendingRequest { sender, page });
    Ok(receiver)
}

pub(super) fn settle(
    state: &ControlState,
    id: String,
    receiver: Receiver<FrontendResponse>,
    timeout: Duration,
) -> ControlResponse {
    match receiver.recv_timeout(timeout) {
        Ok(response) if response.ok => {
            ControlResponse::success(id, response.result.unwrap_or(Value::Null))
        }
        Ok(response) => {
            let error = response.error.unwrap_or_else(|| {
                tyller_control_protocol::ControlError::new(
                    "frontend_error",
                    "frontend request failed",
                )
            });
            ControlResponse::failure(id, error.code, error.message)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            state
                .0
                .pending
                .lock()
                .expect("control pending poisoned")
                .remove(&id);
            ControlResponse::failure(id, "frontend_timeout", "Tyller UI did not respond in time")
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => ControlResponse::failure(
            id,
            "frontend_unavailable",
            "Tyller UI response channel closed",
        ),
    }
}

pub(super) fn askpass_request(
    request: ControlRequest,
    state: &ControlState,
    app: &tauri::AppHandle,
) -> ControlResponse {
    if !valid_request_id(&request.id)
        || request.protocol != PROTOCOL_VERSION
        || state.0.runtime.get().is_none()
        || state.0.shutting_down.load(Ordering::Acquire)
    {
        return ControlResponse::failure(
            request.id,
            "unauthorized",
            "invalid or expired askpass credential",
        );
    }
    let (grant, host) = {
        let entries = state.0.askpass.lock().unwrap_or_else(|e| e.into_inner());
        let Some((token, entry)) = entries
            .iter()
            .find(|(token, _)| constant_time_eq(token.as_bytes(), request.token.as_bytes()))
        else {
            return ControlResponse::failure(
                request.id,
                "unauthorized",
                "invalid or expired askpass credential",
            );
        };
        (token.clone(), entry.host.clone())
    };
    let params: AskpassParams = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            return ControlResponse::failure(
                request.id,
                "invalid_params",
                format!("invalid askpass parameters: {error}"),
            );
        }
    };
    if params.prompt.len() > MAX_ASKPASS_PROMPT {
        return ControlResponse::failure(
            request.id,
            "invalid_params",
            "askpass prompt is too long",
        );
    }
    let id = request.id;
    {
        let mut entries = state.0.askpass.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.get_mut(&grant) else {
            return ControlResponse::failure(
                id,
                "unauthorized",
                "invalid or expired askpass credential",
            );
        };
        if !entry.pending.insert(id.clone()) {
            return ControlResponse::failure(id, "duplicate_id", "request id is already pending");
        }
    }
    let kind = classify(&params.prompt, params.hint.as_deref());
    let forwarded = ControlRequest {
        protocol: request.protocol,
        id: id.clone(),
        token: request.token,
        method: METHOD_ASKPASS.to_string(),
        params: serde_json::to_value(AskpassQuestion {
            host,
            prompt: params.prompt,
            kind,
        })
        .expect("askpass question serializes"),
        caller: Default::default(),
    };
    let response = forward_to_frontend_with_timeout(forwarded, app, state, ASKPASS_WAIT);
    if let Some(entry) = state
        .0
        .askpass
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(&grant)
    {
        entry.pending.remove(&id);
    }
    response
}

#[tauri::command]
#[specta::specta]
pub fn control_frontend_ready(state: tauri::State<'_, ControlState>, ready: bool) {
    state.0.frontend_ready.store(ready, Ordering::Release);
}

#[tauri::command]
#[specta::specta]
pub fn control_respond(
    state: tauri::State<'_, ControlState>,
    request_id: String,
    response: FrontendResponse,
) -> bool {
    let mut pending = state.0.pending.lock().expect("control pending poisoned");
    if pending
        .get(&request_id)
        .is_none_or(|entry| entry.page.is_some())
    {
        return false;
    }
    pending
        .remove(&request_id)
        .is_some_and(|entry| entry.sender.send(response).is_ok())
}

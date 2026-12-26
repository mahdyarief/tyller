//! Requests for the `/app` page that shows the caller's Space. They travel on
//! that page's own state stream, never as an event other windows could see.
use super::*;
use crate::modules::web_remote::access::{AccessError, AccessScope};
use crate::modules::web_remote::app::sessions::{RelayClient, SessionManager};
use crate::modules::web_remote::devices::DeviceStore;
use crate::modules::workspace_state::{control_context, ControlContext};

pub(crate) const TOPIC: &str = "control-requests";

pub(super) struct PageCall {
    pub client: RelayClient,
    /// What the page receives: id, method, params and context.
    pub payload: Value,
    /// Set once, when the page starts the action.
    pub claimed: bool,
    pub still: Arc<dyn Fn() -> bool + Send + Sync>,
}

/// The page behind `window`. `None` is a desktop window; an error means the
/// page cannot be used, and nothing else may take its place.
pub(super) fn page_for_window(
    relay: Option<&SessionManager>,
    devices: &DeviceStore,
    window: &str,
    space: &str,
) -> Result<Option<(RelayClient, bool)>, &'static str> {
    if window == "main" || window.starts_with("space-") {
        return Ok(None);
    }
    let (client, connected) = relay
        .and_then(|relay| relay.client_for_label(window))
        .ok_or("frontend_unavailable")?;
    let granted = devices.has_app(&client.device_id)
        && devices
            .granted_spaces(&client.device_id, client.grant_epoch)
            .is_some_and(|spaces| spaces.contains(space));
    if !granted {
        return Err("stale_context");
    }
    Ok(Some((client, connected)))
}

fn resolve(
    app: &tauri::AppHandle,
    space: &str,
) -> Result<Option<(RelayClient, bool)>, &'static str> {
    let meta = app
        .state::<WorkspaceService>()
        .remote_space_meta(space)
        .ok()
        .flatten()
        .ok_or("stale_context")?;
    let web = app.state::<WebRemoteState>();
    page_for_window(
        web.relay_sessions().as_deref(),
        &web.devices(),
        meta.window(),
        space,
    )
}

/// The client a terminal's request belongs to: the one page or desktop window
/// that shows its Space.
pub(super) fn origin(
    app: &tauri::AppHandle,
    pane: Option<u32>,
    context: &ControlContext,
) -> Result<Option<RelayClient>, &'static str> {
    if pane.is_none() {
        return Ok(None);
    }
    match resolve(app, &context.space_id)? {
        None => Ok(None),
        Some((client, true)) => Ok(Some(client)),
        Some((_, false)) => Err("frontend_unavailable"),
    }
}

/// Same page, document, grant, Space and tab as when the request was routed.
pub(super) fn unchanged(
    app: &tauri::AppHandle,
    pane: Option<u32>,
    context: &ControlContext,
    client: &RelayClient,
) -> bool {
    resolve(app, &context.space_id).is_ok_and(|now| now.is_some_and(|(now, _)| now == *client))
        && control_context(app, pane)
            .is_ok_and(|now| now.space_id == context.space_id && now.tab_id == context.tab_id)
}

pub(super) fn ask(
    state: &ControlState,
    id: String,
    call: PageCall,
    timeout: Duration,
    wake: &dyn Fn(),
) -> ControlResponse {
    let still = call.still.clone();
    let receiver = match park(state, &id, Some(call)) {
        Ok(receiver) => receiver,
        Err(response) => return *response,
    };
    wake();
    let response = settle(state, id.clone(), receiver, timeout);
    wake();
    if still() {
        response
    } else {
        ControlResponse::failure(
            id,
            "stale_context",
            "The page changed during the request; the action may have run",
        )
    }
}

impl ControlState {
    /// The requests `client` has not started yet.
    pub(crate) fn page_requests(&self, client: &RelayClient) -> Value {
        let pending = self.0.pending.lock().expect("control pending poisoned");
        pending
            .values()
            .filter_map(|entry| entry.page.as_ref())
            .filter(|call| call.client == *client && !call.claimed)
            .map(|call| call.payload.clone())
            .collect()
    }

    /// Without `response`, starts the request, once. With it, answers the
    /// request this same page started. False when it is no longer valid.
    pub(super) fn page_turn(
        &self,
        client: &RelayClient,
        id: &str,
        response: Option<FrontendResponse>,
    ) -> bool {
        let mine = |entry: Option<&PendingRequest>| {
            entry
                .and_then(|entry| entry.page.as_ref())
                .filter(|call| call.client == *client && call.claimed == response.is_some())
                .map(|call| call.still.clone())
        };
        // Checked without the lock: `still` reads the workspace.
        let still = mine(
            self.0
                .pending
                .lock()
                .expect("control pending poisoned")
                .get(id),
        );
        if !still.is_some_and(|still| still()) {
            return false;
        }
        let mut pending = self.0.pending.lock().expect("control pending poisoned");
        if mine(pending.get(id)).is_none() {
            return false;
        }
        match response {
            Some(response) => pending
                .remove(id)
                .is_some_and(|entry| entry.sender.send(response).is_ok()),
            None => {
                if let Some(call) = pending.get_mut(id).and_then(|entry| entry.page.as_mut()) {
                    call.claimed = true;
                }
                true
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Turn {
    request_id: String,
    #[serde(default)]
    response: Option<FrontendResponse>,
}

pub(crate) fn client(scope: &AccessScope, label: String) -> RelayClient {
    RelayClient {
        label,
        session_id: scope.session_id.clone(),
        device_id: scope.device_id.clone(),
        document_id: scope.document_id.clone(),
        grant_epoch: scope.grant_epoch,
    }
}

pub(crate) fn turn(
    app: &tauri::AppHandle,
    client: &RelayClient,
    args: Value,
) -> Result<Value, AccessError> {
    let turn: Turn = serde_json::from_value(args)
        .map_err(|_| AccessError::invalid_request("invalid control request"))?;
    Ok(json!(app.state::<ControlState>().page_turn(
        client,
        &turn.request_id,
        turn.response
    )))
}

#[cfg(test)]
#[path = "../tests/control_page.rs"]
mod tests;

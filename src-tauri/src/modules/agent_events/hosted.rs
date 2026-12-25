use std::time::{Duration, Instant};

use tauri::Manager;
use tyller_control_protocol::hook::{normalize, AgentEvent, HookFacts, HookKind};

use super::{
    await_decision, droppable, intent_for, now_ms, AgentHost, Cancel, TauriAgentHost, Verdict,
    DECISION_POLL,
};

/// Processes one hook event forwarded by the terminal host's control socket,
/// so a hosted shell's agent event is displayed while the app is running.
/// When the host held the request for a decision, this brokers it like the
/// in-process path and sends the result back to the host.
pub fn handle_hosted(
    app: &tauri::AppHandle,
    pty_app: u32,
    params_value: serde_json::Value,
    decision_id: Option<String>,
) {
    use crate::modules::control::ControlState;
    use crate::modules::pty::hosted_client;

    let params: tyller_control_protocol::hook::HookParams = match serde_json::from_value(params_value) {
        Ok(params) => params,
        Err(_) => return,
    };
    let Some(agent) = tyller_control_protocol::hook::AgentName::parse(&params.agent) else {
        return;
    };
    let state = app.state::<crate::modules::pty::PtyState>();
    let session = match state.session_handle(pty_app) {
        Some(session) => session,
        None => return,
    };
    let Some(pane_id) = session.pane_id else {
        return;
    };
    let owner = session.owner.clone();
    let link = session.link.clone();

    let mut facts = match normalize(agent, &params.event, &params.payload) {
        Ok(facts) => facts,
        Err(_) => return,
    };

    let control = app.state::<ControlState>();
    let hook_state = control.hooks();
    if droppable(facts.kind) {
        let allowed = hook_state
            .limiter
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .allow(pty_app, Instant::now());
        if !allowed {
            return;
        }
    }

    let intent = intent_for(&facts);
    let (transitions, run) = link.apply_hook(agent.as_str(), intent);

    // Decision brokering, mirroring the in-process path when the host held
    // the request and a UI window is ready.
    let pending = if facts.decision_capable
        && params.wait_secs.is_some()
        && decision_id.is_some()
    {
        hook_state.broker.register(pty_app, &owner).ok()
    } else {
        None
    };
    if let Some((id, _)) = &pending {
        if let Some(permission) = facts.permission.as_mut() {
            permission.request_id = Some(id.clone());
        }
        if let Some(host_id) = &decision_id {
            hosted_client::remember_host_decision(id.clone(), host_id.clone());
        }
    }

    let event = AgentEvent {
        pane_id,
        pty_id: pty_app,
        agent,
        facts,
        at: now_ms(),
    };
    let host = TauriAgentHost(app);
    host.emit_event(&owner, &event, &link, run);
    for transition in transitions {
        host.emit_signal(transition.into_signal(pty_app));
    }

    let Some((wait, id, receiver)) = pending.map(|(id, rx)| {
        (
            Duration::from_secs(u64::from(params.wait_secs.unwrap_or(0).min(600))),
            id,
            rx,
        )
    }) else {
        return;
    };

    let verdict = await_decision(&receiver, wait, DECISION_POLL, || {
        if !hook_state.broker.ui_ready(&owner) {
            Some(Cancel::UiGone)
        } else if state
            .session_handle(pty_app)
            .is_none()
        {
            Some(Cancel::PaneClosed)
        } else {
            None
        }
    });
    hook_state.broker.discard(&id);

    let decision = match verdict {
        Verdict::Decided(decision) => decision,
        Verdict::Cancelled(_) => tyller_control_protocol::hook::HookDecision::Ask,
    };
    if let Some(host_id) = &decision_id {
        hosted_client::send_host_decision(host_id, &decision);
    }

    // Emit the resolved permission event for the UI, mirroring in-process.
    let mut resolved = HookFacts::new(HookKind::PermissionResolved);
    resolved.session_id = None;
    resolved.permission = event.facts.permission.clone().map(|mut permission| {
        permission.request_id = Some(id);
        permission.suggestions.clear();
        permission.outcome = Some(match &decision {
            tyller_control_protocol::hook::HookDecision::Allow { .. } => "allow".to_string(),
            tyller_control_protocol::hook::HookDecision::Deny { .. } => "deny".to_string(),
            tyller_control_protocol::hook::HookDecision::Ask => "ask".to_string(),
        });
        permission
    });
    let resolved_event = AgentEvent {
        pane_id,
        pty_id: pty_app,
        agent,
        facts: resolved,
        at: now_ms(),
    };
    host.emit_event(&owner, &resolved_event, &link, run);
}

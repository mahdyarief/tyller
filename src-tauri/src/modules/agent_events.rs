//! Server side of `tyller hook`: validates a hook delivered over the control
//! socket, turns it into a `tyller:agent-event`, keeps the legacy
//! `tyller:agent-signal` stream in step, and brokers permission decisions.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;
use tauri::{Emitter, Manager};
use tyller_control_protocol::hook::{
    normalize, AgentEvent, AgentName, HookDecision, HookFacts, HookKind, HookParams, HookResult,
    NormalizeError, MAX_DECISION_SECS,
};
use tyller_control_protocol::{ControlRequest, ControlResponse};

use crate::modules::agent_state;
use crate::modules::pty::agent_detect::{AgentLink, AgentSignal, HookIntent};
use crate::modules::pty::PaneTarget;

pub const AGENT_EVENT: &str = "tyller:agent-event";
const SIGNAL_EVENT: &str = "tyller:agent-signal";

const MAX_PENDING_DECISIONS: usize = 16;
const MAX_PENDING_PER_PANE: usize = 4;
const DECISION_POLL: Duration = Duration::from_millis(200);
const BUCKET_CAPACITY: f64 = 100.0;
const BUCKET_REFILL_PER_SEC: f64 = 50.0;
const BUCKET_IDLE: Duration = Duration::from_secs(60);

/// Everything the hook handler needs from the running app.
pub trait AgentHost: Send + Sync {
    fn pane(&self, pane_id: u32, expected_pty: Option<u32>) -> Option<PaneTarget>;
    fn emit_event(&self, owner: &str, event: &AgentEvent, link: &AgentLink, run: Option<u64>);
    fn emit_signal(&self, signal: AgentSignal);
}

pub struct TauriAgentHost<'a>(pub &'a tauri::AppHandle);

impl AgentHost for TauriAgentHost<'_> {
    fn pane(&self, pane_id: u32, expected_pty: Option<u32>) -> Option<PaneTarget> {
        self.0
            .try_state::<crate::modules::pty::PtyState>()?
            .pane_target(pane_id, expected_pty)
    }

    fn emit_event(&self, owner: &str, event: &AgentEvent, link: &AgentLink, run: Option<u64>) {
        agent_state::hook(self.0, event, link, run);
        if run.is_some_and(|run| link.is_current_run(run)) {
            crate::modules::workspace_state::worker_host::session_seen(self.0, event);
        }
        let _ = self.0.emit_to(owner, AGENT_EVENT, event);
    }

    fn emit_signal(&self, signal: AgentSignal) {
        let _ = self.0.emit(SIGNAL_EVENT, signal);
    }
}
#[derive(Default)]
pub struct HookState {
    pub broker: DecisionBroker,
    limiter: Mutex<HookLimiter>,
}
fn droppable(kind: HookKind) -> bool {
    matches!(
        kind,
        HookKind::ToolStart
            | HookKind::ToolEnd
            | HookKind::SubagentStart
            | HookKind::SubagentStop
            | HookKind::Notification
    )
}

const INFORMATIONAL_NOTIFICATIONS: &[&str] = &[
    "auth_success",
    "elicitation_complete",
    "elicitation_response",
    "agent_completed",
    "quota_auto_resume_fired",
    "quota_auto_resume_stale",
    "quota_auto_resume_disabled",
    "plugin_notification",
];

/// What a hook means for the legacy working/attention/finished signals.
pub fn intent_for(facts: &HookFacts) -> HookIntent {
    match facts.kind {
        HookKind::SessionStart => HookIntent::Start,
        HookKind::Prompt => HookIntent::Working,
        HookKind::ToolStart
        | HookKind::ToolEnd
        | HookKind::SubagentStart
        | HookKind::SubagentStop => HookIntent::Activity,
        HookKind::PermissionRequest | HookKind::StopFailure => HookIntent::Attention,
        HookKind::Notification => {
            let informational = facts
                .notification_type
                .as_deref()
                .is_some_and(|kind| INFORMATIONAL_NOTIFICATIONS.contains(&kind));
            if informational {
                HookIntent::Quiet
            } else {
                HookIntent::Attention
            }
        }
        HookKind::Stop | HookKind::Interrupt => HookIntent::Finished,
        HookKind::SessionEnd | HookKind::PermissionResolved => HookIntent::Quiet,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn peer_closed(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let mut byte = [0_u8; 1];
    let closed = match stream.peek(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(error) => !matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ),
    };
    let _ = stream.set_nonblocking(false);
    closed
}

/// Tells the CLI the request is waiting for the UI, so it can tell a slow
/// decision from an endpoint that never answers.
fn write_held(stream: &TcpStream, request: &ControlRequest) -> std::io::Result<()> {
    let held = ControlResponse::success(
        request.id.clone(),
        json!(HookResult {
            accepted: true,
            held: true,
            decision: None,
        }),
    );
    let mut bytes = serde_json::to_vec(&held).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    let mut writer = stream;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn reject(request: &ControlRequest, code: &str, message: &str) -> ControlResponse {
    ControlResponse::failure(request.id.clone(), code, message)
}

fn accepted(request: &ControlRequest, decision: Option<HookDecision>) -> ControlResponse {
    let result = HookResult {
        accepted: true,
        decision,
        ..HookResult::default()
    };
    ControlResponse::success(request.id.clone(), json!(result))
}

/// Handles one authenticated `hook` request. May block for a decision.
pub fn handle_bound(
    stream: &TcpStream,
    request: &ControlRequest,
    state: &HookState,
    host: &dyn AgentHost,
    expected_pty: u32,
) -> ControlResponse {
    handle_impl(stream, request, state, host, Some(expected_pty))
}

#[cfg(test)]
pub fn handle(
    stream: &TcpStream,
    request: &ControlRequest,
    state: &HookState,
    host: &dyn AgentHost,
) -> ControlResponse {
    handle_impl(stream, request, state, host, None)
}

fn handle_impl(
    stream: &TcpStream,
    request: &ControlRequest,
    state: &HookState,
    host: &dyn AgentHost,
    expected_pty: Option<u32>,
) -> ControlResponse {
    let params: HookParams = match serde_json::from_value(request.params.clone()) {
        Ok(params) => params,
        Err(error) => {
            return reject(
                request,
                "invalid_params",
                &format!("invalid hook parameters: {error}"),
            );
        }
    };
    let Some(agent) = AgentName::parse(&params.agent) else {
        return reject(request, "invalid_params", "unknown agent");
    };
    let Some(pane_id) = request.caller.pane_id else {
        return reject(request, "unknown_pane", "hook requires a Tyller pane");
    };
    let Some(target) = host.pane(pane_id, expected_pty) else {
        return if expected_pty.is_some() {
            reject(
                request,
                "unauthorized",
                "pane credential generation expired",
            )
        } else {
            reject(request, "unknown_pane", "pane has no live terminal")
        };
    };
    let mut facts = match normalize(agent, &params.event, &params.payload) {
        Ok(facts) => facts,
        Err(NormalizeError::UnsupportedEvent) => {
            return ControlResponse::success(
                request.id.clone(),
                json!(HookResult {
                    accepted: false,
                    ..HookResult::default()
                }),
            );
        }
    };
    if droppable(facts.kind) {
        let allowed = state
            .limiter
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .allow(target.pty_id, Instant::now());
        if !allowed {
            return ControlResponse::success(
                request.id.clone(),
                json!(HookResult {
                    accepted: false,
                    ..HookResult::default()
                }),
            );
        }
    }

    let intent = intent_for(&facts);
    let (transitions, run) = target.link.apply_hook(agent.as_str(), intent);

    let wait = params
        .wait_secs
        .filter(|_| facts.decision_capable)
        .map(|secs| Duration::from_secs(u64::from(secs.min(MAX_DECISION_SECS))));
    let pending = wait.and_then(
        |wait| match state.broker.register(target.pty_id, &target.owner) {
            Ok((id, receiver)) => Some((wait, id, receiver)),
            Err(_) => None,
        },
    );
    if let Some((_, id, _)) = &pending {
        if let Some(permission) = facts.permission.as_mut() {
            permission.request_id = Some(id.clone());
        }
    }
    let event = |facts: HookFacts| AgentEvent {
        pane_id,
        pty_id: target.pty_id,
        agent,
        facts,
        at: now_ms(),
    };
    let preview = facts.permission.clone();
    host.emit_event(&target.owner, &event(facts), &target.link, run);
    for transition in transitions {
        host.emit_signal(transition.into_signal(target.pty_id));
    }

    let Some((wait, id, receiver)) = pending else {
        return accepted(request, None);
    };
    let verdict = if write_held(stream, request).is_err() {
        Verdict::Cancelled(Cancel::AgentGone)
    } else {
        await_decision(&receiver, wait, DECISION_POLL, || {
            if !state.broker.ui_ready(&target.owner) {
                Some(Cancel::UiGone)
            } else if host.pane(pane_id, Some(target.pty_id)).is_none() {
                Some(Cancel::PaneClosed)
            } else if peer_closed(stream) {
                Some(Cancel::AgentGone)
            } else {
                None
            }
        })
    };
    state.broker.discard(&id);

    let (decision, outcome) = match verdict {
        Verdict::Decided(decision) => {
            let outcome = match &decision {
                HookDecision::Allow { .. } => "allow",
                HookDecision::Deny { .. } => "deny",
                HookDecision::Ask => "ask",
            };
            (decision, outcome)
        }
        Verdict::Cancelled(cancel) => (HookDecision::Ask, cancel.outcome()),
    };
    let mut resolved = HookFacts::new(HookKind::PermissionResolved);
    resolved.session_id = None;
    resolved.permission = preview.map(|mut permission| {
        permission.request_id = Some(id);
        permission.suggestions.clear();
        permission.outcome = Some(outcome.to_string());
        permission
    });
    host.emit_event(&target.owner, &event(resolved), &target.link, run);
    accepted(request, Some(decision))
}

#[tauri::command]
#[specta::specta]
pub fn agent_decisions_ready(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::modules::control::ControlState>,
    ready: bool,
) {
    state
        .hooks()
        .broker
        .set_window_ready(webview.label(), ready);
}

/// Answers a pending permission request owned by the caller.
#[tauri::command]
#[specta::specta]
pub fn agent_decision_respond(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::modules::control::ControlState>,
    request_id: String,
    decision: HookDecision,
) -> bool {
    let resolved = state
        .hooks()
        .broker
        .resolve(webview.label(), &request_id, decision.clone());
    if resolved {
        if let Some(host_id) = crate::modules::pty::hosted_client::take_host_decision(&request_id) {
            crate::modules::pty::hosted_client::send_host_decision(&host_id, &decision);
        }
    }
    resolved
}


mod broker;
mod hosted;

pub use broker::{await_decision, Busy, Cancel, DecisionBroker, HookLimiter, Verdict};
pub use hosted::handle_hosted;

#[cfg(test)]
pub(crate) mod test_host;

#[cfg(test)]
#[path = "tests/agent_events.rs"]
mod tests;

//! Applies one event to an agent.

use tyller_control_protocol::hook::{AgentEvent, AgentName, HookKind};

use super::{
    accepted_notification, trim_oldest, Agent, AgentState, ModelEvent, Provenance, SignalKind,
    SubagentState, SubagentSummary, WaitingReason, MAX_SUBAGENTS,
};

/// Applies an event to its PTY's agent and reports whether it changed.
pub fn reduce_agent(current: &mut Option<Agent>, event: ModelEvent<'_>) -> bool {
    match event {
        ModelEvent::Hook(event) => apply_hook(current, event),
        ModelEvent::Signal {
            id,
            kind,
            agent,
            at,
        } => apply_signal(current, id, kind, agent, at),
        ModelEvent::Acknowledge { at } => {
            let Some(agent) = current else { return false };
            if !matches!(agent.state, AgentState::Done | AgentState::Error) {
                return false;
            }
            agent.set_state(AgentState::Idle, None, at);
            true
        }
        ModelEvent::Remove => current.take().is_some(),
    }
}

fn apply_signal(
    current: &mut Option<Agent>,
    id: u32,
    kind: SignalKind,
    name: Option<&str>,
    at: u64,
) -> bool {
    use AgentState as State;
    if kind == SignalKind::Started {
        if let Some(agent) = current
            .as_mut()
            .filter(|agent| agent.state != State::Exited)
        {
            if let Some(name) =
                name.filter(|name| !name.is_empty() && *name != "agent" && agent.agent == "agent")
            {
                agent.agent = name.into();
                return true;
            }
            return false;
        }
        let pane_id = current.as_ref().and_then(|agent| agent.pane_id);
        *current = Some(Agent::new(
            id,
            pane_id,
            name.unwrap_or("agent"),
            Provenance::Process,
            State::Starting,
            at,
        ));
        return true;
    }

    let Some(agent) = current
        .as_mut()
        .filter(|agent| agent.state != State::Exited)
    else {
        return false;
    };
    if kind == SignalKind::Exited {
        agent.quiet();
        agent.set_state(State::Exited, None, at);
        return true;
    }
    if agent.provenance == Provenance::Hook {
        return false;
    }
    if let SignalKind::Quiet(_) | SignalKind::Output = kind {
        let since = match kind {
            SignalKind::Quiet(since) => Some(since),
            _ => None,
        };
        let changed = agent.quiet_since != since;
        agent.quiet_since = since;
        agent.updated_at = at;
        return changed;
    }
    agent.provenance = Provenance::Osc;
    match kind {
        SignalKind::Working => agent.set_state(State::Working, None, at),
        SignalKind::Attention => {
            agent.set_state(State::NeedsInput, Some(WaitingReason::Attention), at)
        }
        SignalKind::Finished => {
            agent.quiet();
            agent.set_state(State::Done, None, at);
        }
        SignalKind::Started
        | SignalKind::Exited
        | SignalKind::Quiet(_)
        | SignalKind::Output => unreachable!(),
    }
    true
}

fn update_text(current: &mut Option<String>, incoming: &Option<String>) {
    if incoming.is_some() && current != incoming {
        current.clone_from(incoming);
    }
}

fn apply_hook(current: &mut Option<Agent>, event: &AgentEvent) -> bool {
    use AgentState as State;
    let facts = &event.facts;
    let at = event.at;
    let name = event.agent.as_str();
    let agent = match current {
        Some(agent) if agent.state != State::Exited => agent,
        entry => {
            let starts_run = matches!(
                facts.kind,
                HookKind::SessionStart
                    | HookKind::Prompt
                    | HookKind::PermissionRequest
                    | HookKind::Stop
                    | HookKind::StopFailure
            );
            if !(starts_run || entry.is_none() && facts.kind == HookKind::Notification) {
                return false;
            }
            entry.insert(Agent::new(
                event.pty_id,
                Some(event.pane_id),
                name,
                Provenance::Hook,
                State::Idle,
                at,
            ))
        }
    };
    agent.pane_id = Some(event.pane_id);
    if agent.agent != name {
        agent.agent = name.into();
    }
    agent.provenance = Provenance::Hook;
    if let (Some(previous), Some(next)) = (&agent.session_id, &facts.session_id) {
        if previous != next && !next.is_empty() {
            agent.last_message = None;
            agent.transcript_path = None;
            agent.cwd = None;
        }
    }
    update_text(&mut agent.session_id, &facts.session_id);
    update_text(&mut agent.transcript_path, &facts.transcript_path);
    update_text(&mut agent.cwd, &facts.cwd);
    agent.updated_at = at;

    match facts.kind {
        HookKind::SessionStart => {
            if facts.reason.as_deref() != Some("compact") {
                agent.quiet();
                agent.turn = 0;
                agent.last_prompt = None;
                agent.set_state(State::Idle, None, at);
            }
        }
        HookKind::Prompt => {
            agent.quiet();
            agent.turn += 1;
            update_text(&mut agent.last_prompt, &facts.message);
            agent.set_state(State::Working, None, at);
        }
        HookKind::ToolStart => {
            // CommandCode reports no prompt, so its first tool begins the work.
            let begins = agent.state.is_active() || event.agent == AgentName::CommandCode;
            if let Some(tool) = facts.tool.as_ref().filter(|_| begins) {
                agent.start_tool(tool, at);
            }
        }
        HookKind::ToolEnd => agent.end_tool(facts.tool.as_ref(), at),
        HookKind::PermissionRequest => {
            update_text(&mut agent.last_message, &facts.message);
            if let Some(info) = &facts.permission {
                agent.add_permission(info, at);
            }
            agent.set_state(State::NeedsApproval, Some(WaitingReason::Permission), at);
        }
        HookKind::PermissionResolved => {
            if let Some(info) = &facts.permission {
                agent.resolve_permission(info, at);
            }
        }
        HookKind::Notification => {
            update_text(&mut agent.last_message, &facts.message);
            if let Some(effect) =
                accepted_notification(facts.notification_type.as_deref(), agent.state)
            {
                agent.set_state(effect.state, Some(effect.reason), at);
            }
        }
        HookKind::Stop | HookKind::StopFailure => {
            agent.quiet();
            update_text(&mut agent.last_message, &facts.message);
            let (state, reason) = if facts.kind == HookKind::StopFailure {
                (State::Error, Some(WaitingReason::Error))
            } else if facts.reason.as_deref() == Some("aborted") {
                (State::Idle, None)
            } else {
                (State::Done, None)
            };
            agent.set_state(state, reason, at);
        }
        HookKind::Interrupt | HookKind::SessionEnd => {
            agent.quiet();
            agent.set_state(State::Idle, None, at);
        }
        HookKind::SubagentStart | HookKind::SubagentStop => {
            if let Some(subagent) = &facts.subagent {
                let previous = agent.subagents.get(&subagent.id);
                let mut summary = SubagentSummary {
                    id: subagent.id.clone(),
                    agent_type: subagent.agent_type.clone(),
                    state: SubagentState::Running,
                    started_at: at,
                    ended_at: None,
                    message: None,
                    order: previous.map_or(agent.event_order, |entry| entry.order),
                };
                if facts.kind == HookKind::SubagentStop {
                    summary.state = SubagentState::Done;
                    summary.started_at = previous.map_or(at, |entry| entry.started_at);
                    summary.ended_at = Some(at);
                    summary.message = facts
                        .message
                        .clone()
                        .or_else(|| previous.and_then(|entry| entry.message.clone()));
                }
                agent.event_order += 1;
                agent.subagents.insert(subagent.id.clone(), summary);
                trim_oldest(&mut agent.subagents, MAX_SUBAGENTS, |entry| {
                    (entry.started_at, entry.order)
                });
            }
        }
    }
    true
}

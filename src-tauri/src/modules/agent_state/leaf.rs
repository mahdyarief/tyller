use super::*;

/// Decides what a validated (current-run) hook update should do to the
/// leaf's `session:{agent,sessionId}` identity, kept separate from the
/// shell `session_id`.
///
/// Pure: the caller binds the authenticated hook to the live pane/
/// instance (current-run check in `hook`) and performs at most one write
/// through I's sole writer (`workspace_state` `set_leaf_session` —
/// requested from I; it does not exist in the Solid workspace model yet).
/// Quit retains the resumable identity; a confirmed `SessionEnd` clears
/// only a matching session. Duplicate hooks with the same id are `Noop`,
/// so a replay never rewrites. Nothing is launched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LeafSessionAction {
    Noop,
    Set { agent: String, session_id: String },
    Clear,
}

pub(crate) fn leaf_session_action(
    event: &AgentEvent,
    current: Option<&str>,
    session_ending: bool,
) -> LeafSessionAction {
    use tyller_control_protocol::hook::HookKind;
    let Some(session_id) = event.facts.session_id.as_deref() else {
        return LeafSessionAction::Noop;
    };
    if !agent_resume::valid_session_id(session_id) {
        return LeafSessionAction::Noop;
    }
    if matches!(event.facts.kind, HookKind::SessionEnd) {
        // Quit keeps the identity; a confirmed end clears only a match.
        return if !session_ending && current == Some(session_id) {
            LeafSessionAction::Clear
        } else {
            LeafSessionAction::Noop
        };
    }
    if current == Some(session_id) {
        LeafSessionAction::Noop // duplicate hook: never rewrite
    } else {
        LeafSessionAction::Set {
            agent: event.agent.as_str().to_string(),
            session_id: session_id.to_string(),
        }
    }
}

/// Records the leaf session through I's sole writer, once the hook is
/// bound to the live pane/instance. Until I lands `set_leaf_session` on
/// the workspace session, this is a no-op read of the current value:
/// resume must never fire from an unvalidated or stale id, so failing
/// closed (no write) is the correct interim behavior.
pub(super) fn record_leaf_session(app: &AppHandle, event: &AgentEvent, _instance: Option<&str>) {
    let current = current_leaf_session(app, event.pty_id);
    match leaf_session_action(event, current.as_deref(), session_ending_now(app)) {
        LeafSessionAction::Noop => {}
        LeafSessionAction::Clear => {
            app.state::<super::super::workspace_state::WorkspaceService>()
                .set_leaf_session(app, event.pty_id, None);
        }
        LeafSessionAction::Set { agent, session_id } => {
            app.state::<super::super::workspace_state::WorkspaceService>()
                .set_leaf_session(
                    app,
                    event.pty_id,
                    Some(tyller_state::workspace::AgentSessionRef { agent, session_id }),
                );
        }
    }
}

fn current_leaf_session(app: &AppHandle, pty_id: u32) -> Option<String> {
    app.state::<super::super::workspace_state::WorkspaceService>()
        .current_leaf_session(pty_id)
}

/// True while the app is quitting (retain resumable identity). Wired to
/// the quit seam in lib.rs (`RunEvent::Exit`); fails safe (false) until
/// that point so a confirmed `SessionEnd` may clear a matching session.
fn session_ending_now(_app: &AppHandle) -> bool {
    super::super::workspace_state::session_ending()
}

pub(crate) fn reset_focus(app: &AppHandle, label: &str) {
    if let Some(owner) = app.state::<AgentService>().lock().windows.get_mut(label) {
        owner.focus = None;
    }
}

pub(crate) fn move_terminal(app: &AppHandle, id: u32, label: &str) {
    let service = app.state::<AgentService>();
    let mut registry = service.lock();
    registry.notifications.get_or_insert_with(Default::default);
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    let notifications = notifications.as_ref().unwrap();
    let Some(origin) = windows
        .iter()
        .find(|(_, w)| w.agents.owns(id))
        .map(|(l, _)| l.clone())
    else {
        return;
    };
    if origin == label {
        return;
    }
    let mut source = windows.remove(&origin).unwrap();
    let target = windows.entry(label.into()).or_default();
    let (removed, added) = source.agents.move_to(id, &mut target.agents);
    let stream = app.state::<StateStream>();
    publish(&stream, &origin, &source, notifications, removed);
    publish(&stream, label, target, notifications, added);
    windows.insert(origin, source);
}

pub(crate) fn close_window(app: &AppHandle, label: &str) {
    let service = app.state::<AgentService>();
    let mut registry = service.lock();
    registry.notifications.get_or_insert_with(Default::default);
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    if label.starts_with("space-") {
        if let Some(source) = windows.remove(label) {
            let mut agents = source.agents;
            let main = windows.entry("main".into()).or_default();
            for id in agents.terminal_ids() {
                let (_, added) = agents.move_to(id, &mut main.agents);
                publish(
                    &app.state::<StateStream>(),
                    "main",
                    main,
                    notifications.as_ref().unwrap(),
                    added,
                );
            }
        }
    } else {
        windows.remove(label);
    }
    app.state::<StateStream>().forget_private_topics(label);
}

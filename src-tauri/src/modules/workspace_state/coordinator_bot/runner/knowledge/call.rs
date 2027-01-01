//! A memory tool call of the running turn.
use super::*;

pub(in super::super::super) fn dispatch(
    app: &AppHandle,
    identity: &grant::VerifiedConnection,
    key: &TurnKey,
    call: tyller_control_protocol::bot::Call,
) -> Result<Value, String> {
    // Match the runner's writer -> session -> grant order. Validation errors
    // inside an authorized call must not revoke the entire connection.
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .get(&key.space.id)
        .cloned()
        .ok_or(STALE)?;
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let writer = guard.as_mut().ok_or(STALE)?;
    if !writer.focus(&key.turn)
        || writer.blocked
        || !writer
            .active
            .as_ref()
            .is_some_and(|a| !a.stopped && a.key == *key)
    {
        return Err(STALE.into());
    }
    let mutated = !matches!(call.name.as_str(), "memory_read" | "memory_list");
    let result = grant::authorized(app, identity, Some(grant::ReadTool::Memory), |s, _| {
        if s.path != writer.workspace {
            return Err(STALE.into());
        }
        Ok(writer.tool(call))
    })?;
    let change = writer.change.clone();
    drop(guard);
    if result.is_ok() && mutated {
        app.notify(&key.space, &change);
    }
    result
}

use super::*;
use serde_json::Value;
use tyller_control_protocol::bot;

pub(in super::super) fn dispatch(
    app: &AppHandle,
    identity: &grant::VerifiedConnection,
    key: &TurnKey,
    call: bot::Call,
) -> Result<Value, String> {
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
        || writer.space != key.space
        || !writer
            .active
            .as_ref()
            .is_some_and(|a| !a.stopped && a.key == *key)
    {
        return Err(STALE.into());
    }
    // As for memory, lock writer -> workspace -> grant and revalidate before returning.
    grant::authorized(
        app,
        identity,
        Some(grant::ReadTool::History),
        |session, _| {
            if session.path != writer.workspace {
                return Err(STALE.into());
            }
            Ok(if call.name == bot::GUIDE {
                context::guide(&call.arguments)
            } else {
                writer.history(call.arguments)
            })
        },
    )?
}

// A previous answer can arrive after the current input was queued. Keep it
// visible, but never expose later queued inputs or this turn's live output.
#[derive(Default)]
pub(super) struct Window {
    routes: Arc<journal::chats::Routes>,
    before: u64,
    input: u64,
    continued: Option<String>,
}

impl Window {
    pub(super) fn at(job: &Job, revision: u64, routes: Arc<journal::chats::Routes>) -> Self {
        Self {
            routes,
            before: revision.saturating_add(1),
            input: job.seq,
            continued: job.continuing.then(|| job.key.turn.clone()),
        }
    }
}

impl Writer {
    /// Host-only export of the whole chat.
    pub(super) fn archive(&self, c: &Context) -> Result<(ChatReply, bool), String> {
        if !matches!(c.caller, Caller::Desktop(_)) {
            return Err(STALE.into());
        }
        let parent = self.workspace.parent().ok_or(BLOCKED)?;
        let path = journal::archive(&self.workspace, &self.space, parent)?;
        Ok((
            ChatReply::Archived {
                path: path.to_string_lossy().into_owned(),
            },
            false,
        ))
    }

    pub(super) fn history(&self, args: Value) -> Result<Value, String> {
        let window = &self.selection.history;
        if window.input
            <= self
                .selection
                .floor
                .max(self.context_floor)
                .max(self.memory.floor())
        {
            return Err(STALE.into());
        }
        let routes = &window.routes;
        journal::history::read(
            &self.workspace,
            &self.space,
            (
                self.selection.floor.max(self.memory.floor()),
                self.memory.floor(),
            ),
            window.before,
            |turn, record| {
                routes.turn(turn) == self.context_chat
                    && record.seq > self.context_floor
                    && !self.selection.before_clear(turn)
                    && !routes.cleared.contains(turn)
                    && !window
                        .continued
                        .as_ref()
                        .is_some_and(|id| routes.cleared.contains(id))
                    && self.memory.excluded() != Some(turn)
                    && (record.seq < window.input
                        || !matches!(record.item, ChatItem::User { .. })
                        || window.continued.as_deref() == Some(turn))
            },
            args,
        )
    }
}

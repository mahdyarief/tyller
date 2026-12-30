//! One typed next step at the end of a reply. The engine only names a task and
//! the request; the host binds them to the turn and the task's revision, and
//! checks all of it again before "Do it" becomes an ordinary message.
use super::*;
use crate::modules::workspace_state::task_list;
use serde::{Deserialize, Serialize};
use tyller_control_protocol::public::agents::forbidden;

pub(super) const MARKER: &str = "[[next-step]]";
/// The request key is this and the turn that made the offer, so a repeated
/// click or a replay is the same message.
pub(super) const PREFIX: &str = "next/";
/// The chat shows the whole request beside the button.
const MAX_REQUEST: usize = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    task: u32,
    request: String,
}

#[derive(Deserialize, Serialize)]
struct Action {
    space: String,
    activation: u64,
    generation: u64,
    turn: String,
    task: u32,
    revision: u64,
    request: String,
}

/// Lives in the receipt that closes the turn, so an interrupted reply has none.
#[derive(Deserialize, Serialize)]
struct Closing {
    next: Action,
}

/// The reply without its last line when that line is the offer. A marker
/// anywhere else, such as a quoted example, stays plain text.
pub(super) fn split(text: &str, partial: bool) -> (&str, Option<&str>) {
    let start = text.trim_end().rfind('\n').map_or(0, |i| i + 1);
    let line = text[start..].trim();
    let offer = line.strip_prefix(MARKER);
    let unfinished = partial && !line.is_empty() && MARKER.starts_with(line);
    if offer.is_none() && !unfinished {
        return (text, None);
    }
    (text[..start].trim_end(), offer)
}

impl Writer {
    fn task_revision(&self, id: u32) -> Option<u64> {
        let path =
            task_list::tasklist_path(&self.workspace, &self.space.id, &self.space.root).ok()?;
        Some(task_list::load(&path).ok()?.task(id)?.revision)
    }

    /// The receipt of a valid offer. Anything else leaves the prose alone.
    pub(super) fn next_step(&self, key: &TurnKey, offer: Option<&str>) -> Option<String> {
        let Offer { task, request } = serde_json::from_str(offer?).ok()?;
        let request = request.trim();
        if request.is_empty()
            || request.chars().count() > MAX_REQUEST
            || request.chars().any(forbidden)
            // A chat command is never a request for work.
            || request.starts_with('/')
            || ChatItem::check_message(request).is_err()
        {
            return None;
        }
        serde_json::to_string(&Closing {
            next: Action {
                space: key.space.id.clone(),
                activation: key.activation,
                generation: key.generation,
                turn: key.turn.clone(),
                task,
                revision: self.task_revision(task)?,
                request: request.into(),
            },
        })
        .ok()
    }

    /// Only the offer of the newest reply, unchanged, on an unchanged task.
    pub(super) fn check_next(&self, c: &Context, request: &str, text: &str) -> Result<(), String> {
        let turn = request.strip_prefix(PREFIX).ok_or(STALE)?;
        for record in self
            .journal
            .page_in(None, self.address())?
            .records
            .iter()
            .rev()
        {
            let own = record.turn.as_deref() == Some(turn);
            match &record.item {
                ChatItem::NewConversation => break,
                ChatItem::User { .. } if !own => break,
                ChatItem::EffectEnded {
                    receipt: Some(receipt),
                    success: true,
                    ..
                } if own && record.source == "bot" => {
                    let Closing { next } = serde_json::from_str(receipt).map_err(|_| STALE)?;
                    let current = next.space == c.space.id
                        && next.activation == c.activation
                        && next.generation == self.change.generation
                        && next.turn == turn
                        && next.request == text
                        && self.journal.routes()?.task(next.task) == self.address()
                        && self.task_revision(next.task) == Some(next.revision);
                    return if current { Ok(()) } else { Err(STALE.into()) };
                }
                _ => (),
            }
        }
        Err(STALE.into())
    }
}

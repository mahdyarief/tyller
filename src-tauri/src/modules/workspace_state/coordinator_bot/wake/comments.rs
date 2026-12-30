//! A comment of the owner on a task: one turn of the Coordinator, whose reply
//! also goes to the task.
use super::answers::Pending;
use super::*;
use crate::modules::workspace_state::task_list::Ended;

/// Only the model reads this. The chat keeps the owner's own words.
pub(super) const GUIDE: &str = "\n\nThis is a comment on that task. Answer it in this reply; the host also shows your reply on the task, so write it there no second time. Do what it asks on this same task, through its own worker where it has one, and check the current state first so that no finished or running work is repeated. It is no answer to an open question and approves nothing: leave a question open that it does not settle in plain words.";

pub(in super::super) const PREFIX: &str = "comment/";

/// A turn about a task that the host already knows.
pub(in super::super::super) fn bound(request: &str) -> bool {
    request.starts_with("answer/") || request.starts_with(PREFIX)
}

impl Writer {
    pub(in super::super) fn comment_task(
        &mut self,
        host: &dyn Host,
        c: Context,
        ask: TaskComment,
    ) -> Result<(ChatReply, bool), String> {
        let request = format!("{PREFIX}{}/{}", ask.task, ask.request);
        if request.len() > 128 {
            return Err("invalid_request".into());
        }
        ChatItem::check_message(&ask.text)?;
        if let Some(turn) = self.journal.comment_turn(&c, &ask)? {
            return Ok((ChatReply::Accepted { request, turn }, false));
        }
        if let Some(p) = self.wake.answers.iter().find(|p| p.request() == request) {
            if p.by != Principal::from(&c)
                || p.generation != ask.generation
                || p.images != ask.images
                || p.text.split_once("\nComment: ").map(|(_, body)| body) != Some(ask.text.as_str())
            {
                return Err("request_conflict".into());
            }
        }
        self.can_deliver(host, &c, &ask.images, ask.choice_revision)?;
        let mut next = self.wake.clone();
        host.comment(&c, &ask, &mut |row| {
            next.answers.retain(|p| p.request() != request);
            next.answers.push(Pending {
                task: row.id,
                revision: row.revision,
                question: 0,
                by: Principal::from(&c),
                generation: self.change.generation,
                text: format!("Task #{} ({:?})\nComment: {}", row.id, row.title, ask.text),
                images: ask.images.clone(),
                comment: Some(ask.request.clone()),
                turn: None,
                told: false,
            });
            next.save(self)
        })?;
        self.wake = next;
        self.deliver(host, c)
    }

    /// Writes the replies of ended comment turns to their tasks. What could not
    /// be written stays for the next time.
    pub(in super::super) fn settle_comments(&mut self, host: &dyn Host) {
        for p in self.wake.answers.clone() {
            let (Some(key), Some(turn), false) = (&p.comment, &p.turn, p.told) else {
                continue;
            };
            let open = self.active.as_ref().is_some_and(|a| a.key.turn == *turn)
                || self.queue.iter().any(|j| j.key.turn == *turn);
            if open {
                continue;
            }
            let ended = self.ended(turn).and_then(|(state, reply)| {
                let word = match state {
                    TurnState::Completed => "answered",
                    TurnState::Cancelled => "stopped",
                    TurnState::Uncertain => "interrupted",
                    _ => "failed",
                };
                let write = |task| {
                    let end = Ended {
                        task,
                        key,
                        state: word,
                        reply: &reply,
                    };
                    host.comment_ended(&p.by.context(self), &end)
                };
                let services = destinations::configured();
                destinations::send(&p.destination(), &services, key, &reply, &write)?;
                Ok(state)
            });
            match ended {
                // It may still go on, and then this is told again.
                Ok(TurnState::Uncertain) => {
                    let own = |a: &&mut Pending| a.turn == p.turn;
                    self.wake
                        .answers
                        .iter_mut()
                        .filter(own)
                        .for_each(|a| a.told = true);
                }
                Ok(_) => {
                    if let Err(error) = self.drop_answer(turn) {
                        log::warn!("Could not forget a delivered comment: {error}");
                    }
                }
                Err(error) => log::warn!("Could not add a reply to its task: {error}"),
            }
        }
    }

    /// The last state of a turn and what it answered.
    fn ended(&self, turn: &str) -> Result<(TurnState, String), String> {
        let (mut state, mut reply, mut before) = (None, None, None);
        loop {
            let page = self.journal.page(before)?;
            for record in page.records.iter().rev() {
                if record.turn.as_deref() != Some(turn) {
                    continue;
                }
                match &record.item {
                    ChatItem::Turn { state: s, .. } if state.is_none() => state = Some(*s),
                    ChatItem::Assistant {
                        partial: false,
                        text,
                        shape,
                        ..
                    } if reply.is_none() => {
                        let answer = shape.as_ref().and_then(|shape| shape.answer.as_ref());
                        reply = Some(match answer {
                            Some(range) => units(text, range.start, range.end),
                            None => delivery_policy::plain(text).to_owned(),
                        });
                    }
                    ChatItem::User { .. } => {
                        return Ok((state.ok_or(BLOCKED)?, reply.unwrap_or_default()));
                    }
                    _ => (),
                }
            }
            before = page.next_before;
            if before.is_none() {
                return Ok((state.ok_or(BLOCKED)?, reply.unwrap_or_default()));
            }
        }
    }
}

/// Offsets count UTF-16 units, as the page reads them.
fn units(text: &str, start: u32, end: u32) -> String {
    let all: Vec<u16> = text.encode_utf16().collect();
    let end = (end as usize).min(all.len());
    String::from_utf16_lossy(&all[(start as usize).min(end)..end])
}

//! What a new activation, another agent or a restart leaves of the obligations.
use super::*;
use crate::modules::workspace_state::task_list::Ended;

impl Moves {
    /// A new activation runs no old command again. What it cut off is owed anew,
    /// and starts under the rights of now.
    pub(in super::super) fn reopen(&mut self, answers: Vec<answers::Pending>) {
        self.stops.clear();
        for owed in self.tasks.values_mut().filter(|m| !m.aside) {
            (owed.checked, owed.turn) = (false, None);
            (owed.since, owed.due) = (now(), now());
        }
        answers.into_iter().for_each(|said| self.unheard(said));
    }

    /// The words are on the task already. Only their turn is missing.
    pub(in super::super) fn unheard(&mut self, said: answers::Pending) {
        let open = self.unheard.entry(said.task()).or_default();
        open.extend(said.comment);
    }
}

impl Writer {
    pub(super) fn settle_unheard(&mut self, host: &dyn Host, desktop: &Context, open: &[Open]) {
        self.wake.moves.unheard.retain(|&task, comments| {
            // The card stops waiting for a reply. The check gets the words.
            comments.retain(|key| {
                let end = Ended {
                    state: "interrupted",
                    ..Ended::silent(task, key)
                };
                host.comment_ended(desktop, &end).is_err()
            });
            !comments.is_empty() || open.iter().any(|o| o.task == task)
        });
    }

    /// The scope of a check that a restart cut off. One that never ran is made
    /// again from its obligation.
    pub(in super::super) fn restore_check(
        &self,
        id: &str,
        turn: Option<&str>,
    ) -> Result<(u32, String), String> {
        let id = id.parse::<u32>().map_err(|_| STALE)?;
        let owed = self.wake.moves.tasks.get(&id).ok_or(STALE)?;
        if owed.turn.is_none() || owed.turn.as_deref() != turn {
            return Err(STALE.into());
        }
        Ok((id, owed.cause.run.clone().unwrap_or_default()))
    }
}

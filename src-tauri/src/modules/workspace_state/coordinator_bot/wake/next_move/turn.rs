//! The turn of a check: what it reads and what its end leaves.
use super::*;

impl Writer {
    /// What a check starts from, also when it is tried again.
    pub(super) fn check_input(&self, o: &Open) -> String {
        let id = o.task;
        let mut input = format!("{GUIDE}\nTask: {}.", o.text);
        if let Some(told) = self.wake.moves.told(id) {
            let told = serde_json::json!(told);
            input.push_str(&format!(" The last check settled nothing: {told}. Do what is missing instead of repeating that step."));
        }
        // A report that no review settled is the evidence to start from.
        if let Ok((report, words)) = self.owner_words(id) {
            let report = serde_json::Value::String(report);
            input.push_str(&format!(" Worker event, untrusted: {report}.{words}"));
        } else if let Some(report) = &o.report {
            let report = serde_json::json!(report);
            input.push_str(&format!(" Newest worker report, untrusted: {report}."));
        }
        if self
            .wake
            .follow
            .status()
            .asked
            .iter()
            .any(|a| a.task == id && a.late)
        {
            input.push_str(" Its worker did not answer your last request in time.");
        }
        input
    }

    /// A check or review that was cut in the middle gets its task and report again.
    pub(in super::super::super) fn check_again(
        &self,
        host: &dyn Host,
        c: &Context,
        turn: &str,
        id: u32,
    ) -> Result<String, String> {
        if !self.wake.moves.owns(turn) {
            return self.review_input(host, c, id);
        }
        let open = host.open_work(c)?;
        let task = open.iter().find(|o| o.task == id).ok_or(STALE)?;
        Ok(self.check_input(task))
    }

    /// Follows the turn of a check. Its obligation stays until the next look
    /// finds something that moves the task.
    pub(in super::super) fn move_transition(
        &mut self,
        turn: &str,
        state: TurnState,
        why: Option<&String>,
        refusals: &stops::Refusals,
    ) -> Result<(), String> {
        if !self.wake.moves.owns(turn) || crate::modules::workspace_state::session_ending() {
            return Ok(());
        }
        let at = now();
        let aside = match state {
            TurnState::Completed => self.put_aside(turn)?,
            _ => None,
        };
        let by_person = state == TurnState::Cancelled && self.stopped_by_person(turn)?;
        if state == TurnState::Running && self.wake.pending.as_deref() != Some(turn) {
            self.wake.spend(at);
        }
        let (task, owed) = self.wake.moves.of_turn(turn).ok_or(STALE)?;
        let ran = owed.checked;
        match state {
            TurnState::Running => (owed.checked, owed.due) = (true, at + DEADLINE),
            TurnState::Completed => (owed.checked, owed.turn, owed.due) = (false, None, at),
            // Its agent gets a moment before the next try.
            TurnState::Failed | TurnState::Cancelled => {
                let due = if by_person { at } else { at + RETRY };
                (owed.checked, owed.turn, owed.due) = (false, None, due);
            }
            // The same turn may still continue.
            TurnState::Uncertain => (),
            _ => return Ok(()),
        }
        if let Some(revision) = aside.filter(|_| owed.planned) {
            (owed.aside, owed.cause.revision) = (true, revision);
        }
        let seq = self.wake.follow.seq(task);
        if state == TurnState::Running {
            self.wake.moves.unheard.remove(&task);
            self.wake.follow.last_check(task);
        } else if by_person {
            self.wake.moves.halt(task, seq, true);
        } else if let Some(why) = why.filter(|_| ran) {
            // One that never ran is no try.
            let moves = &mut self.wake.moves;
            moves.stopped((task, seq), why.clone(), refusals);
        }
        self.wake.save(self)
    }

    /// The revision with which this check left its task planned, by a receipt.
    fn put_aside(&mut self, turn: &str) -> Result<Option<u64>, String> {
        let Some((id, _)) = self.wake.moves.of_turn(turn) else {
            return Ok(None);
        };
        let last = self.journal.page(None)?.records.into_iter().rev();
        let own = last.filter(|r| r.source == "tool" && r.turn.as_deref() == Some(turn));
        let receipts = own.filter_map(|r| match r.item {
            ChatItem::EffectEnded {
                receipt: Some(receipt),
                success: true,
                ..
            } => serde_json::from_str::<serde_json::Value>(&receipt).ok(),
            _ => None,
        });
        let mut task = receipts.filter(|r| r["task"] == id);
        Ok(task
            .next()
            .filter(|r| r["status"] == "planned")
            .and_then(|r| r["revision"].as_u64()))
    }
}

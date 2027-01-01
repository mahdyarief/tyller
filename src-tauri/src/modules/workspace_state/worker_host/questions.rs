//! Directed questions live only for the current run. Legacy reports keep their
//! original implicit reply behavior.
use super::*;

impl Live {
    pub(super) fn ask(&mut self, args: &Value, bound: bool) {
        if !["recipient", "choices", "suggestedIndex"]
            .iter()
            .any(|key| args.get(key).is_some())
        {
            return;
        }
        self.inbox.pending = Some(mailbox::Question {
            coordinator: bound && args["recipient"] == "coordinator",
            choices: args["choices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            suggested_index: args["suggestedIndex"]
                .as_u64()
                .and_then(|n| n.try_into().ok()),
        });
    }

    pub(super) fn escalate_question(&mut self) {
        if let Some(question) = &mut self.inbox.pending {
            question.coordinator = false;
        }
    }

    pub(super) fn to_coordinator(&self, bound: bool) -> bool {
        bound && self.inbox.pending.as_ref().is_some_and(|q| q.coordinator)
    }

    /// The revision that the panel shows for its open question.
    pub(super) fn question_revision(&self) -> u64 {
        if self.inbox.pending.is_some() && !self.manual && !self.complete {
            return self.task_revision.into();
        }
        self.revision
    }

    pub(super) fn show_question(&self, row: &mut Value, bound: bool) {
        let Some(q) = &self.inbox.pending else { return };
        if self.manual || self.complete {
            return;
        }
        row["questionRevision"] = json!(self.task_revision);
        row["recipient"] = json!(if self.to_coordinator(bound) {
            "coordinator"
        } else {
            "person"
        });
        if !q.choices.is_empty() {
            row["choices"] = json!(q.choices);
        }
        if let Some(i) = q.suggested_index {
            row["suggestedIndex"] = json!(i);
        }
    }

    fn has_message(&self, run_id: &str, request: &str) -> bool {
        let known = self.inbox.list(run_id).unwrap_or_default();
        known
            .iter()
            .any(|m| m.sender == "user" && m.request_id == request)
    }

    pub(super) fn deliver_message(
        &mut self,
        sender: &str,
        run_id: &str,
        request: &str,
        message: &str,
        file: (Option<&str>, Option<&str>),
        revision: Option<u32>,
    ) -> Result<bool, String> {
        if self.manual || self.complete || self.hidden {
            return Err("stale_context".into());
        }
        if let Some(q) = &self.inbox.pending {
            if revision != Some(self.task_revision) || (sender == "coordinator" && !q.coordinator) {
                return Err("stale_context".into());
            }
        } else if revision.is_some() {
            return Err("stale_context".into());
        }
        self.inbox
            .deliver(sender, run_id, request, message, file, revision)
            .map_err(failure)?;
        Ok(self.answered())
    }
}

impl Workers {
    /// Gives a working worker the owner's message. The chat Coordinator that
    /// started it reads the same words when it reviews the report.
    pub(super) fn tell(
        &mut self,
        run_id: &str,
        request: &str,
        message: &str,
        file: (Option<&str>, Option<&str>),
        revision: Option<u32>,
    ) -> Result<bool, String> {
        let run = self.live.get_mut(run_id).ok_or("stale_context")?;
        // It reads no inbox now, so the message would wait forever.
        if run.has_reported() {
            return Err("stale_context".into());
        }
        let repeated = run.has_message(run_id, request);
        let answered = run.deliver_message("user", run_id, request, message, file, revision)?;
        self.tasklists.told(run_id, run, clock());
        let board = self.bots.get_mut(&run.space);
        if let Some(b) = board.filter(|b| !repeated && Some(&b.owner) == run.coordinator.as_ref()) {
            b.events.push(
                run_id,
                self.tasklists.run_task(&run.space, run_id),
                format!("{}{message}", super::super::coordinator_bot::OWNER),
            );
        }
        Ok(answered)
    }
}

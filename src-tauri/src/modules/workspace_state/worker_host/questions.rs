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

    pub(super) fn deliver_message(
        &mut self,
        sender: &str,
        run_id: &str,
        request: &str,
        message: &str,
        file: (Option<&str>, Option<&str>),
        revision: Option<u32>,
    ) -> Result<bool, String> {
        if self.manual || self.complete || self.hidden || self.is_freebuff() {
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

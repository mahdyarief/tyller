//! Which worker reports still wait for a decision, and what closes them.
use super::*;

fn runs(book: &delegation::Book, id: u32) -> usize {
    book.runs.values().filter(|(task, _)| *task == id).count()
}

/// The reports that ask for a decision. Progress does not.
pub(in super::super) fn reviewable(summary: &str) -> bool {
    !summary.starts_with(OWNER)
        && matches!(
            summary.split(" · ").nth(1),
            Some("done" | "failed" | "question" | "exited")
        )
}

impl Review {
    /// A question for the person was recorded, the task closed or the worker was told
    /// what to do next. Prose and a proposal that still waits are not enough.
    fn settle(&mut self, id: u32, record: &ChatRecord) {
        let ChatItem::EffectEnded {
            operation,
            receipt: Some(receipt),
            success: true,
        } = &record.item
        else {
            return;
        };
        if !self.pending || record.source != "tool" || record.seq <= self.seq {
            return;
        }
        let Ok(receipt) = serde_json::from_str::<serde_json::Value>(receipt) else {
            return;
        };
        match operation.split(' ').next() {
            Some("task_update" | "ask_owner") if receipt["task"] == id => {
                let closed = matches!(receipt["status"].as_str(), Some("done" | "canceled"));
                self.pending = !closed && !receipt["question"].is_string();
            }
            Some("task_send")
                if receipt["status"] == "delivered" && receipt["runId"] == *self.run =>
            {
                self.pending = false;
                self.since = record.seq;
            }
            _ => (),
        }
    }
}

impl Writer {
    /// Closes the reports that a tool receipt or a newly started worker answers.
    pub(super) fn settle(&mut self) -> Result<(), String> {
        if !self.wake.follow.tasks.values().any(|r| r.pending) {
            return Ok(());
        }
        let book = delegation::load(&self.workspace, &self.space, self.change.activation_epoch)?;
        let records = self.since(self.wake.follow.checked)?;
        let follow = &mut self.wake.follow;
        for record in &records {
            follow.checked = follow.checked.max(record.seq);
            for (&id, r) in follow.tasks.iter_mut().filter(|(_, r)| r.asked == 0) {
                r.settle(id, record);
            }
        }
        for (&id, r) in &mut follow.tasks {
            if r.asked > 0 {
                r.runs = Some(runs(&book, id));
            } else if r.runs.is_some_and(|before| runs(&book, id) > before) {
                r.pending = false;
            }
        }
        Ok(())
    }

    pub(super) fn since(&self, cursor: u64) -> Result<Vec<ChatRecord>, String> {
        let mut before = None;
        let mut records = vec![];
        loop {
            let page = self.journal.page(before)?;
            records.extend(
                page.records
                    .into_iter()
                    .rev()
                    .take_while(|r| r.seq > cursor),
            );
            before = page.next_before.filter(|seq| *seq > cursor + 1);
            if before.is_none() {
                records.reverse();
                return Ok(records);
            }
        }
    }

    /// Records new worker reports and closes the answered ones, in both modes
    /// and also while automatic turns are paused. Starts nothing.
    pub(in super::super) fn observe(
        &mut self,
        host: &dyn Host,
    ) -> Result<delegation::Book, String> {
        // A turn that ended during an approval never reached its transition.
        self.wake.follow.active = None;
        let book = delegation::load(&self.workspace, &self.space, self.change.activation_epoch)?;
        if book.runs.is_empty() {
            return Ok(book);
        }
        let grouped = self.wake.owner.is_some();
        let mut cursor = self.wake.follow.cursor;
        if grouped {
            // Older versions did not move the review cursor in this mode.
            cursor = cursor.max(self.wake.cursor);
        }
        self.wake.follow.cursor = cursor;
        let mut found = false;
        for record in self.since(cursor)? {
            self.wake.follow.cursor = record.seq;
            if record.source != "worker" || record.turn.is_some() {
                continue;
            }
            let ChatItem::Worker { run, summary, task } = record.item else {
                continue;
            };
            let Some(&(id, _)) = book.runs.get(&run) else {
                continue;
            };
            // The admission and the journal must agree on BOTH identities.
            if task.as_deref().and_then(|v| v.parse::<u32>().ok()) != Some(id)
                || !reviewable(&summary)
            {
                continue;
            }
            let digest =
                crate::modules::workspace_state::worker_request::fingerprint((&run, &summary))?;
            let r = self.wake.follow.tasks.entry(id).or_default();
            let answered = r.since > 0 && record.seq > r.since;
            if r.stopped
                || book.stopped.contains(&id)
                || (record.seq <= r.seq && r.asked == 0)
                || (r.run == run && !answered && (r.terminal || r.last == digest))
            {
                continue;
            }
            r.last = digest;
            r.terminal = !matches!(summary.split(" · ").nth(1), Some("question"));
            r.reopen(record.seq);
            r.report = record.seq;
            if r.asked == 0 {
                r.by = None;
            }
            r.run = run;
            r.since = 0;
            r.runs = Some(runs(&book, id));
            r.grouped = grouped;
            self.wake.follow.checked = self.wake.follow.checked.min(record.seq);
            found = true;
        }
        let open = self.wake.follow.tasks.values().filter(|r| r.pending);
        let open = open.count();
        self.settle()?;
        // The person can close a task without the Coordinator.
        if open > 0 {
            if let Ok(work) = host.work(&Principal::Desktop(String::new()).context(self)) {
                for (&id, r) in &mut self.wake.follow.tasks {
                    r.pending &= work.tasks.iter().any(|t| t["id"] == id);
                }
            }
        }
        let left = self.wake.follow.tasks.values().filter(|r| r.pending);
        if found || left.count() != open {
            self.wake.save(self)?;
        }
        Ok(book)
    }
}

//! Which worker reports still wait for a decision, and what closes them.
use super::*;
use crate::modules::workspace_state::task_list::{LOST_EVENT, LOST_NOTE};

pub(super) fn runs(book: &delegation::Book, id: u32) -> usize {
    book.runs.values().filter(|(task, _)| *task == id).count()
}

/// The reports that ask for a decision. Progress does not.
pub(in super::super) fn reviewable(summary: &str) -> bool {
    !summary.starts_with(OWNER)
        && matches!(
            summary.split(" · ").nth(1),
            Some("done" | "failed" | "question" | "exited" | "idle")
        )
}

/// The host lost this worker in a restart. Its task is open again, also after a
/// review of the same worker.
fn lost(summary: &str) -> bool {
    let mut parts = summary.split(" · ").skip(1);
    parts.next() == Some("exited") && parts.next().is_some_and(|s| s.starts_with(LOST_EVENT))
}

/// How far a task with phases is, 0 for one without.
fn step(task: &serde_json::Value) -> u8 {
    match task["phase"].as_str() {
        _ if task["kind"].is_null() => 0,
        Some("plan") => 1,
        Some("execute") => 2,
        Some("review") => 3,
        Some("test") => 4,
        _ => 5,
    }
}

impl Review {
    /// A question for the person was recorded, the task closed or the worker was told
    /// what to do next. Prose and a proposal that still waits are not enough.
    /// True for a request that this worker still has to answer.
    fn settle(&mut self, id: u32, record: &ChatRecord) -> bool {
        let ChatItem::EffectEnded {
            operation,
            receipt: Some(receipt),
            success: true,
        } = &record.item
        else {
            return false;
        };
        if !self.pending || record.source != "tool" || record.seq <= self.seq {
            return false;
        }
        let Ok(receipt) = serde_json::from_str::<serde_json::Value>(receipt) else {
            return false;
        };
        match operation.split(' ').next() {
            Some("task_update" | "ask_owner") if receipt["task"] == id => {
                let closed = matches!(receipt["status"].as_str(), Some("done" | "canceled"));
                // It waits for something outside, and the owner is reminded of it.
                let waits = receipt["remindAt"].as_u64().is_some_and(|at| at > 0);
                self.pending = !closed && !waits && !receipt["question"].is_string();
            }
            Some("task_send")
                if receipt["status"] == "delivered" && receipt["runId"] == *self.run =>
            {
                self.pending = false;
                self.since = record.seq;
                return true;
            }
            _ => (),
        }
        false
    }
}

impl Writer {
    /// Lost work that no review runs for or will start for by itself.
    pub(in super::super) fn unattended(&self, host: &dyn Host) -> Vec<u32> {
        if self.active.is_some() || !self.queue.is_empty() {
            return vec![];
        }
        let desktop = Principal::Desktop(scheduler::window(&self.space)).context(self);
        let Ok(work) = host.work(&desktop) else {
            return vec![];
        };
        let next = self.wake.follow.ready();
        let runs = self.wake.paused.is_none() || self.wake.waits_for_room();
        let owed = |id| self.wake.moves.owes(id);
        let coming = |id| runs && (owed(id) || next.iter().any(|(task, _)| *task == id));
        let lost = |t: &&serde_json::Value| {
            t["note"] == LOST_NOTE && t["status"] == "waiting" && t["next"] == "coordinator"
        };
        // Whoever goes on with the task leads its parts again, so it alone asks.
        let led = |t: &serde_json::Value| {
            let open = |p: &serde_json::Value| {
                p["id"] == t["parentTask"]
                    && !matches!(p["status"].as_str(), Some("done" | "canceled"))
            };
            t["byWorker"] == true && work.tasks.iter().any(open)
        };
        let ids = work.tasks.iter().filter(lost).filter(|t| !led(t));
        ids.filter_map(|t| u32::try_from(t["id"].as_u64()?).ok())
            .filter(|id| !coming(*id))
            .collect()
    }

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
            let mut asked = vec![];
            for (&id, r) in follow.tasks.iter_mut().filter(|(_, r)| r.asked == 0) {
                if r.settle(id, record) {
                    asked.push(id);
                }
            }
            for id in asked {
                follow.ask(id, runs(&book, id), record);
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

    pub(in super::super) fn since(&self, cursor: u64) -> Result<Vec<ChatRecord>, String> {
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
        let mut found = self.wake.follow.take_back();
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
            if task.as_deref().and_then(|v| v.parse::<u32>().ok()) != Some(id) {
                continue;
            }
            let follow = &mut self.wake.follow;
            found |= follow.hear(id, &run, &summary, record.seq, record.timestamp_ms);
            if !reviewable(&summary) {
                continue;
            }
            let digest =
                crate::modules::workspace_state::worker_request::fingerprint((&run, &summary))?;
            let r = self.wake.follow.tasks.entry(id).or_default();
            let answered = r.since > 0 && record.seq > r.since;
            if r.stopped
                || book.stopped.contains(&id)
                || (record.seq <= r.seq && r.asked == 0)
                || (r.run == run
                    && !answered
                    && !lost(&summary)
                    && (r.terminal || r.last == digest))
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
        found |= self.wake.follow.check_asks(&book);
        // The person can close a task without the Coordinator.
        if open > 0 || !self.wake.follow.asks.is_empty() {
            if let Ok(work) = host.work(&Principal::Desktop(String::new()).context(self)) {
                let listed = |id: u32| work.tasks.iter().any(|t| t["id"] == id);
                for (&id, r) in &mut self.wake.follow.tasks {
                    r.pending &= listed(id);
                    let row = work.tasks.iter().find(|t| t["id"] == id);
                    let step = row.map_or(0, step);
                    if step > r.step {
                        (r.step, r.count) = (step, 0);
                        found = true;
                    }
                }
                let asks = self.wake.follow.asks.len();
                self.wake.follow.asks.retain(|&id, _| listed(id));
                found |= self.wake.follow.asks.len() != asks;
            }
        }
        let left = self.wake.follow.tasks.values().filter(|r| r.pending);
        if found || left.count() != open {
            self.wake.save(self)?;
        }
        Ok(book)
    }
}

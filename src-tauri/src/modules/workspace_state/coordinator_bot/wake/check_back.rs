//! A task can wait for something that no part of Tyller will report. After three
//! days without a change somebody looks again: the Coordinator where it set the
//! wait, through `next_move`, else the owner by one hint, which costs no turn.
use super::*;
use crate::modules::workspace_state::task_list::one_line;
use serde_json::Value;
use std::collections::BTreeMap;

const AFTER: u64 = 3 * 86400;
const NOTE_CHARS: usize = 110;

/// The tasks that wait like this, with the revision that began the wait.
pub(super) type Waits = BTreeMap<u32, u64>;

impl State {
    fn reason(&self, id: u32, task: &Value) -> String {
        let pulls = self.pulls.status().into_iter();
        if let Some(pull) = pulls.into_iter().find(|p| p.task == id && p.open()) {
            return format!(
                "No change for 3 days. Refresh pull request #{} to see where it stands",
                pull.number
            );
        }
        match one_line(task["note"].as_str().unwrap_or_default(), NOTE_CHARS) {
            note if note.is_empty() => "No change for 3 days. Check what it waits for".into(),
            note => format!("No change for 3 days: {note}"),
        }
    }

    /// Starts and ends the hints for the open tasks. Returns whether one changed.
    pub(super) fn check_back(&mut self, tasks: &[Value], at: u64) -> bool {
        let wakes = self.wakes();
        let mut waits = Waits::new();
        for task in tasks {
            let id = task["id"].as_u64().and_then(|id| u32::try_from(id).ok());
            let (Some(id), Some(revision)) = (id, task["revision"].as_u64()) else {
                continue;
            };
            let known = self.waits.get(&id) == Some(&revision);
            // Tyller sets waiting for a report, and that has its own review. A
            // row that was cut to fit no longer says who set it.
            let alone = matches!(task["setBy"].as_str(), Some("agent" | "person"))
                || (known && task["cut"] == true);
            if !alone
                || task["status"] != "waiting"
                || task["next"] != "coordinator"
                || !task["snoozedHours"].is_null()
                || wakes.contains(&id.into())
                || self.reminders.asked(id)
            {
                continue;
            }
            if !known {
                let since = task["updatedAt"].as_u64().unwrap_or_default() / 1000;
                // An old wait that is new here, or a clock that was set back,
                // starts now. An update must not tell a whole list at once.
                let counted = since <= at && since + AFTER > at;
                let start = if counted { since } else { at };
                self.reminders.check_back(id, revision, start + AFTER);
            }
            self.reminders.explain(id, self.reason(id, task));
            waits.insert(id, revision);
        }
        for id in self.waits.keys().filter(|id| !waits.contains_key(id)) {
            self.reminders.drop_check(*id);
        }
        let changed = waits != self.waits;
        self.waits = waits;
        changed
    }
}

impl Writer {
    /// Looks at the waiting tasks whenever something in the Space changed.
    pub(super) fn watch_waits(&mut self, host: &dyn Host, at: u64) -> Result<bool, String> {
        let desktop = Principal::Desktop(scheduler::window(&self.space)).context(self);
        let Ok(work) = host.work(&desktop) else {
            return Ok(false);
        };
        let mut next = self.wake.clone();
        if !next.check_back(&work.tasks, at) {
            return Ok(false);
        }
        next.save(self)?;
        self.wake = next;
        Ok(true)
    }
}

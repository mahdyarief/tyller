//! A task can wait for something that no part of Tyller will report. Each such wait
//! has a due check: the time the Coordinator named, else three days without a
//! change. The Coordinator then looks again through `next_move`. A task that only
//! the owner keeps gives the owner one hint instead, which costs no turn.
//! A reminder that somebody asked for is another thing and changes nothing here.
use super::*;
use crate::modules::workspace_state::task_list::one_line;
use crate::modules::workspace_state::worker_host::next_move::{Next, Open, AFTER};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const NOTE_CHARS: usize = 110;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Check {
    /// The task as it was when the wait began.
    pub revision: u64,
    pub due: u64,
    /// What the Coordinator will look for, or the hint for the owner.
    pub reason: String,
    /// The Coordinator named the time. An edit of the task does not move it.
    #[serde(default)]
    pub named: bool,
    /// The Coordinator looks. Otherwise the owner gets the hint.
    #[serde(default)]
    pub quiet: bool,
    pub told: Option<u64>,
    /// The owner put the hint away.
    #[serde(default)]
    pub seen: bool,
}

/// The waits by task. A told one stays, so the same wait is not told again.
pub(super) type Checks = BTreeMap<u32, Check>;

impl State {
    fn reason(&self, id: u32, note: &str) -> String {
        let pulls = self.pulls.status().into_iter();
        if let Some(pull) = pulls.into_iter().find(|p| p.task == id && p.open()) {
            return format!(
                "No change for 3 days. Refresh pull request #{} to see where it stands",
                pull.number
            );
        }
        match one_line(note, NOTE_CHARS) {
            note if note.is_empty() => "No change for 3 days. Check what it waits for".into(),
            note => format!("No change for 3 days: {note}"),
        }
    }

    /// Starts and ends the checks for the open tasks. Returns whether one changed.
    /// `open` has the full records. A row that was cut to fit lost what this needs.
    pub(super) fn check_back(&mut self, tasks: &[Value], open: &[Open], at: u64) -> bool {
        let before = self.reminders.checks.clone();
        let answers = self.answers_due();
        let mut waiting = BTreeSet::new();
        for task in tasks {
            let id = task["id"].as_u64().and_then(|id| u32::try_from(id).ok());
            let (Some(id), Some(revision)) = (id, task["revision"].as_u64()) else {
                continue;
            };
            let full = open.iter().find(|o| o.task == id);
            let old = before.get(&id);
            let known = old.is_some_and(|c| c.revision == revision);
            let named = old.is_some_and(|c| c.named && c.told.is_none());
            let since = match full {
                Some(o) if o.snoozed.is_some() || o.next == Next::Nobody => o.outside,
                Some(_) => None,
                None => waits(task, known),
            };
            let Some(since) = since.filter(|_| task["next"] == "coordinator") else {
                continue;
            };
            if answers.contains(&id.into()) && !named {
                continue;
            }
            waiting.insert(id);
            let quiet = full.map_or(task["setBy"] == "agent", |o| self.takes(o));
            let cut = full.is_none() && task["cut"] == true;
            // An old wait that is new here, or a clock that was set back,
            // starts now. An update must not tell a whole list at once.
            let counted = since <= at && since + AFTER > at;
            let start = if counted { since } else { at };
            let checks = &mut self.reminders.checks;
            if !known && !named {
                checks.remove(&id);
            }
            let check = checks.entry(id).or_insert_with(|| Check {
                revision,
                due: start + AFTER,
                reason: String::new(),
                named: false,
                quiet,
                told: None,
                seen: false,
            });
            check.revision = revision;
            if !cut {
                check.quiet = quiet;
            }
            // Snoozed until later than its check, so nobody looks before that.
            let snoozed = full.and_then(|o| o.snoozed).unwrap_or_default();
            if check.told.is_none() {
                check.due = check.due.max(snoozed);
            }
        }
        self.reminders.checks.retain(|id, _| waiting.contains(id));
        before != self.reminders.checks
    }

    /// Marks the checks that are due and returns the lines for the owner. Those of
    /// the Coordinator have none: `next_move` starts its turn or asks a question.
    pub(super) fn tell_checks(
        &mut self,
        tasks: &[Value],
        open: &[Open],
        at: u64,
    ) -> Vec<(u32, String)> {
        let mut lines = vec![];
        let due = |c: &Check| c.told.is_none() && c.due <= at;
        let checks = self.reminders.checks.iter();
        let ids: Vec<u32> = checks.filter(|(_, c)| due(c)).map(|(id, _)| *id).collect();
        for id in ids {
            let full = open.iter().find(|o| o.task == id).map(|o| &o.text["note"]);
            let row = tasks.iter().find(|t| t["id"] == id).map(|t| &t["note"]);
            let note = full.or(row).and_then(Value::as_str).unwrap_or_default();
            let reason = self.reason(id, note);
            let Some(check) = self.reminders.checks.get_mut(&id) else {
                continue;
            };
            check.told = Some(at);
            if !check.quiet {
                lines.push((id, format!("Reminder · Task #{id} · {reason}")));
                check.reason = reason;
            }
        }
        lines
    }
}

/// Since when a listed row waits like this, without its full record. Tyller sets
/// waiting for a report, and that has its own review.
fn waits(task: &Value, known: bool) -> Option<u64> {
    let set = matches!(task["setBy"].as_str(), Some("agent" | "person"));
    let alone = set || (known && task["cut"] == true);
    (alone && task["status"] == "waiting" && task["snoozedHours"].is_null())
        .then(|| task["updatedAt"].as_u64().unwrap_or_default() / 1000)
}

impl Writer {
    /// Looks at the waiting tasks whenever something in the Space changed.
    pub(super) fn watch_waits(&mut self, host: &dyn Host, at: u64) -> Result<bool, String> {
        let desktop = Principal::Desktop(scheduler::window(&self.space)).context(self);
        let Ok(work) = host.work(&desktop) else {
            return Ok(false);
        };
        let open = host.open_work(&desktop).unwrap_or_default();
        let mut next = self.wake.clone();
        if !next.check_back(&work.tasks, &open, at) {
            return Ok(false);
        }
        next.save(self)?;
        self.wake = next;
        Ok(true)
    }
}

//! What still has to happen on a task before the Coordinator may close it.
//! The owner may always close it.
use super::*;
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Hold {
    pub task: u32,
    pub kind: HoldKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum HoldKind {
    Ask,
    Reminder,
    Pull(u32),
}

impl HoldKind {
    pub(in super::super) fn reason(&self) -> String {
        let text = match self {
            Self::Ask => "the worker has not answered your last request".to_owned(),
            Self::Reminder => {
                "a reminder is still set, send remindIn 0 with done if it is no longer needed"
                    .to_owned()
            }
            Self::Pull(number) => format!(
                "pull request #{number} was open when last read. Retry Done to verify every linked pull request. The owner can close the task"
            ),
        };
        format!("task_held: {text}")
    }
}

impl State {
    pub(in super::super) fn holds(&self) -> Vec<Hold> {
        let hold = |task, kind| Hold { task, kind };
        let asks = self.follow.status().asked.into_iter();
        let asks = asks
            .filter(|ask| matches!(ask.state, AskState::Sent | AskState::Read) && !ask.late)
            .map(|ask| hold(ask.task, HoldKind::Ask));
        let set = self.reminders.status().into_iter();
        let set = set
            .filter(|r| r.told.is_none() && !r.check_back)
            .map(|r| hold(r.task, HoldKind::Reminder));
        let pulls = self.pulls.status().into_iter();
        let pulls = pulls
            .filter(PullStatus::open)
            .map(|p| hold(p.task, HoldKind::Pull(p.number)));
        asks.chain(set).chain(pulls).collect()
    }

    /// Tasks that something in Tyller comes back to. A pull request does not:
    /// Tyller gets no events for it.
    fn wakes(&self) -> HashSet<u64> {
        let mut wakes = self.answers_due();
        let set = self.holds().into_iter();
        let set = set.filter(|h| h.kind == HoldKind::Reminder);
        wakes.extend(set.map(|h| u64::from(h.task)));
        wakes
    }

    /// Tasks that get an answer from a worker, a review or the owner.
    pub(super) fn answers_due(&self) -> HashSet<u64> {
        let asks = self.holds().into_iter().filter(|h| h.kind == HoldKind::Ask);
        let mut due: HashSet<u64> = asks.map(|h| h.task.into()).collect();
        let reviews = self.follow.status().pending.into_iter();
        due.extend(reviews.map(|r| u64::from(r.task)));
        due.extend(self.answers.iter().map(|a| u64::from(a.task())));
        due
    }

    /// Open work that nobody does and nothing will wake, told once for each change.
    /// No timer looks for it. The next ordinary turn does.
    #[cfg(test)]
    pub(in super::super) fn stalled(&mut self, tasks: &[Value]) -> Vec<Value> {
        self.stalled_in(tasks, |_| true)
    }
    pub(in super::super) fn stalled_in(
        &mut self,
        tasks: &[Value],
        visible: impl Fn(u64) -> bool,
    ) -> Vec<Value> {
        let mut waits = self.wakes();
        waits.extend(self.holds().iter().map(|h| u64::from(h.task)));
        let mut told = HashMap::new();
        let mut new = vec![];
        for task in tasks {
            // Whoever set another status to waiting had a reason and wrote it down.
            let active = task["status"] == "in_progress"
                || (task["status"] == "waiting" && task["setBy"] == "tyller");
            let (Some(id), Some(revision)) = (task["id"].as_u64(), task["revision"].as_u64())
            else {
                continue;
            };
            let snoozed = !task["snoozedHours"].is_null();
            if !active || snoozed || task["next"] != "coordinator" || waits.contains(&id) {
                continue;
            }
            if !visible(id) {
                if let Some(old) = self.stalled.get(&id) {
                    told.insert(id, *old);
                }
                continue;
            }
            if self.stalled.get(&id) != Some(&revision) {
                let last = task["attempt"]["state"].as_str().unwrap_or("none");
                new.push(json!({"task":id,"stalled":true,"lastWorker":last}));
            }
            told.insert(id, revision);
        }
        self.stalled = told;
        new
    }

    /// What the owner sees around the tasks, for the Coordinator to answer from.
    pub(in super::super) fn open_ends(&self) -> Vec<Value> {
        let time = now();
        let ago = |at: u64| time.saturating_sub(at) / 60;
        let reviews = self.reviews();
        let held = reviews
            .pending
            .iter()
            .filter(|r| !r.waiting || r.reason.is_some());
        let held = held
            .filter(|r| !r.reviewing)
            .map(|r| json!({"task":r.task,"reviewHeld":r.reason.as_deref().unwrap_or("unknown")}));
        let asks = reviews.asked.iter().map(|a| {
            json!({"task":a.task,"request":a.state,"sentMinutesAgo":ago(a.sent_at / 1000),
                "quietMinutes":ago(a.active_at / 1000)})
        });
        // A check without a reason is no promise that the Coordinator could name.
        let reminders = self.reminders.status().into_iter();
        let reminders = reminders.filter(|r| !r.check_back || !r.reason.is_empty());
        let reminders = reminders.map(|r| {
            json!({"task":r.task,"reminder":r.reason,"told":r.told.is_some(),
                "dueInMinutes":r.due.saturating_sub(time).div_ceil(60)})
        });
        let successes = self.pulls.status();
        let pulls = self.pulls.reads().into_iter().map(|r| {
            let last = successes
                .iter()
                .find(|p| p.task == r.task && p.link == r.link);
            json!({"task":r.task,"pullRequest":r.number,"repo":r.repo,"link":r.link,
                "state":last.map(|p|p.state),"checks":last.and_then(|p|p.checks),
                "head":last.map(|p|&p.head),"readMinutesAgo":r.last_success.map(ago),
                "stale":r.stale,"attemptedMinutesAgo":ago(r.attempted_at)})
        });
        held.chain(asks).chain(reminders).chain(pulls).collect()
    }
}

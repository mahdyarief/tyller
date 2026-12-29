//! What still has to happen on a task before the Coordinator may close it.
//! The owner may always close it.
use super::*;
use crate::modules::github::GithubState;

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
                "pull request #{number} was open when the owner last read it, so set waiting or let the owner close the task"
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
            .filter(|ask| matches!(ask.state, AskState::Sent | AskState::Read))
            .map(|ask| hold(ask.task, HoldKind::Ask));
        let set = self.reminders.status().into_iter();
        let set = set
            .filter(|r| r.told.is_none())
            .map(|r| hold(r.task, HoldKind::Reminder));
        let pulls = self.pulls.status().into_iter();
        let pulls = pulls
            .filter(|p| matches!(p.state, GithubState::Open | GithubState::Draft))
            .map(|p| hold(p.task, HoldKind::Pull(p.number)));
        asks.chain(set).chain(pulls).collect()
    }

    /// What the owner sees around the tasks, for the Coordinator to answer from.
    pub(in super::super) fn open_ends(&self) -> Vec<serde_json::Value> {
        use serde_json::json;
        let time = now();
        let ago = |at: u64| time.saturating_sub(at) / 60;
        let reviews = self.reviews();
        let held = reviews.pending.iter().filter(|r| !r.waiting);
        let held = held
            .filter(|r| !r.reviewing)
            .map(|r| json!({"task":r.task,"reviewHeld":r.reason.as_deref().unwrap_or("unknown")}));
        let asks = reviews.asked.iter().map(|a| {
            json!({"task":a.task,"request":a.state,"sentMinutesAgo":ago(a.sent_at / 1000),
                "quietMinutes":ago(a.active_at / 1000)})
        });
        let reminders = self.reminders.status().into_iter().map(|r| {
            json!({"task":r.task,"reminder":r.reason,"told":r.told.is_some(),
                "dueInMinutes":r.due.saturating_sub(time).div_ceil(60)})
        });
        let pulls = self.pulls.status().into_iter().map(|p| {
            json!({"task":p.task,"pullRequest":p.number,"state":p.state,"checks":p.checks,
                "head":p.head,"readMinutesAgo":ago(p.at)})
        });
        held.chain(asks).chain(reminders).chain(pulls).collect()
    }
}

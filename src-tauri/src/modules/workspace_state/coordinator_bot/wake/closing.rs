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
}

//! What GitHub said about the pull request of a task when a person last asked.
//! Tyller gets no events from GitHub, so nothing here watches or repairs.
use super::*;
use crate::modules::github::{GithubCheckState as Checks, GithubState as State};

const MAX: usize = 50;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(in super::super) struct Seen {
    pub number: u32,
    pub state: State,
    /// The newest commit. Checks belong to it and to no other one.
    pub head: String,
    pub checks: Option<Checks>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Look {
    link: String,
    seen: Seen,
    at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Pulls(std::collections::BTreeMap<u32, Look>);

impl Pulls {
    pub(super) fn status(&self) -> Vec<PullStatus> {
        let row = |(&task, look): (&u32, &Look)| PullStatus {
            task,
            link: look.link.clone(),
            number: look.seen.number,
            state: look.seen.state,
            head: look.seen.head.clone(),
            checks: look.seen.checks,
            at: look.at,
        };
        self.0.iter().map(row).collect()
    }

    /// Returns the line for the chat, only when something changed.
    fn note(&mut self, task: u32, link: String, seen: Seen, at: u64) -> Option<String> {
        let same = |old: &Look| old.link == link && old.seen == seen;
        let known = self.0.get(&task).is_some_and(same);
        let line = (!known).then(|| seen.line(task));
        self.0.insert(task, Look { link, seen, at });
        if self.0.len() > MAX {
            let oldest = self.0.iter().min_by_key(|(_, look)| look.at);
            if let Some(oldest) = oldest.map(|(&task, _)| task) {
                self.0.remove(&oldest);
            }
        }
        line
    }
}

impl Seen {
    fn over(&self) -> bool {
        matches!(self.state, State::Merged | State::Closed)
    }

    fn line(&self, task: u32) -> String {
        let head = self.head.get(..7).unwrap_or(&self.head);
        let state = match (self.state, self.checks) {
            (State::Merged, _) => "merged",
            (State::Closed | State::NotPlanned, _) => "closed without a merge",
            (_, Some(Checks::Failed)) => "checks failed",
            (_, Some(Checks::Running)) => "checks running",
            (_, Some(Checks::Passed)) => "checks passed",
            (_, Some(Checks::Skipped)) => "checks skipped",
            (_, None) => "no checks",
        };
        format!(
            "Pull request #{} · {state} at {head} · Task #{task}",
            self.number
        )
    }
}

impl Writer {
    /// Keeps an answer of GitHub. The rights can have changed while it was
    /// read, so they are checked again.
    pub(super) fn note_pull(
        &mut self,
        host: &dyn Host,
        c: &Context,
        ask: PullAsk,
        seen: Seen,
        at: u64,
    ) -> Result<(), String> {
        let action = ChatAction::ReadPull(ask.clone());
        let PullAsk { task, link } = ask;
        if self.change.activation_epoch != c.activation || !host.current(c, &action) {
            return Err(STALE.into());
        }
        if self.blocked {
            return Err(BLOCKED.into());
        }
        let mut next = self.wake.clone();
        let ended = seen
            .over()
            .then(|| format!("Pull request #{}", seen.number));
        let line = next.pulls.note(task, link, seen, at);
        next.reminders.looked(task);
        if let Some(reason) = ended {
            next.reminders.finish(task, &reason);
        }
        next.save(self)?;
        self.wake = next;
        line.map_or(Ok(()), |line| self.notice(line))
    }
}

//! One searchable entry for every accepted result, next to the task list that
//! forgets old tasks. It writes no memory.
use super::*;
use tyller_control_protocol::public::agents::links::MAX_LINKS;

impl Closure {
    pub(super) fn valid(&self) -> bool {
        self.task > 0
            && !self.title.is_empty()
            && self.title.len() + self.result.len() <= TOOL_BYTES
            && self.links.len() <= MAX_LINKS
            && self.report.as_ref().is_none_or(|r| r.len() <= 256)
            && self.decision.as_ref().is_none_or(|d| d.len() <= 2048)
            && self.verdict.as_ref().is_none_or(|v| v.len() <= 256)
            && self.follow_up.as_ref().is_none_or(|f| f.space.len() <= 128)
    }

    /// What a search looks through.
    pub(super) fn text(&self) -> String {
        let mut text = format!("Task #{} · {}", self.task, self.title);
        for part in [&self.result].into_iter().chain(&self.links) {
            if !part.is_empty() {
                text.push('\n');
                text.push_str(part);
            }
        }
        if let Some(decision) = &self.decision {
            text.push_str(&format!("\nDecision: {decision}"));
        }
        if let Some(verdict) = &self.verdict {
            text.push_str(&format!("\nVerdict: {verdict}"));
        }
        if let Some(run) = &self.report {
            text.push_str(&format!("\nWorker report: {run}"));
        }
        if let Some(next) = &self.follow_up {
            text.push_str(&format!("\nNext decision: task #{}", next.task));
        }
        text
    }
}

impl Index {
    /// Done after entries began, but without one.
    /// shortcut: a task that was reopened and closed again keeps only its first entry
    /// after such a crash, compare revisions if that is ever missed.
    pub(super) fn missed(&self, task: u32, at: u64) -> bool {
        let first = self.closed.values().map(|(at, _)| at).min();
        !self.closed.contains_key(&task) && first.is_some_and(|first| at > *first)
    }
}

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
        text
    }
}

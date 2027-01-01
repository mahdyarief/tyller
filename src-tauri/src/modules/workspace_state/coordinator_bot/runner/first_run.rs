//! The very first turn of a Space. The empty chat itself already greets the owner.
use super::*;

const FIRST: &str = "\nThis is the first turn in this Space. If the message asks for anything, do not greet or introduce yourself: start with the smallest real step, inspect only what it needs and lead with what it showed. Ask only for a missing fact you cannot find. If the message is only a greeting, greet in one short sentence and end with one question about what to work on first. Never give a tour, a list of abilities or commands, or setup questions.";

/// Nobody got an answer here yet, and no work or notes came from elsewhere.
fn first(page: &ChatPage, notes: &str) -> bool {
    let done = |r: &ChatRecord| match r.item {
        ChatItem::Turn { state, .. } => state == TurnState::Completed,
        _ => matches!(r.item, ChatItem::Closed(_)),
    };
    page.next_before.is_none()
        && matches!(notes.trim(), "" | "Topics:")
        && !page.records.iter().any(done)
}

impl Writer {
    /// Only for a message of a person. A failed first try leaves the next one first.
    pub(super) fn first_run(
        &self,
        job: &Job,
        host: &dyn Host,
        notes: &str,
    ) -> Result<Option<&'static str>, String> {
        if job.automatic || job.restored || job.continuing || job.review.is_some() {
            return Ok(None);
        }
        if !first(&self.journal.page(None)?, notes) {
            return Ok(None);
        }
        let work = host.work(&job.context)?;
        let empty = work.tasks.is_empty() && work.workers.as_array().is_none_or(Vec::is_empty);
        Ok(empty.then_some(FIRST))
    }
}

//! Why a report has no automatic review, in words for the person.
use super::*;

impl Review {
    pub(super) fn reason(&self, time: u64) -> Option<String> {
        let why = self.why.clone()?;
        Some(match self.until {
            Some(end) => budget::wait(&why, end, time),
            None => why,
        })
    }
}

impl Follow {
    /// An automatic review of the open report ran and settled nothing.
    pub(in super::super) fn reviewed(&self, task: u32) -> bool {
        self.tasks.get(&task).is_some_and(|r| {
            let ran = |why: &String| why.starts_with("The last review") || why == CAPPED;
            let offered = r.fresh || r.admitted.is_some();
            r.pending && !offered && r.count > 0 && r.why.as_ref().is_none_or(ran)
        })
    }

    /// The owner stopped its review and was not asked about it since.
    pub(in super::super) fn stopped(&self, task: u32) -> bool {
        let review = self.tasks.get(&task);
        review.is_some_and(|r| r.why.as_deref() == Some(STOPPED))
    }

    /// The owner decides about the task now, so its report waits for nobody else.
    pub(in super::super) fn handed_over(&mut self, task: u32) {
        if let Some(r) = self.tasks.get_mut(&task) {
            (r.pending, r.fresh, r.why) = (false, false, None);
        }
    }
}

impl Writer {
    pub(super) fn explain(&mut self, tasks: &[u32], why: &str) {
        for id in tasks {
            if let Some(r) = self.wake.follow.tasks.get_mut(id) {
                r.why = Some(why.into());
                r.until = None;
            }
        }
    }
}

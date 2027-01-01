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
    /// The newest report or word of the owner on this task, 0 without one.
    pub(in super::super) fn seq(&self, task: u32) -> u64 {
        self.tasks.get(&task).map_or(0, |r| r.seq)
    }

    /// Its reviews are used up. One more check looks at the report that came then.
    pub(in super::super) fn last_check(&mut self, task: u32) {
        let review = self.tasks.get_mut(&task);
        if let Some(r) = review.filter(|r| r.why.as_deref() == Some(CAPPED)) {
            (r.count, r.why) = (r.count + 1, None);
        }
    }

    /// The Coordinator had all its reviews and that check, and sent the work back.
    pub(in super::super) fn sent_back(&self, task: u32) -> Option<String> {
        let review = self.tasks.get(&task);
        let r =
            review.filter(|r| r.pending && r.count > CAP && r.why.as_deref() == Some(CAPPED))?;
        Some(format!(
            "The Coordinator checked {} reports and could not go on: each time it asked for more work",
            r.count
        ))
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

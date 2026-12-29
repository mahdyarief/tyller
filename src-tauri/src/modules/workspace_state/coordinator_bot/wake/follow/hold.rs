//! Why a report has no automatic review, in words for the person.
use super::*;

impl Review {
    pub(super) fn reason(&self, time: u64) -> Option<String> {
        let why = self.why.clone()?;
        Some(match self.until.map(|at| at.saturating_sub(time)) {
            Some(0) => format!("{why} earlier, there is room again"),
            Some(left) => format!("{why}, room again in about {} min", left.div_ceil(60)),
            None => why,
        })
    }
}

impl Follow {
    /// An automatic review of the open report ran and settled nothing.
    pub(in super::super) fn reviewed(&self, task: u32) -> bool {
        self.tasks.get(&task).is_some_and(|r| {
            let ran = |why: &String| why.starts_with("The last review");
            r.pending && !r.fresh && r.count > 0 && r.why.as_ref().is_none_or(ran)
        })
    }

    /// The owner decides about the task now, so its report waits for nobody else.
    pub(in super::super) fn handed_over(&mut self, task: u32) {
        if let Some(r) = self.tasks.get_mut(&task) {
            (r.pending, r.fresh) = (false, false);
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

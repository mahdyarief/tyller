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

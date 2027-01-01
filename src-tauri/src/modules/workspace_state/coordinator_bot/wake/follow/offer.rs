//! Gives an open report to a review. What stands in the way for a while keeps the
//! report on offer, and `next_move` takes over one that no review may settle.
use super::*;

const NOT_STARTED: &str = "The review could not start";
const AGAIN: u64 = 300;

/// Why no automatic review starts now.
enum Held {
    /// It is offered again then.
    Until(u64, &'static str),
    Final(&'static str),
}

impl Review {
    /// A turn takes the report, with every event and word up to now.
    pub(super) fn admit(&mut self, turn: &str) {
        self.fresh = false;
        self.admitted = Some((turn.into(), self.seq.max(self.asked)));
    }

    /// The turn runs now, so its reports count as reviewed. False when it did before.
    pub(super) fn consume(&mut self, turn: &str, automatic: bool) -> bool {
        let Some((_, seq)) = self.admitted.take_if(|(own, _)| own == turn) else {
            return false;
        };
        self.count += u32::from(automatic);
        // Words that came later are for the next review.
        if self.asked <= seq {
            self.asked = 0;
        }
        true
    }

    pub(super) fn postpone(&mut self, at: u64) {
        self.fresh = true;
        self.why = Some(NOT_STARTED.into());
        self.until = Some(at + AGAIN);
    }
}

impl Follow {
    /// Nothing runs or waits here, so a turn that took a report is gone.
    pub(super) fn take_back(&mut self) -> bool {
        let mut found = false;
        for r in self.tasks.values_mut() {
            if r.admitted.take().is_some() {
                r.fresh |= r.pending;
                found = true;
            }
        }
        found
    }

    /// An automatic review still follows for its report.
    pub(in super::super) fn offers(&self, task: u32) -> bool {
        let review = self.tasks.get(&task);
        review.is_some_and(|r| r.pending && r.fresh && r.count < CAP)
    }

    pub(in super::super) fn runs(&self, turn: &str) -> bool {
        self.active.as_ref().is_some_and(|own| own.turn == turn)
    }

    pub(in super::super) fn in_review(&self, task: u32) -> bool {
        self.active
            .as_ref()
            .is_some_and(|turn| turn.tasks.contains(&task))
    }

    /// The tasks with such a report, the oldest report first.
    pub(in super::super) fn offered(&self) -> Vec<u32> {
        let tasks = self.tasks.iter().filter(|(id, _)| self.offers(**id));
        let mut tasks: Vec<_> = tasks.map(|(id, r)| (r.seq, *id)).collect();
        tasks.sort_unstable();
        tasks.into_iter().map(|(_, id)| id).collect()
    }

    /// When a held report is offered again.
    pub(in super::super) fn again(&self, at: u64) -> Option<u64> {
        let held = self.tasks.values().filter(|r| r.pending && r.fresh);
        held.filter_map(|r| r.until).filter(|end| *end > at).min()
    }
}

impl Writer {
    /// Who an automatic review of this report runs as, or why there is none now.
    /// A device that started the worker reviews with its own rights only. Any other
    /// worker was started on the desktop or by its default, so the desktop reviews.
    fn ready_review(
        &self,
        host: &dyn Host,
        book: &delegation::Book,
        r: &Review,
    ) -> Result<Context, Held> {
        let at = now();
        // Turning automatic turns off must not start one for an older report.
        if self.wake.follow.off || r.grouped {
            return Err(Held::Final(OFF));
        }
        if r.count >= CAP {
            return Err(Held::Final(CAPPED));
        }
        let denied = Held::Final("No permission for an automatic review");
        let Some((_, by)) = book.runs.get(&r.run) else {
            return Err(denied);
        };
        let c = match r.by.as_ref().or(by.as_ref()) {
            Some(device @ Principal::Device(..)) => {
                let c = device.context(self);
                if !host.terminal(&c) {
                    return Err(Held::Final("The device that started or instructed this worker may not type in terminals"));
                }
                c
            }
            _ => Principal::Desktop(scheduler::window(&self.space)).context(self),
        };
        if !host.current(&c, &manage(true)) {
            return Err(denied);
        }
        if let Some(limit) = self.wake.limit(at) {
            let room = self.wake.room_at(limit, at);
            return Err(Held::Until(room.unwrap_or(at + AGAIN), limit));
        }
        if !self.engine_ready(host, &c) {
            return Err(Held::Until(
                at + AGAIN,
                "The Coordinator agent or its task tools are unavailable",
            ));
        }
        Ok(c)
    }

    pub(in super::super) fn delegated(&mut self, host: &dyn Host) -> Result<(), String> {
        if self.active.is_some() || !self.queue.is_empty() {
            return Ok(());
        }
        let book = self.observe(host)?;
        if self.wake.owner.is_some() {
            return Ok(());
        }
        let at = now();
        let open = self.wake.follow.tasks.iter();
        let mut open: Vec<_> = open
            .filter(|(_, r)| r.pending && r.fresh)
            .filter(|(_, r)| {
                r.why.as_deref() != Some(NOT_STARTED) || r.until.is_none_or(|end| end <= at)
            })
            .map(|(&id, r)| (self.wake.place(id), r.seq, id))
            .collect();
        open.sort_unstable();
        for (_, _, id) in &open {
            let r = self.wake.follow.tasks.get(id).ok_or(STALE)?;
            let held = match self.ready_review(host, &book, r) {
                // The report stays on offer until the turn is accepted. A crash
                // before the save below leaves a turn that a restart cancels.
                Ok(c) => {
                    if self.launch_review(host, c, *id, true).is_ok() {
                        return self.wake.save(self);
                    }
                    Held::Until(at + AGAIN, NOT_STARTED)
                }
                Err(held) => held,
            };
            let r = self.wake.follow.tasks.get_mut(id).ok_or(STALE)?;
            let (why, until) = match held {
                Held::Until(end, why) => (why, Some(end)),
                Held::Final(why) => (why, None),
            };
            (r.fresh, r.why, r.until) = (until.is_some(), Some(why.into()), until);
        }
        if open.is_empty() {
            return Ok(());
        }
        self.wake.save(self)
    }
}

//! The tasks that a used up turn limit holds back. They go on by themselves, the
//! longest wait first, and their cards say when.
use super::*;

impl State {
    /// Where a task stands in the line. One that is not in it comes last.
    pub(super) fn place(&self, task: u32) -> usize {
        let place = self.line.iter().position(|id| *id == task);
        place.unwrap_or(usize::MAX)
    }

    /// The first in line needs a check, so no newer report may take its turn.
    fn check_first(&self) -> bool {
        let first = self.line.first();
        first.is_some_and(|id| self.moves.unchecked(*id) && !self.follow.offers(*id))
    }

    fn line_up(&mut self, at: u64, busy: bool) -> bool {
        let before = self.line.clone();
        let held = self.limit(at).is_some();
        let (moves, follow) = (&self.moves, &self.follow);
        let waits = |id: u32| follow.offers(id) || moves.unchecked(id) && !follow.in_review(id);
        self.line.retain(|id| (held || busy) && waits(*id));
        if held && (self.paused.is_none() || self.waits_for_room()) {
            let mut new = follow.offered();
            new.extend(moves.limited(at).filter(|id| waits(*id)));
            for id in new {
                if !self.line.contains(&id) {
                    self.line.push(id);
                }
            }
        }
        self.line != before
    }
}

impl Writer {
    pub(super) fn first_in_line(&mut self, host: &dyn Host) -> Result<(), String> {
        if self.wake.check_first() && self.wake.limit(now()).is_none() {
            // Its worker may have reported meanwhile.
            self.observe(host)?;
            if self.wake.check_first() {
                self.next_move(host, now(), false)?;
            }
        }
        Ok(())
    }

    /// Brings the line and the cards up to date after a look.
    pub(super) fn line_up(&mut self, host: &dyn Host) -> Result<(), String> {
        let at = now();
        let busy = self.active.is_some() || !self.queue.is_empty();
        if self.wake.line_up(at, busy) {
            self.wake.save(self)?;
        }
        let line = self.wake.line.iter().enumerate();
        let turns: Vec<_> = line
            .map(|(ahead, id)| (*id, self.wake.turn_at(ahead, at)))
            .collect();
        let desktop = Principal::Desktop(scheduler::window(&self.space)).context(self);
        host.wait_for_turns(&desktop, &turns);
        Ok(())
    }
}

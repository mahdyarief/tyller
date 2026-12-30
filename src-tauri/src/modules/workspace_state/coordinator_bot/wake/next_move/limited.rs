//! Which checks a used up turn limit holds back.
use super::*;

impl Moves {
    /// Its check has not begun.
    pub(in super::super) fn unchecked(&self, task: u32) -> bool {
        let owed = self.tasks.get(&task);
        owed.is_some_and(|m| !m.aside && !m.checked && m.turn.is_none())
    }

    /// Those whose check a used up limit put off.
    pub(in super::super) fn limited(&self, at: u64) -> impl Iterator<Item = u32> + '_ {
        let tasks = self.tasks.iter().filter(move |(_, m)| m.since > at);
        tasks.map(|(id, _)| *id).filter(|id| self.unchecked(*id))
    }
}

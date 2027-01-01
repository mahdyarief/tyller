//! What holds a task back for a while: a snooze of the owner, or a used up limit of
//! automatic turns.

use super::*;

impl TaskLists {
    pub(in super::super) fn snooze_end(&self, space: &str, now: u64) -> Option<u64> {
        let tasks = self.tasks(space).iter();
        tasks.filter_map(|task| task.snoozed(now)).min()
    }

    pub(in super::super) fn snooze(
        &mut self,
        space: &str,
        (id, revision): (u32, u64),
        until: Option<u64>,
        now: u64,
    ) -> Result<(), String> {
        let s = self.space_mut(space);
        task_list::snooze(&mut s.list, id, revision, until, now)?;
        s.dirty = true;
        crate::modules::workspace_state::coordinator_bot::wake_signal(space);
        Ok(())
    }

    /// When the Coordinator goes on with this task, in Unix seconds, while it waits
    /// for the turn limit.
    pub(in super::super) fn turn_at(&self, space: &str, id: u32) -> Option<u64> {
        self.spaces.get(space)?.turns.get(&id).copied()
    }

    /// Tells whether it changed. Not saved: the chat keeps who waits.
    pub(in super::super) fn wait_for_turns(&mut self, space: &str, turns: &[(u32, u64)]) -> bool {
        let turns: HashMap<_, _> = turns.iter().copied().collect();
        let Some(s) = self.spaces.get_mut(space).filter(|s| s.turns != turns) else {
            return false;
        };
        s.turns = turns;
        true
    }
}

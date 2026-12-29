//! Mutes notifications and undoes that.

use std::collections::BTreeSet;

use super::{AgentNotification, NotificationState, UNDO_AGE_MS};

impl NotificationState {
    pub fn is_muted(&self, tab: Option<u32>, leaf: u32) -> bool {
        tab.and_then(|tab| self.muted_panes.get(&tab))
            .is_some_and(|leaves| leaves.contains_key(&leaf))
    }

    pub fn muted_agents(&self) -> &BTreeSet<String> {
        &self.muted_agents
    }

    /// New events of a muted agent make no line; the lines it already has stay.
    pub fn mute_agent(&mut self, agent: &str, muted: bool) -> bool {
        if muted {
            self.muted_agents.insert(agent.to_owned())
        } else {
            self.muted_agents.remove(agent)
        }
    }

    pub fn mute(
        &mut self,
        tab_id: u32,
        leaf_id: u32,
        muted: bool,
        now: u64,
        allows: impl Fn(&AgentNotification) -> bool,
    ) -> bool {
        let pane = |line: &AgentNotification| {
            line.target.tab_id == Some(tab_id) && line.target.leaf_id == leaf_id && allows(line)
        };
        let old = self.is_muted(Some(tab_id), leaf_id);
        if old == muted || !self.history.iter().any(&pane) {
            return false;
        }
        if muted {
            self.muted_panes
                .entry(tab_id)
                .or_default()
                .insert(leaf_id, now);
        } else if let Some(leaves) = self.muted_panes.get_mut(&tab_id) {
            leaves.remove(&leaf_id);
            if leaves.is_empty() {
                self.muted_panes.remove(&tab_id);
            }
        }
        for line in self.history.iter_mut().filter(|line| pane(line)) {
            line.muted = muted;
            line.read |= muted;
        }
        for batch in &mut self.undo {
            for line in batch.lines.iter_mut().filter(|line| pane(line)) {
                line.muted = muted;
                line.read |= muted;
            }
        }
        true
    }

    pub fn undo(
        &mut self,
        actor: &str,
        token: &str,
        now: u64,
        allows: impl Fn(&AgentNotification) -> bool,
    ) -> bool {
        let Some(index) = self.undo.iter().position(|batch| {
            batch.actor == actor
                && batch.token == token
                && now.saturating_sub(batch.at) < UNDO_AGE_MS
                && !(batch.lines.is_empty() && batch.work.is_empty())
                && batch.lines.iter().all(&allows)
        }) else {
            return false;
        };
        let batch = self.undo.remove(index).unwrap();
        self.undo_work(batch.work);
        self.history.extend(batch.lines);
        self.history.make_contiguous().sort_by_key(|line| {
            std::cmp::Reverse(
                line.id
                    .strip_prefix('n')
                    .and_then(|id| id.parse::<u64>().ok()),
            )
        });
        self.prune(now);
        true
    }
}

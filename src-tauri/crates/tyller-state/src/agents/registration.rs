//! Terminals that Tyller started an agent in.

use super::managed::{ManagedAgent, ManagedPhase, ManagedRegistration, ManagedReview};
use super::reducer::AgentState;
use super::{Update, WindowAgents};

impl WindowAgents {
    pub fn register_managed(&mut self, registration: ManagedRegistration) -> Update {
        let leaf = registration.leaf_id;
        self.managed.insert(leaf, ManagedAgent::new(registration));
        self.project_leaf(leaf)
    }

    pub fn register_running_managed(
        &mut self,
        pty: u32,
        registration: ManagedRegistration,
    ) -> Option<Update> {
        let leaf = registration.leaf_id;
        let terminal = self.terminals.get(&pty)?;
        if self.pty_for_leaf(leaf) != Some(pty) || terminal.tab_id != Some(registration.tab_id) {
            return None;
        }
        let finished = terminal
            .live()
            .is_some_and(|agent| agent.state == AgentState::Done);
        let mut agent = ManagedAgent::new(registration);
        agent.phase = ManagedPhase::Working;
        if finished {
            agent.on_finished(None);
        }
        self.managed.insert(leaf, agent);
        let mut update = self.project_leaf(leaf);
        update.review_queued = finished;
        Some(update)
    }

    pub fn owns_pane(&self, pty: u32, leaf: u32, tab: u32) -> bool {
        self.pty_for_leaf(leaf) == Some(pty)
            && self
                .terminals
                .get(&pty)
                .is_some_and(|terminal| terminal.tab_id == Some(tab))
    }

    /// The live terminal shown in this pane of this tab.
    pub fn pty_in(&self, leaf: u32, tab: u32) -> Option<u32> {
        self.pty_for_leaf(leaf)
            .filter(|&pty| self.owns_pane(pty, leaf, tab))
    }

    pub fn accepts_claude_prompt(&self, pty: u32, leaf: u32, tab: u32) -> bool {
        self.owns_pane(pty, leaf, tab)
            && self.terminals[&pty].live().is_some_and(|agent| {
                agent.agent == "claude"
                    && !matches!(
                        agent.state,
                        AgentState::NeedsApproval | AgentState::NeedsInput | AgentState::Error
                    )
            })
    }

    pub fn managed_status(&self, pty: u32, leaf: u32, session: &str) -> Option<ManagedAgent> {
        let mut agent = self.managed.get(&leaf)?.clone();
        if agent.session_id != session || self.pty_for_leaf(leaf) != Some(pty) {
            return None;
        }
        let terminal = self.terminals.get(&pty)?;
        if terminal.tab_id != Some(agent.tab_id) {
            return None;
        }
        if agent.pending_review
            && terminal
                .live()
                .is_some_and(|agent| agent.state == AgentState::Done)
        {
            agent.phase = ManagedPhase::Reviewing;
        }
        Some(agent)
    }

    pub fn set_managed_phase(&mut self, leaf: u32, phase: ManagedPhase) -> Update {
        let Some(agent) = self.managed.get_mut(&leaf) else {
            return Update::default();
        };
        if agent.phase == phase {
            return Update::default();
        }
        agent.phase = phase;
        self.project_leaf(leaf)
    }

    pub fn bump_round(&mut self, leaf: u32) -> Update {
        let Some(agent) = self.managed.get_mut(&leaf) else {
            return Update::default();
        };
        agent.bump_round();
        self.project_leaf(leaf)
    }

    pub fn remove_managed(&mut self, leaf: u32) -> Update {
        if self.managed.remove(&leaf).is_none() {
            return Update::default();
        }
        self.project_leaf(leaf)
    }

    pub fn take_reviews(&mut self, session: &str) -> (Update, Vec<ManagedReview>) {
        let mut update = Update::default();
        let mut reviews = Vec::new();
        let pending: Vec<_> = self
            .managed
            .values()
            .filter(|m| m.pending_review && m.session_id == session)
            .map(|m| m.leaf_id)
            .collect();
        for leaf in pending {
            reviews.extend(
                self.managed
                    .get_mut(&leaf)
                    .unwrap()
                    .take_pending_review(session),
            );
            let changes = self.project_leaf(leaf).entities;
            update.entities.upsert.extend(changes.upsert);
        }
        (update, reviews)
    }
}

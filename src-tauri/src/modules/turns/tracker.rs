//! When a turn begins and ends, from what the agent in a terminal was last
//! seen doing. Worker tabs are terminals too.

use std::collections::BTreeMap;

use tyller_state::agents::reducer::{Agent, AgentState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Working,
    /// Waits for an answer in the middle of its turn, if it has one.
    Asking,
    Resting,
}

impl Doing {
    pub fn of(agent: &Agent) -> Self {
        match agent.state {
            AgentState::Working => Self::Working,
            AgentState::NeedsApproval | AgentState::NeedsInput => Self::Asking,
            _ => Self::Resting,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Began,
    Ended,
}

#[derive(Default)]
pub struct Tracker {
    /// The turn number of the agent in every terminal that is inside a turn.
    running: BTreeMap<u32, u64>,
}

impl Tracker {
    /// `turn` goes up with every message the person sends.
    pub fn see(&mut self, pty: u32, doing: Doing, turn: u64) -> Vec<Edge> {
        let running = self.running.get(&pty).copied();
        let mut edges = Vec::new();
        let next = doing == Doing::Working && running.is_some_and(|known| known != turn);
        if next || doing == Doing::Resting {
            edges.extend(self.gone(pty));
        }
        if doing == Doing::Working && (running.is_none() || next) {
            self.running.insert(pty, turn);
            edges.push(Edge::Began);
        }
        edges
    }

    pub fn gone(&mut self, pty: u32) -> Option<Edge> {
        self.running.remove(&pty).map(|_| Edge::Ended)
    }

    pub fn is_running(&self, pty: u32) -> bool {
        self.running.contains_key(&pty)
    }
}

#[cfg(test)]
#[path = "tests/tracker.rs"]
mod tests;

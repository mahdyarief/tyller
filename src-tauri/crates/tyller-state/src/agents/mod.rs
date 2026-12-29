pub mod managed;
pub mod policy;
pub mod reducer;
mod registration;
mod summary;

use std::collections::{BTreeMap, BTreeSet};

use managed::ManagedAgent;
#[cfg(test)]
use managed::{ManagedPhase, ManagedRegistration};
use policy::work::WorkNotice;
#[cfg(test)]
use policy::NotificationState;
use policy::{AgentNotification, NotificationIntent, NotificationKind};
use reducer::{accepted_notification, reduce_agent, Agent, AgentState, ModelEvent, SignalKind};
use serde::Serialize;
use specta::Type;
use tyller_control_protocol::hook::HookKind;

use crate::Entities;

const FINISHED_TTL_MS: u64 = 6_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Activity {
    Idle,
    Finished,
    Working,
    Attention,
}

#[derive(Default)]
struct Terminal {
    leaf_id: Option<u32>,
    tab_id: Option<u32>,
    agent: Option<Agent>,
    acknowledged: bool,
    finished_until: Option<u64>,
}

impl Terminal {
    fn live(&self) -> Option<&Agent> {
        self.agent
            .as_ref()
            .filter(|a| a.state != AgentState::Exited)
    }

    fn activity(&self) -> Option<Activity> {
        Some(match self.live()?.state {
            // `Starting` only says the process runs, so it falls to `Idle` below.
            AgentState::Working => Activity::Working,
            AgentState::Done if self.finished_until.is_some() => Activity::Finished,
            AgentState::NeedsInput | AgentState::NeedsApproval | AgentState::Error
                if !self.acknowledged =>
            {
                Activity::Attention
            }
            _ => Activity::Idle,
        })
    }
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentEntity<'a> {
    pub pty_id: Option<u32>,
    pub leaf_id: Option<u32>,
    pub tab_id: Option<u32>,
    pub activity: Option<Activity>,
    pub session: Option<&'a Agent>,
    pub managed: Option<&'a ManagedAgent>,
}

#[derive(Default)]
pub struct Update {
    pub entities: Entities,
    pub summary_changed: bool,
    pub review_queued: bool,
    pub schedule_expiry: bool,
    pub notification: Option<NotificationIntent>,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentsSummary<'a> {
    pub active_count: usize,
    pub waiting_count: usize,
    pub unread_count: usize,
    pub badge: usize,
    /// How many of `badge` need the person.
    #[specta(optional)]
    #[serde(skip_serializing_if = "is_zero")]
    pub needs: usize,
    pub attention_queue: Vec<u32>,
    pub next_waiting: Option<u32>,
    pub away_since: Option<u64>,
    pub muted_agents: &'a BTreeSet<String>,
    pub history: Vec<&'a AgentNotification>,
    /// The tasks and Coordinator chats of every Space.
    #[specta(optional)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub work: Vec<&'a WorkNotice>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub work_off: bool,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Default)]
pub struct WindowAgents {
    terminals: BTreeMap<u32, Terminal>,
    managed: BTreeMap<u32, ManagedAgent>,
}

impl WindowAgents {
    pub fn move_to(&mut self, id: u32, target: &mut Self) -> (Update, Update) {
        let mut removed = Update::default();
        let mut added = Update::default();
        if let Some(terminal) = self.terminals.remove(&id) {
            if let Some(leaf) = terminal.leaf_id {
                if let Some(agent) = self.managed.remove(&leaf) {
                    target.managed.insert(leaf, agent);
                }
            }
            target.terminals.insert(id, terminal);
            target.project(id, &mut added);
            removed.entities.remove.insert(id.to_string());
            removed.summary_changed = true;
            added.summary_changed = true;
        }
        (removed, added)
    }

    pub fn terminal_ids(&self) -> Vec<u32> {
        self.terminals.keys().copied().collect()
    }

    pub fn owns(&self, pty_id: u32) -> bool {
        self.terminals.contains_key(&pty_id)
    }

    fn pty_for_leaf(&self, leaf_id: u32) -> Option<u32> {
        self.terminals
            .iter()
            .rev()
            .find(|(_, terminal)| terminal.leaf_id == Some(leaf_id))
            .map(|(&id, _)| id)
    }

    pub fn open(&mut self, id: u32, leaf_id: Option<u32>, tab_id: Option<u32>) -> Update {
        let mut update = Update::default();
        let previous = leaf_id.and_then(|leaf| self.pty_for_leaf(leaf));
        self.terminals.insert(
            id,
            Terminal {
                leaf_id,
                tab_id,
                ..Default::default()
            },
        );
        if let Some(leaf) = leaf_id.filter(|leaf| self.managed.contains_key(leaf)) {
            if let Some(previous) = previous {
                self.project(previous, &mut update);
            } else {
                update.entities.remove.insert(format!("leaf:{leaf}"));
            }
            self.project(id, &mut update);
        }
        update
    }

    pub fn close(&mut self, id: u32) -> Update {
        let mut update = Update::default();
        let Some(terminal) = self.terminals.get(&id) else {
            return update;
        };
        let leaf = terminal
            .leaf_id
            .filter(|&leaf| self.pty_for_leaf(leaf) == Some(id));
        update.summary_changed = terminal.live().is_some();
        if update.summary_changed || leaf.is_some_and(|leaf| self.managed.contains_key(&leaf)) {
            update.entities.remove.insert(id.to_string());
        }
        self.terminals.remove(&id);
        if let Some(leaf) = leaf.filter(|leaf| self.managed.contains_key(leaf)) {
            if let Some(previous) = self.pty_for_leaf(leaf) {
                self.project(previous, &mut update);
            } else {
                self.managed.remove(&leaf);
            }
        }
        update
    }

    pub fn apply(&mut self, id: u32, event: ModelEvent<'_>, now: u64) -> Update {
        let mut update = Update::default();
        let Some(terminal) = self.terminals.get_mut(&id) else {
            return update;
        };
        // Detector working repeats have no new evidence or change in presentation.
        if matches!(
            &event,
            ModelEvent::Signal {
                kind: SignalKind::Working,
                ..
            }
        ) && terminal.live().is_some_and(|a| {
            a.state == AgentState::Working && a.provenance == reducer::Provenance::Osc
        }) {
            return update;
        }
        let (notification, ack) = match &event {
            ModelEvent::Signal {
                kind, id: input, ..
            } if *input == id => (
                match kind {
                    SignalKind::Attention => Some(NotificationKind::Attention),
                    SignalKind::Finished => Some(NotificationKind::Finished),
                    _ => None,
                },
                false,
            ),
            ModelEvent::Hook(e) if e.pty_id == id && Some(e.pane_id) == terminal.leaf_id => (
                match e.facts.kind {
                    HookKind::PermissionRequest => Some(NotificationKind::Attention),
                    HookKind::Notification
                        if accepted_notification(
                            e.facts.notification_type.as_deref(),
                            terminal
                                .live()
                                .map_or(AgentState::Idle, |agent| agent.state),
                        )
                        .is_some() =>
                    {
                        Some(NotificationKind::Attention)
                    }
                    HookKind::Stop if e.facts.reason.as_deref() != Some("aborted") => {
                        Some(NotificationKind::Finished)
                    }
                    HookKind::StopFailure => Some(NotificationKind::Error),
                    _ => None,
                },
                false,
            ),
            ModelEvent::Acknowledge { .. } => (None, true),
            _ => return update,
        };
        // An agent with hooks tells how it finished. Freebuff has none, so its
        // end is the only thing the person can be told.
        let ended = matches!(
            event,
            ModelEvent::Signal {
                kind: SignalKind::Exited,
                ..
            }
        ) && terminal
            .live()
            .is_some_and(|agent| agent.agent == "freebuff");
        let admitted_hook = matches!(event, ModelEvent::Hook(_));
        let before = terminal.live().map(|a| (a.state, a.attention_since));
        if !reduce_agent(&mut terminal.agent, event)
            && !(ack && terminal.activity() == Some(Activity::Attention))
        {
            return update;
        }
        if let Some(agent) = &mut terminal.agent {
            agent.pane_id = terminal.leaf_id;
        }
        let after = terminal.live().map(|a| (a.state, a.attention_since));
        update.summary_changed = before != after;
        let state = after.map(|(state, _)| state);
        if update.summary_changed || notification.is_some() {
            terminal.acknowledged = false;
        }
        if ack {
            terminal.acknowledged = true;
        }
        let notification = notification.filter(|kind| {
            matches!(
                (kind, state),
                (
                    NotificationKind::Attention,
                    Some(AgentState::NeedsApproval | AgentState::NeedsInput)
                ) | (NotificationKind::Finished, Some(AgentState::Done))
                    | (NotificationKind::Error, Some(AgentState::Error))
            )
        });
        if notification == Some(NotificationKind::Finished) {
            terminal.finished_until = Some(now.saturating_add(FINISHED_TTL_MS));
            update.schedule_expiry = true;
        } else if state != Some(AgentState::Done) {
            terminal.finished_until = None;
        }
        let leaf_id = terminal.leaf_id;
        if let (Some(kind), Some(leaf), Some(agent)) = (notification, leaf_id, terminal.live()) {
            update.notification = Some(NotificationIntent {
                permission: agent.state == AgentState::NeedsApproval,
                ..NotificationIntent::terminal(&agent.agent, kind, terminal.tab_id, leaf, None)
            });
        }
        if let (true, Some(leaf)) = (ended, leaf_id) {
            update.notification = Some(NotificationIntent::terminal(
                "freebuff",
                NotificationKind::Ended,
                terminal.tab_id,
                leaf,
                None,
            ));
        }
        if let Some((leaf, current)) =
            leaf_id.and_then(|leaf| self.pty_for_leaf(leaf).map(|current| (leaf, current)))
        {
            if state.is_none() && current == id {
                self.managed.remove(&leaf);
            } else if notification == Some(NotificationKind::Finished)
                && (current == id || admitted_hook)
            {
                // A hook can pass the native pane lookup immediately before a handoff.
                if let Some(managed) = self.managed.get_mut(&leaf) {
                    let was_pending = managed.pending_review;
                    managed.on_finished(None);
                    update.review_queued = !was_pending && managed.pending_review;
                    if update.review_queued && current != id {
                        self.project(current, &mut update);
                    }
                }
            }
        }
        self.project(id, &mut update);
        update
    }

    pub fn acknowledge(&mut self, ids: &[u32], at: u64) -> Update {
        let mut update = Update::default();
        for &id in ids {
            let changed = self.apply(id, ModelEvent::Acknowledge { at }, at);
            update.summary_changed |= changed.summary_changed;
            update.entities.upsert.extend(changed.entities.upsert);
        }
        update
    }

    pub fn next_expiry(&self) -> Option<u64> {
        self.terminals
            .values()
            .filter_map(|t| t.finished_until)
            .min()
    }

    pub fn expire(&mut self, now: u64) -> Update {
        let mut update = Update::default();
        let expired: Vec<_> = self
            .terminals
            .iter_mut()
            .filter_map(|(&id, terminal)| {
                if terminal.finished_until.is_some_and(|until| until <= now) {
                    terminal.finished_until = None;
                    Some(id)
                } else {
                    None
                }
            })
            .collect();
        for id in expired {
            self.project(id, &mut update);
        }
        update
    }

    /// Whether an agent called `name` runs in `ids` and no hook reported for it.
    pub fn silent(&self, ids: &[u32], name: &str) -> bool {
        ids.iter()
            .filter_map(|id| self.terminals.get(id)?.live())
            .any(|agent| agent.agent == name && agent.provenance != reducer::Provenance::Hook)
    }

    /// Since when the agent called `name` in `ids` prints nothing.
    pub fn quiet(&self, ids: &[u32], name: &str) -> Option<u64> {
        ids.iter()
            .filter_map(|id| self.terminals.get(id)?.live())
            .find(|agent| agent.agent == name && agent.is_quiet())?
            .quiet_since
    }

    /// The agent in one terminal and what is known about it, in one word.
    /// The agent running in this terminal.
    pub fn agent(&self, pty: u32) -> Option<&Agent> {
        self.terminals.get(&pty)?.live()
    }
}

#[cfg(test)]
#[path = "tests/registry.rs"]
mod tests;

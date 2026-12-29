//! What a window shows about its agents.

use super::policy::work::WorkNotice;
use super::policy::{AgentNotification, NotificationGroup, NotificationKind, NotificationState};
use super::reducer::{attention_order, AgentState};
use super::{Activity, AgentEntity, AgentsSummary, Terminal, Update, WindowAgents};

impl WindowAgents {
    pub(super) fn project(&self, id: u32, update: &mut Update) {
        let terminal = &self.terminals[&id];
        let session = terminal.live();
        let managed = terminal
            .leaf_id
            .filter(|&leaf| self.managed.contains_key(&leaf) && self.pty_for_leaf(leaf) == Some(id))
            .and_then(|leaf| self.managed.get(&leaf));
        if session.is_none() && managed.is_none() {
            update.entities.remove.insert(id.to_string());
        } else {
            let view = AgentEntity {
                pty_id: Some(id),
                leaf_id: terminal.leaf_id,
                tab_id: terminal.tab_id.or_else(|| managed.map(|m| m.tab_id)),
                activity: terminal.activity(),
                session,
                managed,
            };
            update
                .entities
                .upsert
                .insert(id.to_string(), serde_json::json!(view));
        }
    }

    pub fn describe(&self, pty: u32) -> Option<(&str, &'static str)> {
        let agent = self.terminals.get(&pty)?.live()?;
        let state = match agent.state {
            AgentState::Starting if agent.is_quiet() => "quiet",
            AgentState::Starting => "running",
            AgentState::Working => "working",
            AgentState::NeedsInput | AgentState::NeedsApproval => "waiting",
            AgentState::Done => "finished",
            AgentState::Error => "failed",
            AgentState::Idle => "idle",
            AgentState::Exited => return None,
        };
        Some((&agent.agent, state))
    }

    /// The most urgent activity in `ids` and whose it is. Every live agent keeps its
    /// name: a tab that needs you must say which agent asks. One that exited has none.
    pub fn tab_activity(&self, ids: &[u32]) -> Option<(Activity, Option<&str>)> {
        let mut best = None;
        for terminal in ids.iter().filter_map(|id| self.terminals.get(id)) {
            let Some(activity) = terminal.activity() else {
                continue;
            };
            let name = terminal
                .live()
                .map(|a| a.agent.as_str())
                .filter(|name| !name.is_empty() && *name != "agent");
            if activity == Activity::Idle && name.is_none() {
                continue;
            }
            if best.is_none_or(|(old, old_name): (Activity, Option<&str>)| {
                activity > old || activity == old && old_name.is_none() && name.is_some()
            }) {
                best = Some((activity, name));
            }
        }
        best
    }

    pub fn summary<'a>(
        &self,
        notifications: &'a NotificationState,
        away_since: Option<u64>,
        allows: impl Fn(&AgentNotification) -> bool,
        sees: impl Fn(&WorkNotice) -> bool,
    ) -> AgentsSummary<'a> {
        let live = || self.terminals.values().filter_map(Terminal::live);
        let ranked = attention_order(live(), true);
        let next_waiting = ranked
            .iter()
            .max_by_key(|a| (a.attention_since, std::cmp::Reverse(a.pty_id)))
            .map(|a| a.pty_id);
        let waiting_count = ranked.len();
        let history: Vec<_> = notifications
            .history()
            .iter()
            .filter(|line| allows(line))
            .collect();
        let work: Vec<_> = notifications
            .work()
            .iter()
            .filter(|row| sees(row))
            .collect();
        // A terminal of this window that waits is counted as such already.
        let waits = |leaf| ranked.iter().any(|agent| agent.pane_id == Some(leaf));
        let counted = |done: bool| {
            ranked
                .iter()
                .filter(|agent| {
                    if (agent.state == AgentState::Done) != done {
                        return false;
                    }
                    // The row of its task says that a worker finished.
                    if done
                        && agent
                            .pane_id
                            .is_some_and(|leaf| notifications.is_worker(leaf))
                    {
                        return false;
                    }
                    let Some(terminal) = self.terminals.get(&agent.pty_id) else {
                        return false;
                    };
                    (agent.state == AgentState::NeedsApproval
                        || !notifications.muted_agents().contains(&agent.agent))
                        && !terminal
                            .leaf_id
                            .is_some_and(|leaf| notifications.is_muted(terminal.tab_id, leaf))
                })
                .count()
        };
        let unread = |group| {
            history
                .iter()
                .filter(|n| {
                    !n.read && n.target.kind != NotificationKind::Attention && n.group == group
                })
                .count()
        };
        let needs = counted(false)
            + unread(NotificationGroup::Needs)
            + work
                .iter()
                .filter(|row| {
                    row.group == NotificationGroup::Needs && !row.leaf_id.is_some_and(waits)
                })
                .count();
        let finished = counted(true)
            + unread(NotificationGroup::New)
            + work
                .iter()
                .filter(|row| row.group == NotificationGroup::New && !row.read)
                .count();
        AgentsSummary {
            active_count: live().count(),
            waiting_count,
            unread_count: history.iter().filter(|n| !n.read).count(),
            badge: needs + finished,
            needs,
            attention_queue: ranked.iter().map(|a| a.pty_id).collect(),
            next_waiting,
            away_since,
            muted_agents: notifications.muted_agents(),
            history,
            work,
            work_off: notifications.work_off(),
        }
    }

    pub(super) fn project_leaf(&self, leaf: u32) -> Update {
        let mut update = Update::default();
        if let Some(id) = self.pty_for_leaf(leaf) {
            self.project(id, &mut update);
        } else if let Some(managed) = self.managed.get(&leaf) {
            let entity = AgentEntity {
                pty_id: None,
                leaf_id: Some(leaf),
                tab_id: Some(managed.tab_id),
                session: None,
                managed: Some(managed),
                activity: None,
            };
            update
                .entities
                .upsert
                .insert(format!("leaf:{leaf}"), serde_json::json!(entity));
        } else {
            update.entities.remove.insert(format!("leaf:{leaf}"));
        }
        update
    }
}

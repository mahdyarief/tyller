use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use specta::Type;

const COOLDOWN_MS: u64 = 2_000;
const MAX_RECENT: usize = 64;
const MAX_HISTORY: usize = 500;
const HISTORY_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
const UNDO_AGE_MS: u64 = 10_000;
const MAX_UNDO: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    Attention,
    Finished,
    Error,
    /// The program ended; what became of its work is not known.
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AgentSource {
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDelivery {
    Native,
    Toast,
    Bell,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NotificationFocus {
    pub focused: bool,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub sound: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            sound: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NotificationTarget {
    pub source: AgentSource,
    pub agent: String,
    pub kind: NotificationKind,
    pub tab_id: Option<u32>,
    pub leaf_id: u32,
}

#[derive(Debug)]
pub struct NotificationIntent {
    pub target: NotificationTarget,
    pub title: String,
    pub body: Option<String>,
    /// The agent waits for a permission, which also a muted agent may ask for.
    pub permission: bool,
}

impl NotificationIntent {
    pub fn terminal(
        agent: &str,
        kind: NotificationKind,
        tab_id: Option<u32>,
        leaf_id: u32,
        tab_title: Option<&str>,
    ) -> Self {
        let name = display_agent(agent);
        let title = match kind {
            NotificationKind::Attention => format!("{name} needs your input"),
            NotificationKind::Finished => format!("{name} finished"),
            NotificationKind::Error => format!("{name} run failed"),
            NotificationKind::Ended => format!("{name} ended"),
        };
        Self {
            target: NotificationTarget {
                source: AgentSource::Terminal,
                agent: agent.to_owned(),
                kind,
                tab_id,
                leaf_id,
            },
            title,
            body: tab_title.map(str::to_owned),
            permission: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum NotificationGroup {
    Needs,
    #[default]
    New,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentNotification {
    #[serde(flatten)]
    pub target: NotificationTarget,
    pub id: String,
    pub at: u64,
    pub read: bool,
    #[serde(default)]
    pub group: NotificationGroup,
    #[serde(default)]
    pub muted: bool,
    pub title: String,
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEffect {
    pub notification: AgentNotification,
    pub delivery: NotificationDelivery,
    pub sound: bool,
}

impl NotificationEffect {
    pub fn play_sound(&self, native_requested: bool) -> bool {
        self.sound
            && match self.delivery {
                NotificationDelivery::Native => native_requested,
                NotificationDelivery::Toast => true,
                NotificationDelivery::Bell => false,
            }
    }

    pub fn native_body(&self) -> &str {
        self.notification
            .body
            .as_deref()
            .unwrap_or(&self.notification.target.agent)
    }
}

impl NotificationKind {
    fn group(self) -> NotificationGroup {
        match self {
            Self::Attention | Self::Error => NotificationGroup::Needs,
            Self::Finished | Self::Ended => NotificationGroup::New,
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct NotificationState {
    #[serde(skip)]
    recent: VecDeque<(NotificationTarget, u64)>,
    #[serde(skip)]
    undo: VecDeque<Skipped>,
    history: VecDeque<AgentNotification>,
    muted_panes: BTreeMap<u32, BTreeMap<u32, u64>>,
    muted_agents: BTreeSet<String>,
    /// Leaf to durable pane id: tab and leaf numbers are new after each start.
    panes: BTreeMap<u32, String>,
    sequence: u64,
}

struct Skipped {
    token: String,
    actor: String,
    at: u64,
    lines: Vec<AgentNotification>,
}

impl NotificationState {
    /// `current` gives the tab and leaf that a durable pane has in this run.
    /// A line of a pane that is gone stays, without a place to go to.
    pub fn restore(&mut self, now: u64, current: &BTreeMap<String, (u32, u32)>) -> bool {
        let pruned = self.prune(now);
        let saved = std::mem::take(&mut self.panes);
        let place = |leaf: u32| Some((saved.get(&leaf)?, *current.get(saved.get(&leaf)?)?));
        for line in &mut self.history {
            let found = place(line.target.leaf_id);
            line.target.tab_id = found.map(|(_, (tab, _))| tab);
            line.target.leaf_id = found.map_or(0, |(_, (_, leaf))| leaf);
            if let Some((pane, (_, leaf))) = found {
                self.panes.insert(leaf, pane.clone());
            }
        }
        for (old, at) in std::mem::take(&mut self.muted_panes)
            .into_values()
            .flatten()
        {
            if let Some((pane, (tab, leaf))) = place(old) {
                self.muted_panes.entry(tab).or_default().insert(leaf, at);
                self.panes.insert(leaf, pane.clone());
            }
        }
        for line in &mut self.history {
            if let Some(tab) = line.target.tab_id.filter(|_| line.muted) {
                self.muted_panes
                    .entry(tab)
                    .or_default()
                    .entry(line.target.leaf_id)
                    .or_insert(line.at);
            }
            line.group = line.target.kind.group();
            if let Some(sequence) = line.id.strip_prefix('n').and_then(|id| id.parse().ok()) {
                self.sequence = self.sequence.max(sequence);
            }
        }
        pruned
    }

    /// Remembers the durable pane of every line and mute, for the next start.
    pub fn note_panes(&mut self, current: &BTreeMap<String, (u32, u32)>) {
        let used: BTreeSet<u32> = self
            .history
            .iter()
            .map(|line| line.target.leaf_id)
            .chain(
                self.muted_panes
                    .values()
                    .flat_map(|leaves| leaves.keys().copied()),
            )
            .collect();
        self.panes.retain(|leaf, _| used.contains(leaf));
        for (pane, (_, leaf)) in current {
            if used.contains(leaf) {
                self.panes.insert(*leaf, pane.clone());
            }
        }
    }

    /// Lines that came before the saved ones were read are newer than those.
    pub fn adopt(&mut self, early: Self) {
        self.muted_agents.extend(early.muted_agents);
        for mut line in early.history.into_iter().rev() {
            if self.muted_agents.contains(&line.target.agent) {
                continue;
            }
            self.sequence += 1;
            line.id = format!("n{}", self.sequence);
            self.history.push_front(line);
        }
        self.history.truncate(MAX_HISTORY);
    }

    pub fn route(
        &mut self,
        intent: NotificationIntent,
        focus: NotificationFocus,
        settings: NotificationSettings,
        now: u64,
    ) -> Option<NotificationEffect> {
        let muted_agent = self.muted_agents.contains(&intent.target.agent);
        if !settings.enabled
            || (muted_agent && !intent.permission)
            || !self.admit(&intent.target, now)
        {
            return None;
        }
        self.prune(now);
        let muted = self.is_muted(intent.target.tab_id, intent.target.leaf_id);
        let visible = focus.focused && focus.visible;
        let delivery = if muted || visible {
            NotificationDelivery::Bell
        } else if !focus.focused {
            NotificationDelivery::Native
        } else if intent.target.kind == NotificationKind::Finished {
            NotificationDelivery::Bell
        } else {
            NotificationDelivery::Toast
        };
        self.sequence += 1;
        let notification = AgentNotification {
            group: intent.target.kind.group(),
            target: intent.target,
            id: format!("n{}", self.sequence),
            at: now,
            read: visible || muted,
            muted,
            title: intent.title,
            body: intent.body,
        };
        if muted {
            if let Some(tab) = notification.target.tab_id {
                self.muted_panes
                    .entry(tab)
                    .or_default()
                    .insert(notification.target.leaf_id, now);
            }
        }
        // The live request is the row of a muted agent; a line would stay after it.
        if !muted_agent {
            self.history.push_front(notification.clone());
            self.history.truncate(MAX_HISTORY);
        }
        Some(NotificationEffect {
            notification,
            delivery,
            sound: settings.sound && delivery != NotificationDelivery::Bell,
        })
    }

    pub fn prune(&mut self, now: u64) -> bool {
        self.undo
            .retain(|batch| now.saturating_sub(batch.at) < UNDO_AGE_MS);
        let before = self.history.len();
        self.history
            .retain(|line| now.saturating_sub(line.at) < HISTORY_AGE_MS);
        self.history.truncate(MAX_HISTORY);
        let mut changed = self.history.len() != before;
        self.muted_panes.retain(|_, leaves| {
            let before = leaves.len();
            leaves.retain(|_, at| now.saturating_sub(*at) < HISTORY_AGE_MS);
            changed |= leaves.len() != before;
            !leaves.is_empty()
        });
        changed
    }

    fn admit(&mut self, target: &NotificationTarget, now: u64) -> bool {
        if let Some(index) = self.recent.iter().position(|(key, _)| key == target) {
            let previous = self.recent[index].1;
            if now
                .checked_sub(previous)
                .is_some_and(|delta| delta < COOLDOWN_MS)
            {
                return false;
            }
            self.recent.remove(index);
        }
        if self.recent.len() == MAX_RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back((target.clone(), now));
        true
    }

    pub fn history(&self) -> &VecDeque<AgentNotification> {
        &self.history
    }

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

    pub fn mark_read(&mut self, allows: impl Fn(&AgentNotification) -> bool) -> bool {
        let mut changed = false;
        for entry in self.history.iter_mut().filter(|line| allows(line)) {
            changed |= !entry.read;
            entry.read = true;
        }
        changed
    }

    pub fn clear(&mut self, allows: impl Fn(&AgentNotification) -> bool) -> bool {
        let before = self.history.len();
        self.history.retain(|line| !allows(line));
        for batch in &mut self.undo {
            batch.lines.retain(|line| !allows(line));
        }
        self.history.len() != before
    }

    /// The agent in this pane works again, so what it asked for is settled.
    pub fn answered(&mut self, leaf_id: u32) -> bool {
        self.clear(|line| line.group == NotificationGroup::Needs && line.target.leaf_id == leaf_id)
    }

    pub fn dismiss(&mut self, id: &str, allows: impl Fn(&AgentNotification) -> bool) -> bool {
        self.clear(|line| allows(line) && line.id == id)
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

    /// Skip the news; live approvals and other requests still need the user.
    pub fn skip(
        &mut self,
        actor: &str,
        token: String,
        now: u64,
        allows: impl Fn(&AgentNotification) -> bool,
    ) -> Option<String> {
        self.prune(now);
        let mut lines = Vec::new();
        self.history.retain(|line| {
            if line.group == NotificationGroup::New && !line.muted && allows(line) {
                lines.push(line.clone());
                false
            } else {
                true
            }
        });
        if lines.is_empty() {
            return None;
        }
        if self.undo.len() == MAX_UNDO {
            self.undo.pop_front();
        }
        self.undo.push_back(Skipped {
            token: token.clone(),
            actor: actor.to_owned(),
            at: now,
            lines,
        });
        Some(token)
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
                && !batch.lines.is_empty()
                && batch.lines.iter().all(&allows)
        }) else {
            return false;
        };
        self.history.extend(self.undo.remove(index).unwrap().lines);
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

pub fn display_agent(agent: &str) -> String {
    match agent.to_ascii_lowercase().as_str() {
        "" => "Agent".to_owned(),
        "claude" => "Claude Code".to_owned(),
        "codex" => "Codex".to_owned(),
        "gemini" => "Gemini".to_owned(),
        "pi" => "Pi".to_owned(),
        "opencode" => "OpenCode".to_owned(),
        "grok" => "Grok".to_owned(),
        "openclaude" => "OpenClaude".to_owned(),
        "commandcode" => "CommandCode".to_owned(),
        "kilo" => "Kilo Code".to_owned(),
        "tyller" => "Tyller".to_owned(),
        _ => {
            let mut chars = agent.chars();
            let first = chars.next().expect("empty label handled above");
            let mut name: String = first.to_uppercase().collect();
            name.push_str(chars.as_str());
            name
        }
    }
}

#[cfg(test)]
#[path = "tests/policy.rs"]
mod tests;

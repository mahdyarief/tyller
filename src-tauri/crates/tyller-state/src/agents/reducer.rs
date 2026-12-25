mod apply;

use std::collections::BTreeMap;

use serde::Serialize;
use specta::Type;
use tyller_control_protocol::hook::{AgentEvent, PermissionInfo, ToolInfo};
#[cfg(test)]
use tyller_control_protocol::hook::HookKind;

pub use apply::reduce_agent;

const MAX_RUNNING_TOOLS: usize = 64;
const MAX_PENDING_PERMISSIONS: usize = 8;
const MAX_SUBAGENTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum AgentState {
    Starting,
    Working,
    NeedsInput,
    NeedsApproval,
    Done,
    Error,
    Idle,
    Exited,
}

impl AgentState {
    pub fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::NeedsApproval | Self::NeedsInput | Self::Error | Self::Done
        )
    }

    fn is_active(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Working | Self::NeedsApproval | Self::NeedsInput
        )
    }

    fn urgency(self) -> u8 {
        match self {
            Self::NeedsApproval => 0,
            Self::NeedsInput => 1,
            Self::Error => 2,
            Self::Done => 3,
            _ => 9,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum WaitingReason {
    Permission,
    Input,
    Idle,
    Elicitation,
    Attention,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Provenance {
    Process,
    Osc,
    Hook,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalKind {
    Started,
    Working,
    Attention,
    Finished,
    Exited,
    /// Nothing was printed since this time, for an agent without hooks.
    Quiet(u64),
    /// Output arrives steadily again.
    Output,
}

pub enum ModelEvent<'a> {
    Hook(&'a AgentEvent),
    Signal {
        id: u32,
        kind: SignalKind,
        agent: Option<&'a str>,
        at: u64,
    },
    Acknowledge {
        at: u64,
    },
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CurrentTool {
    pub id: Option<String>,
    pub name: String,
    pub input_preview: String,
    pub started_at: u64,
    #[serde(skip)]
    order: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct PermissionSuggestion {
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PendingPermission {
    pub request_id: Option<String>,
    pub tool: String,
    pub input_preview: String,
    pub suggestions: Vec<PermissionSuggestion>,
    pub at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SubagentState {
    Running,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSummary {
    pub id: String,
    #[serde(rename = "type")]
    pub agent_type: String,
    pub state: SubagentState,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub message: Option<String>,
    #[serde(skip)]
    order: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub pty_id: u32,
    pub pane_id: Option<u32>,
    pub agent: String,
    pub state: AgentState,
    pub waiting_reason: Option<WaitingReason>,
    pub session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub cwd: Option<String>,
    pub last_message: Option<String>,
    pub last_prompt: Option<String>,
    pub current_tool: Option<CurrentTool>,
    pub running_tools: BTreeMap<String, CurrentTool>,
    pub subagents: BTreeMap<String, SubagentSummary>,
    pub pending_permissions: Vec<PendingPermission>,
    pub turn: u64,
    pub provenance: Provenance,
    pub started_at: u64,
    pub updated_at: u64,
    pub state_since: u64,
    pub attention_since: Option<u64>,
    /// Only for an agent without hooks: no output since this time. It says
    /// nothing about whether the agent is done or waits.
    pub quiet_since: Option<u64>,
    #[serde(skip)]
    event_order: u64,
}

impl Agent {
    fn new(
        pty_id: u32,
        pane_id: Option<u32>,
        agent: &str,
        provenance: Provenance,
        state: AgentState,
        at: u64,
    ) -> Self {
        Self {
            pty_id,
            pane_id,
            agent: agent.into(),
            state,
            waiting_reason: None,
            session_id: None,
            transcript_path: None,
            cwd: None,
            last_message: None,
            last_prompt: None,
            current_tool: None,
            running_tools: BTreeMap::new(),
            subagents: BTreeMap::new(),
            pending_permissions: Vec::new(),
            turn: 0,
            provenance,
            started_at: at,
            updated_at: at,
            state_since: at,
            attention_since: None,
            quiet_since: None,
            event_order: 0,
        }
    }

    /// A signal from the agent itself says more than its silence.
    pub fn is_quiet(&self) -> bool {
        self.state == AgentState::Starting && self.quiet_since.is_some()
    }

    fn set_state(&mut self, state: AgentState, reason: Option<WaitingReason>, at: u64) {
        if self.state != state {
            self.state_since = at;
        }
        self.state = state;
        self.waiting_reason = reason;
        self.attention_since = state
            .needs_attention()
            .then(|| self.attention_since.unwrap_or(at));
        self.updated_at = at;
    }

    fn quiet(&mut self) {
        self.current_tool = None;
        self.running_tools.clear();
        self.pending_permissions.clear();
        self.subagents.clear();
        self.event_order = 0;
    }

    fn start_tool(&mut self, tool: &ToolInfo, at: u64) {
        let key = tool_key(tool);
        let entry = CurrentTool {
            id: tool.id.clone(),
            name: tool.name.clone(),
            input_preview: tool.input_preview.clone(),
            started_at: at,
            order: self
                .running_tools
                .get(&key)
                .map_or(self.event_order, |entry| entry.order),
        };
        self.event_order += 1;
        self.current_tool = Some(entry.clone());
        self.running_tools.insert(key, entry);
        trim_oldest(&mut self.running_tools, MAX_RUNNING_TOOLS, |entry| {
            (entry.started_at, entry.order)
        });
        // A background tool start can race a synchronous permission request.
        if self.state != AgentState::NeedsApproval {
            self.set_state(AgentState::Working, None, at);
        }
    }

    fn end_tool(&mut self, tool: Option<&ToolInfo>, at: u64) {
        if let Some(tool) = tool {
            let key = tool_key(tool);
            if self.running_tools.remove(&key).is_none() {
                // Distinct known IDs are distinct calls, even with equal input.
                let fallback = self
                    .running_tools
                    .iter()
                    .filter(|(_, entry)| {
                        (entry.id.is_none() || tool.id.is_none())
                            && entry.name == tool.name
                            && entry.input_preview == tool.input_preview
                    })
                    .min_by_key(|(_, entry)| entry.order)
                    .map(|(key, _)| key.clone());
                if let Some(key) = fallback {
                    self.running_tools.remove(&key);
                }
            }
            let answered = self.pending_permissions.iter().position(|pending| {
                pending.request_id.is_none()
                    && pending.tool == tool.name
                    && pending.input_preview == tool.input_preview
            });
            if let Some(index) = answered {
                self.pending_permissions.remove(index);
                if self.pending_permissions.is_empty() {
                    self.set_state(AgentState::Working, None, at);
                }
            }
        }
        self.current_tool = self
            .running_tools
            .values()
            .max_by_key(|entry| (entry.started_at, entry.order))
            .cloned();
    }

    fn add_permission(&mut self, info: &PermissionInfo, at: u64) {
        self.pending_permissions.retain(|pending| {
            if info.request_id.is_some() {
                pending.request_id != info.request_id
            } else {
                pending.request_id.is_some()
                    || pending.tool != info.tool
                    || pending.input_preview != info.input_preview
            }
        });
        if self.pending_permissions.len() == MAX_PENDING_PERMISSIONS {
            self.pending_permissions.remove(0);
        }
        self.pending_permissions.push(PendingPermission {
            request_id: info.request_id.clone(),
            tool: info.tool.clone(),
            input_preview: info.input_preview.clone(),
            suggestions: info
                .suggestions
                .iter()
                .map(|suggestion| PermissionSuggestion {
                    label: suggestion.label.clone(),
                })
                .collect(),
            at,
        });
    }

    fn resolve_permission(&mut self, info: &PermissionInfo, at: u64) {
        let Some(id) = info.request_id.as_deref() else {
            return;
        };
        let Some(index) = self
            .pending_permissions
            .iter()
            .position(|pending| pending.request_id.as_deref() == Some(id))
        else {
            return;
        };
        self.pending_permissions.remove(index);
        let answered = matches!(
            info.outcome.as_deref(),
            Some("allow" | "deny" | "agent-gone")
        );
        if answered && self.pending_permissions.is_empty() {
            self.set_state(AgentState::Working, None, at);
        }
    }
}

fn tool_key(tool: &ToolInfo) -> String {
    tool.id
        .clone()
        .unwrap_or_else(|| format!("{}\0{}", tool.name, tool.input_preview))
}

/// Evict one entry after inserting into a bounded map. Older insertions win equal timestamps.
fn trim_oldest<T>(
    entries: &mut BTreeMap<String, T>,
    limit: usize,
    rank: impl Fn(&T) -> (u64, u64),
) {
    if entries.len() > limit {
        let key = entries
            .iter()
            .min_by_key(|(_, entry)| {
                let (started_at, order) = rank(entry);
                (started_at, std::cmp::Reverse(order))
            })
            .map(|(key, _)| key.clone());
        if let Some(key) = key {
            entries.remove(&key);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationEffect {
    pub state: AgentState,
    pub reason: WaitingReason,
}

pub fn notification_effect(kind: Option<&str>) -> Option<NotificationEffect> {
    use WaitingReason as Reason;
    let (state, reason) = match kind {
        Some("permission_prompt" | "ToolPermission") => {
            (AgentState::NeedsApproval, Reason::Permission)
        }
        Some("idle_prompt") => (AgentState::NeedsInput, Reason::Idle),
        Some("elicitation_dialog" | "elicitation_url_dialog") => {
            (AgentState::NeedsInput, Reason::Elicitation)
        }
        Some("agent_needs_input") => (AgentState::NeedsInput, Reason::Input),
        Some(
            "auth_success"
            | "elicitation_complete"
            | "elicitation_response"
            | "agent_completed"
            | "quota_auto_resume_fired"
            | "quota_auto_resume_stale"
            | "quota_auto_resume_disabled"
            | "plugin_notification",
        ) => return None,
        _ => (AgentState::NeedsInput, Reason::Attention),
    };
    Some(NotificationEffect { state, reason })
}

pub(super) fn accepted_notification(
    kind: Option<&str>,
    state: AgentState,
) -> Option<NotificationEffect> {
    notification_effect(kind).filter(|effect| {
        state != AgentState::NeedsApproval
            && (effect.state == AgentState::NeedsApproval
                || !matches!(state, AgentState::Done | AgentState::Error))
    })
}

/// Agents that need the user, ordered from the one waiting longest.
pub fn attention_order<'a>(
    agents: impl IntoIterator<Item = &'a Agent>,
    include_done: bool,
) -> Vec<&'a Agent> {
    let mut queue: Vec<_> = agents
        .into_iter()
        .filter(|agent| {
            agent.state.needs_attention() && (include_done || agent.state != AgentState::Done)
        })
        .collect();
    queue.sort_unstable_by_key(|agent| {
        (
            agent.attention_since.unwrap_or(agent.updated_at),
            agent.state.urgency(),
            agent.pty_id,
        )
    });
    queue
}

pub fn next_attention_agent<'a>(
    agents: impl IntoIterator<Item = &'a Agent>,
    current_pty_id: Option<u32>,
    include_done: bool,
) -> Option<&'a Agent> {
    let queue = attention_order(agents, include_done);
    let Some(index) = queue
        .iter()
        .position(|agent| Some(agent.pty_id) == current_pty_id)
    else {
        return queue.first().copied();
    };
    Some(queue[(index + 1) % queue.len()])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Type)]
pub struct SubagentCounts {
    pub running: u32,
    pub done: u32,
    pub total: u32,
}

pub fn subagent_counts(agent: &Agent) -> SubagentCounts {
    let running = agent
        .subagents
        .values()
        .filter(|entry| entry.state == SubagentState::Running)
        .count() as u32;
    let total = agent.subagents.len() as u32;
    SubagentCounts {
        running,
        done: total - running,
        total,
    }
}

#[cfg(test)]
#[path = "tests/reducer.rs"]
mod tests;

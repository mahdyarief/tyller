use serde::Serialize;
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SessionAgent {
    Claude,
    Codex,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionRow {
    /// An opaque key issued by the host for this run.
    pub key: String,
    pub agent: SessionAgent,
    pub title: String,
    pub cwd: String,
    pub branch: Option<String>,
    pub last_active_at: u64,
    pub tab_id: Option<u32>,
}

#[derive(Debug, Serialize, Type)]
pub struct AgentSessionsPage {
    pub rows: Vec<AgentSessionRow>,
    pub more: bool,
}

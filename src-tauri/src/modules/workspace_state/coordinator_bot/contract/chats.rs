use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SpaceChats {
    /// Internal bell projection. Never return other conversations in a snapshot.
    #[serde(skip)]
    #[specta(skip)]
    pub(crate) notices: Vec<(String, Vec<ChatRecord>)>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_generation: Option<u64>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_generation: Option<u64>,
    /// An unused approval in this chat belongs to another caller.
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_required: Option<bool>,
    /// Owner decisions for this destination, independent of history pagination.
    /// Older hosts omit the list, while an empty list retires every old button.
    #[specta(optional)]
    pub interruptions: Option<Vec<(String, u64, Option<String>)>>,
    pub current: String,
    pub home: String,
    pub revision: u64,
    pub items: Vec<SpaceChat>,
    pub tasks: BTreeMap<String, String>,
    /// Destination for tasks created before conversations were available.
    pub fallback: String,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SpaceChat {
    pub id: String,
    pub archived: bool,
    pub target: Option<String>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<String>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    pub queued: u32,
    pub state: Option<TurnState>,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatHit {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub who: String,
    pub snippet: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum TurnState {
    Accepted,
    Queued,
    Running,
    AwaitingApproval,
    Completed,
    Failed,
    Cancelled,
    Uncertain,
}

impl TurnState {
    pub fn allows(self, next: Self) -> bool {
        use TurnState::*;
        matches!(
            (self, next),
            (Accepted, Queued | Running | Failed | Cancelled)
                | (Queued, Running | Failed | Cancelled)
                | (
                    Running,
                    AwaitingApproval | Completed | Failed | Cancelled | Uncertain
                )
                | (AwaitingApproval, Running | Failed | Cancelled | Uncertain)
        )
    }
}

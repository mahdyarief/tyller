use super::*;

#[derive(Clone, Debug, Default, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatChanged {
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<super::super::TurnContext>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity_at: Option<u64>,
    /// When a request to a worker changed, for a change that writes no record.
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asks: Option<u64>,
    pub activation_epoch: u64,
    pub generation: u64,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ImageSupport {
    Unsupported,
    Unknown,
    // Only the Unix engines report model support.
    #[cfg_attr(not(unix), allow(dead_code))]
    Supported,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSnapshot {
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chats: Option<SpaceChats>,
    #[specta(optional)]
    pub image_support: Option<ImageSupport>,
    pub change: ChatChanged,
    pub engine: ChatEngine,
    pub available: bool,
    #[specta(optional)]
    pub cli_only: Option<bool>,
    pub can_assign: bool,
    pub can_stop: bool,
    pub active_turn: Option<String>,
    pub state: Option<TurnState>,
    pub read_only: bool,
    pub storage_warning: bool,
    pub page: ChatPage,
}

#[derive(Clone, Debug, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatChoice {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub effort: Option<String>,
    pub agent_id: ChatEngine,
    pub model_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ChatModel {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub probe: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub efforts: Vec<String>,
    #[serde(rename = "defaultEffort", skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub default_effort: Option<String>,
    #[serde(skip)]
    #[specta(skip)]
    pub images: ImageSupport,
    #[serde(rename = "defaultModel", skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub default_model: bool,
    pub id: String,
    pub label: String,
}

#[derive(Debug, Serialize, Type)]
pub struct ChatAgent {
    pub id: ChatEngine,
    pub label: String,
    pub available: bool,
    pub reason: Option<ChatReason>,
    pub models: Vec<ChatModel>,
}

#[derive(Debug, Serialize, Type)]
pub struct ChatDelta {
    pub base: String,
    pub keep: Vec<u64>,
    pub prefix: Option<(u64, u64)>,
}

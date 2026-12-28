pub use super::registry::ChatEngine;
use serde::{Deserialize, Serialize};
use specta::Type;

pub const INPUT_BYTES: usize = 32 * 1024;
pub const RECORD_BYTES: usize = 64 * 1024;
pub const TOOL_BYTES: usize = 8 * 1024;
pub const PAGE_RECORDS: usize = 50;
pub const PAGE_BYTES: usize = 256 * 1024;
pub const SEGMENT_BYTES: usize = 4 * 1024 * 1024;
pub const WARN_BYTES: u64 = 64 * 1024 * 1024;
pub const INDEX_TURNS: usize = 200;
pub const CONTEXT_BYTES: usize = 24 * 1024;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SpaceKey {
    pub id: String,
    pub root: String,
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Owner {
    Terminal(u32),
    Bot(SpaceKey, u64),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnKey {
    pub space: SpaceKey,
    pub activation: u64,
    pub generation: u64,
    pub turn: String,
}
#[derive(Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatRequest {
    pub space_id: String,
    pub activation_epoch: u64,
    pub action: ChatAction,
}

#[derive(Debug, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ChatAction {
    MemoryRead {
        generation: u64,
        document: String,
    },
    MemorySave {
        generation: u64,
        document: String,
        revision: String,
        text: String,
    },
    MemoryUndo {
        generation: u64,
        undo: String,
    },
    Policy {
        generation: u64,
        edit: PolicyEdit,
    },
    Snapshot {},
    Updates {
        cursor: String,
    },
    Search {
        query: String,
        before: Option<u64>,
    },
    Archive {},
    ConfigureFollow {
        enabled: bool,
        generation: u64,
    },
    ContinueWorker {
        task: u32,
        seq: u64,
        generation: u64,
    },
    ConfigureWake {
        enabled: bool,
        hourly: u32,
        daily: u32,
        generation: u64,
    },
    AssignWake {
        task: u32,
        revision: u64,
        generation: u64,
    },
    Page {
        before: u64,
    },
    AddImage {
        generation: u64,
        data: String,
    },
    ReadImage {
        turn: String,
        id: String,
    },
    SendMessage {
        #[serde(default)]
        #[specta(optional)]
        images: Vec<String>,
        #[serde(rename = "choiceRevision")]
        #[specta(optional)]
        choice_revision: Option<u64>,
        request: String,
        text: String,
        generation: u64,
    },
    Stop {
        turn: String,
        generation: u64,
    },
    ConfirmEngine {
        engine: ChatEngine,
        generation: u64,
        review: String,
        sharing: Sharing,
    },
    ListModels {
        engine: ChatEngine,
        generation: u64,
    },
    SetChoice {
        engine: ChatEngine,
        model: Option<String>,
        generation: u64,
        revision: u64,
    },
    SelectEngine {
        engine: ChatEngine,
        generation: u64,
    },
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

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum MemoryAuthor {
    You,
    Bot,
    Outside,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum MemoryChange {
    Added,
    Corrected,
    Forgotten,
    Undone,
}

/// What was selected for the next message. Never copy the preview or memory into the journal.
#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatHandover {
    #[serde(deserialize_with = "ChatEngine::historical")]
    #[specta(type = ChatEngine)]
    pub from: ChatEngine,
    pub model: Option<String>,
    pub excerpts: u32,
    pub memory: bool,
    pub cut: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatItem {
    MemoryUpdated {
        document: String,
        fact: String,
        undo: String,
        first: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MemoryAuthor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<MemoryChange>,
    },
    User {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[specta(optional)]
        images: Vec<String>,
        text: String,
        fingerprint: String,
    },
    Assistant {
        #[serde(default)]
        batch: Option<u64>,
        text: String,
        partial: bool,
        truncated: bool,
    },
    Turn {
        state: TurnState,
        reason: Option<String>,
    },
    MindMap {
        title: String,
        file: String,
    },
    Tool {
        name: String,
        summary: String,
        allowed: bool,
    },
    Worker {
        run: String,
        task: Option<String>,
        summary: String,
    },
    #[specta(skip)]
    Choice {
        pending: bool,
        activation: u64,
    },
    EngineChanged {
        generation: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handover: Option<ChatHandover>,
    },
    EffectStarted {
        operation: String,
    },
    EffectEnded {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<String>,
        operation: String,
        success: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatRecord {
    pub version: u16,
    pub seq: u64,
    pub timestamp_ms: u64,
    pub revision: u64,
    pub turn: Option<String>,
    pub request: Option<String>,
    pub source: String,
    #[serde(deserialize_with = "ChatEngine::historical")]
    #[specta(type = ChatEngine)]
    pub engine: ChatEngine,
    pub model: Option<String>,
    pub item: ChatItem,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatPage {
    pub records: Vec<ChatRecord>,
    pub next_before: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatChanged {
    #[specta(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    pub activation_epoch: u64,
    pub generation: u64,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ImageSupport {
    Unsupported,
    Unknown,
    Supported,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSnapshot {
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
    pub agent_id: ChatEngine,
    pub model_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ChatModel {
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChatReason {
    Disabled,
    ViewOnly,
    ReadOnly,
    AgentDisabled,
    LauncherUnavailable,
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        allow(dead_code, reason = "Linux x64 launcher only")
    )]
    InstallChanged,
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        allow(dead_code, reason = "Linux x64 launcher only")
    )]
    LoginRequired,
    BridgeUnavailable,
    SettingsUnavailable,
}

#[derive(Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChatRemedy {
    AskOwner,
    ChooseAgent,
    CheckSettings,
    CheckStorage,
    RestartApp,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChatDelegation {
    AllowWorkers,
    AllowCommands,
    AskOwner,
    Disabled,
    NotPermitted,
    Available,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatRights {
    pub view: bool,
    pub send: bool,
    pub manage: bool,
    pub approve: bool,
    pub stop: bool,
    pub delegate: bool,
    pub terminal_mcp: bool,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatAccess {
    #[specta(optional)]
    pub choice_revision: Option<u64>,
    pub ready: bool,
    pub reason: Option<ChatReason>,
    pub action: Option<ChatRemedy>,
    pub rights: ChatRights,
    pub delegation: ChatDelegation,
    pub active: ChatChoice,
    pub pending: Option<ChatChoice>,
    pub agents: Vec<ChatAgent>,
}

#[derive(Debug, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatReply {
    ImageAdded {
        id: String,
    },
    Image {
        mime: String,
        data: String,
    },
    Search {
        hits: Vec<ChatHit>,
        before: Option<u64>,
    },
    Memory {
        document: String,
        text: String,
        revision: String,
        topics: Vec<String>,
        legacy: bool,
        #[specta(optional)]
        author: Option<MemoryAuthor>,
    },
    Models {
        engine: ChatEngine,
        models: Vec<ChatModel>,
        remembered: Option<String>,
        reason: Option<String>,
    },
    Policy {
        rows: Vec<PolicyRow>,
        #[specta(optional)]
        unavailable: Option<String>,
    },
    Preview {
        review: String,
        cursor: u64,
        full: String,
        without_notes: String,
        #[specta(optional)]
        empty: Option<String>,
        #[specta(optional)]
        empty_without_memory: Option<String>,
        model: Option<String>,
    },
    Archived {
        path: String,
    },
    Snapshot {
        snapshot: ChatSnapshot,
        #[specta(optional)]
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        #[specta(optional)]
        #[serde(skip_serializing_if = "Option::is_none")]
        delta: Option<Box<ChatDelta>>,
        #[specta(optional)]
        access: Option<Box<ChatAccess>>,
        #[specta(optional)]
        wake: Option<WakeStatus>,
        #[specta(optional)]
        policy_access: Option<bool>,
        #[specta(optional)]
        engines: Option<Vec<ChatEngine>>,
    },
    Page {
        page: ChatPage,
    },
    Accepted {
        request: String,
        turn: String,
    },
    Changed {
        change: ChatChanged,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Sharing {
    Full,
    WithoutNotes,
    Empty,
    EmptyWithoutMemory,
}

mod wake;
pub use wake::*;

mod policy;
pub use policy::*;

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatHit {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub who: String,
    pub snippet: String,
}

#[derive(Debug, Serialize, Type)]
pub struct ChatDelta {
    pub base: String,
    pub keep: Vec<u64>,
    pub prefix: Option<(u64, u64)>,
}

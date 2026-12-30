use super::*;
pub use tyller_control_protocol::bot::waits::{CancelWait, WaitTask, WaitTrigger};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WaitState {
    Waiting,
    Retrying,
    Event,
    Elapsed,
    Checked,
    Failed,
    Cancelled,
}

/// Times are Unix seconds. The task and the result belong to the snapshot Space.
#[derive(Clone, Debug, Deserialize, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WaitStatus {
    #[serde(flatten)]
    pub ask: WaitTask,
    pub state: WaitState,
    pub attempts: u8,
    pub next: Option<u64>,
    pub at: Option<u64>,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PullRead {
    pub task: u32,
    pub link: String,
    pub repo: Option<String>,
    pub number: u32,
    pub attempted_at: u64,
    pub stale: bool,
    pub last_success: Option<u64>,
}

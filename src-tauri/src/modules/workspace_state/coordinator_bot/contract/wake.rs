use super::*;
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WakeStatus {
    #[specta(optional)]
    pub waits: Option<Vec<WaitStatus>>,
    #[specta(optional)]
    pub can_wait: Option<bool>,
    #[specta(optional)]
    pub can_read_pull: Option<bool>,
    #[specta(optional)]
    pub pull_repo: Option<String>,
    #[specta(optional)]
    pub pull_reads: Option<Vec<PullRead>>,
    #[specta(optional)]
    pub follow: Option<FollowStatus>,
    #[specta(optional)]
    pub look: Option<LookStatus>,
    #[specta(optional)]
    pub reminders: Option<Vec<ReminderStatus>>,
    #[specta(optional)]
    pub pulls: Option<Vec<PullStatus>>,
    /// Whether old memory notes are tidied automatically.
    #[specta(optional)]
    pub tidy: Option<bool>,
    pub enabled: bool,
    pub hourly: u32,
    pub daily: u32,
    pub hour_used: u32,
    pub day_used: u32,
    pub paused: Option<String>,
    pub can_manage: bool,
}

/// One notice about a task at a set time. Times are Unix seconds.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReminderStatus {
    pub task: u32,
    pub revision: u64,
    pub reason: String,
    pub due: u64,
    /// When the owner was told.
    pub told: Option<u64>,
    /// The owner set it. Otherwise the Coordinator promised it.
    pub by_owner: bool,
    /// When a wait is looked at again that nothing else would end.
    pub check_back: bool,
    /// The Coordinator does that check, so the owner has nothing to do.
    pub by_coordinator: bool,
}

/// A pull request as GitHub showed it at `at`, in Unix seconds.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PullStatus {
    pub task: u32,
    pub link: String,
    pub number: u32,
    pub state: crate::modules::github::GithubState,
    pub head: String,
    pub checks: Option<crate::modules::github::GithubCheckState>,
    pub at: u64,
}

impl PullStatus {
    /// As it was last read.
    pub fn open(&self) -> bool {
        use crate::modules::github::GithubState::{Draft, Open};
        matches!(self.state, Open | Draft)
    }
}

/// A person asks GitHub about a pull request that the task links to.
#[derive(Clone, Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PullAsk {
    pub task: u32,
    pub link: String,
}

/// What a task was closed with, and the decision it opened. The verdict is empty
/// until the closing step tells one.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub task: u32,
    /// The accepted one.
    pub revision: u64,
    pub title: String,
    /// The result, its checks and its gaps.
    pub result: String,
    pub links: Vec<String>,
    #[serde(default)]
    pub verdict: Option<String>,
    /// The worker run whose report this result comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// What the owner was asked on this task, and what they answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default)]
    pub follow_up: Option<ClosureLink>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, Type)]
pub struct ClosureLink {
    pub space: String,
    pub task: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Tidying {
    pub enabled: bool,
    pub generation: u64,
}

/// `due` 0 ends the reminder of the task.
#[derive(Clone, Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Reminding {
    pub task: u32,
    pub revision: u64,
    pub due: u64,
    pub reason: String,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FollowStatus {
    pub enabled: bool,
    pub pending: Vec<FollowReview>,
    /// Requests that a worker has not answered.
    pub asked: Vec<WorkerAsk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AskState {
    /// In the inbox. Nothing proves that the worker read it.
    Sent,
    Read,
    Answered,
    /// Another worker took the task.
    Superseded,
    Stopped,
    Exited,
}

/// Times are Unix milliseconds.
#[derive(Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkerAsk {
    pub task: u32,
    pub run: String,
    pub state: AskState,
    pub sent_at: u64,
    pub active_at: u64,
    /// It took too long, so the Coordinator goes on without the answer.
    pub late: bool,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FollowReview {
    pub task: u32,
    pub seq: u64,
    pub reviewing: bool,
    pub paused: bool,
    /// An automatic review follows without a click.
    pub waiting: bool,
    /// Why no automatic review follows, when known.
    pub reason: Option<String>,
}

/// The optional look at the open tasks of one Space. Times are Unix seconds.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LookStatus {
    pub available: bool,
    pub enabled: bool,
    pub running: bool,
    pub focus: String,
    pub next: Option<u64>,
    pub last: Option<LookResult>,
    pub offers: Vec<LookOffer>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LookResult {
    pub at: u64,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LookOffer {
    pub task: u32,
    pub revision: u64,
    pub title: String,
    pub why: String,
    pub request: String,
}

/// What the owner wants for a task whose worker no longer listens.
#[derive(Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Instruction {
    pub task: u32,
    pub request: String,
    pub text: String,
    pub generation: u64,
}

#[derive(Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LookRequest {
    pub edit: LookEdit,
}

#[derive(Debug, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LookEdit {
    Set { enabled: bool, focus: String },
    Now {},
    Dismiss { task: u32, revision: u64 },
}

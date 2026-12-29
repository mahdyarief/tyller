use super::*;
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WakeStatus {
    #[specta(optional)]
    pub follow: Option<FollowStatus>,
    #[specta(optional)]
    pub look: Option<LookStatus>,
    pub enabled: bool,
    pub hourly: u32,
    pub daily: u32,
    pub hour_used: u32,
    pub day_used: u32,
    pub paused: Option<String>,
    pub can_manage: bool,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FollowStatus {
    pub enabled: bool,
    pub pending: Vec<FollowReview>,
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

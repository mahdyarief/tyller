use super::*;
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WakeStatus {
    #[specta(optional)]
    pub follow: Option<FollowStatus>,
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
}

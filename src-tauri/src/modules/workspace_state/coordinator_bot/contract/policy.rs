use super::*;
#[derive(Debug, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "Linux-only IPC policy operations")
)]
pub enum PolicyEdit {
    List {},
    Remove {
        id: String,
    },
    Decide {
        id: String,
        choice: PolicyChoice,
    },
    Files {
        path: String,
        minutes: u32,
    },
    Recipe {
        name: String,
        program: String,
        args: Vec<String>,
        cwd: String,
        seconds: u32,
        minutes: u32,
        automatic: bool,
    },
}

#[derive(Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PolicyChoice {
    Once,
    Task,
    Deny,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRow {
    pub id: String,
    pub detail: String,
    pub remaining: u64,
    pub pending: bool,
    pub task: Option<u32>,
}

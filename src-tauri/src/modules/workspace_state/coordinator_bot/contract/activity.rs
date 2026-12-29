use super::*;
use crate::modules::workspace_state::task_list::Entry;

/// The history of one task, the oldest entry first.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskActivity {
    pub task: u32,
    pub entries: Vec<Entry>,
    /// What came before was not recorded, or is not kept any more.
    pub earlier: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Sharing {
    Full,
    WithoutNotes,
    Empty,
    EmptyWithoutMemory,
}

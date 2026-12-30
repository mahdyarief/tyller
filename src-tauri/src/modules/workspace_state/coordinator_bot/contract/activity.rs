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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub sources: Vec<TaskMessageSource>,
}

/// An address in the Space journal, never a copy of the image or its contents.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskMessageSource {
    pub entry: u32,
    pub turn: String,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Sharing {
    Full,
    WithoutNotes,
    Empty,
    EmptyWithoutMemory,
}

#[derive(Clone, Debug, Default, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskAnswer {
    pub task: u32,
    pub revision: u64,
    pub text: String,
    pub close: bool,
    /// Only the explicit start button sends the plan question's revision.
    #[specta(optional)]
    pub approve_plan_revision: Option<u64>,
    #[serde(default)]
    #[specta(optional)]
    pub images: Vec<String>,
    #[specta(optional)]
    pub choice_revision: Option<u64>,
}

/// What the owner says on an open task. It is no answer and no decision.
#[derive(Clone, Debug, Default, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskComment {
    pub task: u32,
    pub generation: u64,
    /// Chosen by the sender. A second try with it is no second comment.
    pub request: String,
    pub text: String,
    #[serde(default)]
    #[specta(optional)]
    pub images: Vec<String>,
    #[specta(optional)]
    pub choice_revision: Option<u64>,
}

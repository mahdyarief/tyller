use super::*;

/// Where the steps and the final answer of a settled reply are. Every offset
/// counts UTF-16 units in the full `text` of the same record. A record without
/// this, or with an unknown version, shows its whole text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReplyShape {
    pub version: u16,
    /// All tool starts, including those past the listed ones.
    pub total: u32,
    pub steps: Vec<ReplyStep>,
    /// Null when nothing was written after the last tool.
    pub answer: Option<ReplyRange>,
}

impl ReplyShape {
    pub const VERSION: u16 = 1;
    pub const STEPS: usize = 64;
}

/// `label` is a name the host knows, never an argument or a title.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
pub struct ReplyStep {
    pub label: String,
    /// The step started after the text before this offset.
    pub at: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
pub struct ReplyRange {
    pub start: u32,
    pub end: u32,
}

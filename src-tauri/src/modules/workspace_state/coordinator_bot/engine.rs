use super::{grant::LaunchProof, TurnKey};
use std::time::Duration;

#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "Only Unix engine adapters have a process transport"
    )
)]
pub struct Start {
    pub app: tauri::AppHandle,
    pub key: TurnKey,
    pub model: Option<String>,
    pub context: String,
    pub input: String,
    /// In-memory provider reference, never accepted over IPC or persisted.
    pub resume: Option<String>,
    pub bridge: Option<LaunchProof>,
}

#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "Only Unix engine adapters have a process transport"
    )
)]
pub enum Outcome {
    Completed,
    Interrupted,
    Failed(String),
    Uncertain,
}

#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "Only Unix engine adapters have a process transport"
    )
)]
pub enum EngineEvent {
    Started { thread: String, turn: String },
    Delta { item: String, text: String },
    FinalText { item: String, text: String },
    Ended(Outcome),
}

pub trait Adapter: Send + Sync {
    fn start(&self, request: Start) -> Result<Box<dyn Stream>, String>;
}

/// Bound each wait so Stop can preempt a silent engine. EOF without Ended is an error.
pub trait Stream: Send {
    fn next(&mut self, timeout: Duration) -> Result<Option<EngineEvent>, String>;
    fn cancel(&mut self) -> Result<(), String>;
    fn end(self: Box<Self>, timeout: Duration) -> Result<(), String>;
}

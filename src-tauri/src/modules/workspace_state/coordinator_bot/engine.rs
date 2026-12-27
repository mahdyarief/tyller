use super::{grant::LaunchProof, TurnKey};
use std::time::Duration;

pub struct Start {
    pub key: TurnKey,
    pub model: Option<String>,
    pub context: String,
    pub input: String,
    pub bridge: LaunchProof,
}

pub enum Outcome {
    Completed,
    Interrupted,
    Failed(String),
    Uncertain,
}

pub enum EngineEvent {
    Started { thread: String, turn: String },
    Delta { item: String, text: String },
    FinalText { item: String, text: String },
    Tool { name: String, summary: String },
    ApprovalDenied { operation: String },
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

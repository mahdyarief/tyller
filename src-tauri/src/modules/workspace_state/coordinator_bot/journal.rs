use super::*;
use std::path::Path;

pub enum Durability {
    Checkpoint,
    Sync,
}

pub struct Receipt {
    pub turn: String,
    pub seq: u64,
    pub duplicate: bool,
}

pub struct Recovery {
    pub generation: u64,
    pub queued: Vec<String>,
    pub uncertain: Vec<String>,
    pub read_only: bool,
}

/// One writer per Space. Assign sequence, revision and timestamp inside the writer.
pub trait Journal: Send {
    fn recover(&mut self) -> Result<Recovery, String>;
    /// Sync before returning. Reject a reused request key with a different payload.
    fn accept(
        &mut self,
        request: &str,
        text: &str,
        key: &TurnKey,
        source: &str,
        engine: ChatEngine,
        model: Option<&str>,
    ) -> Result<Receipt, String>;
    fn append(&mut self, record: ChatRecord, durability: Durability) -> Result<u64, String>;
    fn read(&self, seq: u64) -> Result<Option<ChatRecord>, String>;
    /// Exclusive cursor. None selects the newest page. Return oldest first.
    fn page(&self, before: Option<u64>) -> Result<ChatPage, String>;
    fn snapshot(&self, activation: u64) -> Result<ChatSnapshot, String>;
}

pub fn open(_workspace: &Path, _space: &SpaceKey) -> Result<Box<dyn Journal>, String> {
    Err("coordinator journal unimplemented".into())
}

pub fn remove(_workspace: &Path, _space: &SpaceKey) -> Result<(), String> {
    Err("coordinator journal removal unimplemented".into())
}

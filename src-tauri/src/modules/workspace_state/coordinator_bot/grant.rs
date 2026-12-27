use super::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadTool {
    TaskList,
    AgentList,
    AgentStatus,
}

impl ReadTool {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "task_list" => Ok(Self::TaskList),
            "agent_list" => Ok(Self::AgentList),
            "agent_status" => Ok(Self::AgentStatus),
            _ => Err("not granted".into()),
        }
    }
}

pub struct Grant {
    pub key: TurnKey,
    pub tools: Vec<ReadTool>,
    pub expires: Instant,
}

/// Only the bridge launcher consumes this value. Never serialize it into chat.
pub struct LaunchProof(Vec<u8>);
pub struct VerifiedConnection {
    key: TurnKey,
    connection: u64,
}

pub fn issue(_app: &AppHandle, _grant: Grant) -> Result<LaunchProof, String> {
    Err("bot grant issuance unimplemented".into())
}

pub fn exchange(
    _app: &AppHandle,
    _proof: &[u8],
    _connection: u64,
) -> Result<VerifiedConnection, String> {
    Err("bot bridge exchange unimplemented".into())
}

/// Supply the current host turn and operation after authenticating the socket.
pub fn check(
    _app: &AppHandle,
    _identity: &VerifiedConnection,
    _current: &TurnKey,
    _tool: ReadTool,
) -> Result<Owner, String> {
    Err("bot grant validation unimplemented".into())
}

pub fn revoke(_app: &AppHandle, _key: &TurnKey) -> Result<(), String> {
    Err("bot grant revocation unimplemented".into())
}

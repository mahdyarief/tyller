//! Private bridge socket frames. Never routed through public.call.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};

pub const READS: &[&str] = &["task_list", "agent_list", "agent_status"];
pub const DIRECT: &[&str] = &["file_read", "file_write", "recipe_run"];
pub const MEMORY: &[&str] = &[
    "memory_list",
    "memory_read",
    "memory_remember",
    "memory_update",
    "memory_forget",
    "memory_write",
];
pub const MINDMAP: &str = "mindmap_create";
pub const TOOLS: &[&str] = &[
    MINDMAP,
    "memory_list",
    "memory_read",
    "memory_remember",
    "memory_update",
    "memory_forget",
    "memory_write",
    "task_list",
    "agent_list",
    "agent_status",
    "task_create",
    "task_update",
    "agent_spawn",
    "agent_assign",
    "task_send",
    "file_read",
    "file_write",
    "recipe_run",
];
pub const MODE: &str = "TYLLER_PRIVATE_MCP";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub name: String,
    pub arguments: Value,
}

pub fn send(writer: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut frame = serde_json::to_vec(value).map_err(|_| io::ErrorKind::InvalidData)?;
    frame.push(b'\n');
    if frame.len() > crate::MAX_MESSAGE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writer.write_all(&frame)?;
    writer.flush()
}

pub fn receive<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<T> {
    let mut frame = Vec::new();
    reader
        .take(crate::MAX_MESSAGE_BYTES as u64)
        .read_until(b'\n', &mut frame)?;
    if frame.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&frame).map_err(|_| io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_claims_and_truncated_frames() {
        for mut input in [
            br#"{"name":"task_list","arguments":{}}"#.as_slice(),
            b"{\"name\":\"task_list\",\"arguments\":{},\"owner\":1}\n",
        ] {
            assert!(receive::<Call>(&mut input).is_err());
        }
        let mut buf = Vec::new();
        assert!(send(&mut buf, &"a".repeat(crate::MAX_MESSAGE_BYTES)).is_err());
        assert!(buf.is_empty());
    }
}

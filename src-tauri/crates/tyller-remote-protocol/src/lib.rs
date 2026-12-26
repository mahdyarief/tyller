//! The protocol Tyller speaks with `tyller-agent` over one byte stream (an SSH
//! session's stdio, or local pipes in tests). Pure apart from the client: no
//! Tauri, no async runtime, so the agent can link it.

pub mod bootstrap;
pub mod client;
pub mod frame;
pub mod handshake;
pub mod host;
pub mod message;
pub mod transport;

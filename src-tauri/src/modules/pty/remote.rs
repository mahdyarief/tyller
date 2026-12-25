//! Remote (SSH) transport: a real `RemoteWorkspace` client pinned to one
//! registry lease (`RemoteLease { host, generation, client }`). This
//! replaces the earlier simulated upstream (counters, canned replay,
//! never-failing writes): every operation is a wire call and every
//! failure propagates. There is NO local fallback and no local-spawn
//! code path here at all.
//!
//! Boundaries, restated for the integrator (I):
//! - [`RemoteTransport::from_lease`] takes the lease as-is: host,
//!   generation and client are pinned. Protocol v5 and capabilities
//!   `pty.v1`, `host.v1`, `host.replay`, `host.exit-memory` are required
//!   (the same gate hosted uses); a weak session fails closed at
//!   construction instead of half-working later. A lease with
//!   generation 0 (the unset local record) or an empty host is refused.
//! - The generation is pinned in the transport. Once the connection
//!   ends (`is_closed`) every operation fails closed; reconnecting
//!   means a new lease and a new transport — a mutation is never
//!   retried on the replacement connection. (Revalidation against the
//!   registry via the lease itself is I/A territory; this transport
//!   only guarantees it never silently crosses generations.)
//! - `attach` registers live events BEFORE the snapshot request (the
//!   client buffers them in the returned channel), applies the snapshot
//!   exactly once as returned to I, and credits the replayed output byte
//!   count back to the host. A snapshot that already carries `exit` is
//!   returned once with its exit info; no live exit follows it.
//! - `resize` claims the size (`pty_claim_size`): the view showing the
//!   terminal is the controller. `detach` never closes the shell;
//!   `stop` (`pty_close`) is only for validated explicit stops owned by I.
//! - Duplicate `attach` on an already-attached id is refused before any
//!   wire call (`AlreadyExists`); the view layer owns idempotent
//!   duplicate attach (it already dedups in `view.rs` today).
//! - `HostList` alone never establishes pane ownership: `list` returns
//!   wire rows only; resolving them to panes is I's job.
//!

use std::collections::HashSet;
use std::io;
use std::sync::{mpsc, Arc, Mutex};

use serde::{Deserialize, Serialize};
use specta::Type;
use tyller_remote_protocol::client::{PtyEvent as ClientPtyEvent, RemoteWorkspace};
use tyller_remote_protocol::message::{
    PtyEvent as SnapshotEvent, PtySnapshot,
};
use tyller_workspace_core::env::SshHost;

use crate::modules::remote::registry::RemoteLease;

pub const REQUIRED_PROTOCOL: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HostCapabilities {
    pub protocol: u32,
    pub supports_pty_attach: bool,
    pub supports_replay: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEndpoint {
    pub host_id: String,
    pub generation: u64,
    pub capabilities: Option<HostCapabilities>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteVerdict {
    Ready,
    Disconnected,
    ProtocolMismatch,
}

pub fn verdict(endpoint: &RemoteEndpoint) -> RemoteVerdict {
    let Some(caps) = &endpoint.capabilities else {
        return RemoteVerdict::Disconnected;
    };
    if caps.protocol != REQUIRED_PROTOCOL {
        return RemoteVerdict::ProtocolMismatch;
    }
    if caps.supports_pty_attach && caps.supports_replay {
        RemoteVerdict::Ready
    } else {
        RemoteVerdict::Disconnected
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Real remote transport pinned to one lease + generation.
pub struct RemoteTransport {
    host: SshHost,
    generation: u64,
    ws: Arc<RemoteWorkspace>,
    attached: Mutex<HashSet<u64>>,
}

impl std::fmt::Debug for RemoteTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTransport")
            .field("host", &self.host.as_str())
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl RemoteTransport {
    /// Take the registry lease as-is (host, generation and client are
    /// pinned) after the capability gate. Refuses generation 0 and an
    /// empty host; a weak session fails closed instead of half-working.
    pub fn from_lease(lease: RemoteLease) -> io::Result<Self> {
        if lease.generation == 0 {
            return Err(invalid(
                "remote lease generation 0 is the unset local record, not a connection",
            ));
        }
        if lease.host.as_str().trim().is_empty() {
            return Err(invalid("remote lease names no host"));
        }
        Self::from_parts(lease.host, lease.generation, lease.client)
    }

    /// Shared constructor: capability gate + pinned lease. Tests use it
    /// over pipe-backed workspaces; production routes via `from_lease`.
    pub(crate) fn from_parts(
        host: SshHost,
        generation: u64,
        ws: Arc<RemoteWorkspace>,
    ) -> io::Result<Self> {
        if generation == 0 {
            return Err(invalid(
                "remote generation 0 is the unset local record, not a connection",
            ));
        }
        super::hosted::require_caps(&ws)?;
        Ok(Self {
            host,
            generation,
            ws,
            attached: Mutex::new(HashSet::new()),
        })
    }

    pub fn host(&self) -> &SshHost {
        &self.host
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn check_live(&self) -> io::Result<()> {
        if self.ws.is_closed() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "remote connection generation ended; reconnect required (no silent retry)",
            ));
        }
        Ok(())
    }

    pub fn attach(
        &self,
        id: u64,
        after_seq: u64,
    ) -> io::Result<(PtySnapshot, mpsc::Receiver<ClientPtyEvent>)> {
        self.check_live()?;
        if self.attached.lock().unwrap().contains(&id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("shell {id} is already attached on this transport; detach first"),
            ));
        }
        // Register the live stream first so output produced while the
        // snapshot is in flight is buffered in the channel, never lost
        // and never duplicated into the snapshot.
        let events = self.ws.pty_attach_events(id)?;
        let snapshot = match self.ws.pty_attach(id, after_seq) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let _ = self.ws.pty_detach(id);
                return Err(error);
            }
        };
        if snapshot.id != id {
            let _ = self.ws.pty_detach(id);
            return Err(invalid(format!(
                "snapshot id {} does not match attach id {id}",
                snapshot.id
            )));
        }
        let replay_bytes: u64 = snapshot
            .events
            .iter()
            .map(|event| match event {
                SnapshotEvent::Output { bytes } => bytes.len() as u64,
                SnapshotEvent::Resize { .. } => 0,
            })
            .sum();
        if replay_bytes > 0 {
            if let Err(error) = self.ws.pty_credit(id, replay_bytes) {
                let _ = self.ws.pty_detach(id);
                return Err(error);
            }
        }
        self.attached.lock().unwrap().insert(id);
        Ok((snapshot, events))
    }

    pub fn write(&self, id: u64, bytes: &[u8]) -> io::Result<()> {
        self.check_live()?;
        self.ws.pty_write(id, bytes)
    }

    /// Stop streaming this shell to us. The shell keeps running; only
    /// an explicit validated stop (`stop`) closes it.
    pub fn detach(&self, id: u64) -> io::Result<()> {
        self.check_live()?;
        self.attached.lock().unwrap().remove(&id);
        self.ws.pty_detach(id)
    }

    pub fn stop(&self, id: u64) -> io::Result<()> {
        self.check_live()?;
        self.attached.lock().unwrap().remove(&id);
        self.ws.pty_close(id)
    }
}

#[cfg(test)]
mod tests;

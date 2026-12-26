//! Hosted transport: a real `RemoteWorkspace` client over the verified
//! local socket of a Solid host process we started (profile-specific
//! socket + `control.json`). This replaces the earlier simulated upstream
//! (counters, empty replay, never-failing writes): every operation is a
//! wire call and every failure propagates.
//!
//! Boundaries, restated for the integrator (I):
//! - [`HostedTransport::connect`] dials ONLY `endpoint.socket_path` after
//!   checking the sibling `control.json` instance equals
//!   `endpoint.instance`, and re-checks after the handshake. It never
//!   discovers a global endpoint and never starts a daemon: a missing
//!   socket is an error, not a spawn.
//! - Protocol v5 and capabilities `pty.v1`, `host.v1`, `host.replay`,
//!   `host.exit-memory` are required at connect (`Options.required`), so
//!   a weak peer fails the handshake instead of half-working later.
//! - The endpoint generation is pinned in the transport. Once the
//!   connection ends (`is_closed`) every operation fails closed; a new
//!   generation is a new `connect`, never a retry on this object.
//! - `attach` registers live events BEFORE the snapshot request (the
//!   client buffers them in the returned channel), applies the snapshot
//!   exactly once as returned to I, and credits the replayed output byte
//!   count back to the host. A snapshot that already carries `exit` is
//!   returned once with its exit info; no live exit follows it.
//! - `detach` keeps the shell alive. `stop` closes it explicitly.
//! - Duplicate `attach` on an already-attached id is refused before any
//!   wire call (`AlreadyExists`); the view layer owns idempotent
//!   duplicate attach (it already dedups in `view.rs` today).
#![cfg_attr(windows, allow(dead_code))]

#[cfg(test)]
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::Arc;
#[cfg(test)]
use std::sync::{mpsc, Mutex};

use serde::{Deserialize, Serialize};
use specta::Type;
#[cfg(unix)]
use tyller_remote_protocol::client::Options as ClientOptions;
use tyller_remote_protocol::client::RemoteWorkspace;
use tyller_remote_protocol::handshake::{
    CAP_HOST, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY, PROTOCOL_VERSION,
};
use tyller_remote_protocol::message::PtyInfo as WirePtyInfo;
#[cfg(test)]
use tyller_remote_protocol::{
    client::PtyEvent as ClientPtyEvent,
    message::{PtyEvent as SnapshotEvent, PtySnapshot},
};
#[cfg(any(unix, test))]
use tyller_workspace_core::env::WorkspaceEnv;

#[cfg(test)]
use super::hosted_ids;

/// One hosted shell as this process sees it (started time + exit code).
/// `exit = Some(-1)` means the shell exited with an unknown/absent code:
/// still exited, never mistaken for open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PtyInfo {
    pub id: u64,
    pub started_ms: u64,
    pub exit: Option<i32>,
}

impl PtyInfo {
    pub fn from_wire(info: &WirePtyInfo) -> Self {
        Self {
            id: info.id,
            started_ms: info.started_ms,
            exit: info.exit.as_ref().map(|e| e.code.unwrap_or(-1)),
        }
    }
}

/// A hosted endpoint I/z verified: which profile's socket, which
/// instance the sibling `control.json` must name, and the connection
/// generation this transport is pinned to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VerifiedEndpoint {
    pub profile: String,
    pub socket_path: String,
    pub instance: String,
    pub generation: u64,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

fn validate_endpoint(endpoint: &VerifiedEndpoint) -> io::Result<()> {
    if endpoint.profile.trim().is_empty() {
        return Err(invalid("hosted endpoint is missing its profile"));
    }
    if endpoint.socket_path.trim().is_empty() {
        return Err(invalid("hosted endpoint is missing its socket path"));
    }
    if endpoint.instance.trim().is_empty() {
        return Err(invalid("hosted endpoint is missing its instance id"));
    }
    if endpoint.generation == 0 {
        return Err(invalid(
            "hosted endpoint generation 0 is the unset local record, not a connection",
        ));
    }
    Ok(())
}

/// The `instance` field of the `control.json` next to `socket_path`.
pub fn control_instance_at(socket_path: &Path) -> io::Result<String> {
    let path = socket_path.with_file_name("control.json");
    let text = std::fs::read_to_string(&path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("hosted control file {} is unreadable: {e}", path.display()),
        )
    })?;
    #[derive(Deserialize)]
    struct Control {
        instance: String,
    }
    let control: Control = serde_json::from_str(&text)
        .map_err(|e| invalid(format!("hosted control file is malformed: {e}")))?;
    if control.instance.trim().is_empty() {
        return Err(invalid("hosted control file names no instance"));
    }
    Ok(control.instance)
}

pub fn instance_matches(endpoint: &VerifiedEndpoint, claimed: &str) -> bool {
    !claimed.is_empty() && claimed == endpoint.instance
}

/// The shells of `missing_app_ids` that are open in `listing` for this
/// endpoint's instance. Pure; kept from the simulated era because
/// reconcile still consumes it.
#[cfg(test)]
pub fn attachable(
    endpoint: &VerifiedEndpoint,
    claimed_instance: &str,
    missing_app_ids: &[u32],
    listing: &[PtyInfo],
) -> Vec<u32> {
    if !instance_matches(endpoint, claimed_instance) {
        return Vec::new();
    }
    let open: Vec<u64> = listing
        .iter()
        .filter(|info| info.exit.is_none())
        .map(|info| info.id)
        .collect();
    hosted_ids::attachable(missing_app_ids, &open)
}

/// A checked list row for reconcile: the app id is resolved through
/// [`hosted_ids::app_id`] (checked, never truncated into existence).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(test)]
pub struct PtyInfoRow {
    pub app_pty_id: u32,
    pub exited: bool,
}

/// All capabilities a hosted peer must offer, connect-time enforced.
pub(crate) fn require_caps(ws: &RemoteWorkspace) -> io::Result<()> {
    let session = ws.session();
    if session.peer.protocol != PROTOCOL_VERSION {
        return Err(unsupported(format!(
            "hosted peer speaks protocol {}, this build needs {PROTOCOL_VERSION}",
            session.peer.protocol
        )));
    }
    for cap in [CAP_PTY, CAP_HOST, CAP_HOST_REPLAY, CAP_HOST_EXIT_MEMORY] {
        if !session.has(cap) {
            return Err(unsupported(format!(
                "hosted peer lacks required capability {cap}"
            )));
        }
    }
    Ok(())
}

/// Real hosted transport pinned to one verified endpoint + generation.
pub struct HostedTransport {
    endpoint: VerifiedEndpoint,
    ws: Arc<RemoteWorkspace>,
    #[cfg(test)]
    attached: Mutex<HashSet<u64>>,
}

impl std::fmt::Debug for HostedTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostedTransport")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl HostedTransport {
    /// Dial the verified socket (never discover, never auto-start),
    /// requiring protocol v5 host capabilities, with the instance
    /// checked before dialing and again after the handshake.
    pub fn connect(endpoint: VerifiedEndpoint) -> io::Result<Self> {
        validate_endpoint(&endpoint)?;
        #[cfg(unix)]
        {
            let socket = Path::new(&endpoint.socket_path);
            let claimed = control_instance_at(socket)?;
            if !instance_matches(&endpoint, &claimed) {
                return Err(invalid(format!(
                    "hosted instance mismatch before connect: endpoint pins {:?}, control file claims {claimed:?}",
                    endpoint.instance
                )));
            }
            let stream = std::os::unix::net::UnixStream::connect(socket)?;
            let reader = stream.try_clone()?;
            let options = ClientOptions {
                required: vec![
                    CAP_PTY.to_string(),
                    CAP_HOST.to_string(),
                    CAP_HOST_REPLAY.to_string(),
                    CAP_HOST_EXIT_MEMORY.to_string(),
                ],
                ..ClientOptions::default()
            };
            let ws = RemoteWorkspace::connect(
                reader,
                stream,
                WorkspaceEnv::Local,
                vec!["/".to_string()],
                options,
            )?;
            let after = control_instance_at(socket)?;
            if !instance_matches(&endpoint, &after) {
                return Err(invalid(format!(
                    "hosted instance changed during connect: was {:?}, control file now claims {after:?}",
                    endpoint.instance
                )));
            }
            Self::build(Arc::new(ws), endpoint)
        }
        #[cfg(not(unix))]
        {
            Err(unsupported(
                "hosted transport needs a Unix socket; Windows uses the in-process fallback owned by the caller",
            ))
        }
    }

    /// Shared constructor: capability gate + pinned endpoint. Tests use
    /// it over pipe-backed workspaces; production routes via `connect`.
    pub(crate) fn build(ws: Arc<RemoteWorkspace>, endpoint: VerifiedEndpoint) -> io::Result<Self> {
        validate_endpoint(&endpoint)?;
        require_caps(&ws)?;
        Ok(Self {
            endpoint,
            ws,
            #[cfg(test)]
            attached: Mutex::new(HashSet::new()),
        })
    }

    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.endpoint.generation
    }

    fn check_live(&self) -> io::Result<()> {
        if self.ws.is_closed() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "hosted connection generation ended; reconnect required (no silent retry)",
            ));
        }
        Ok(())
    }

    pub fn list(&self) -> io::Result<Vec<WirePtyInfo>> {
        self.check_live()?;
        self.ws.host_list()
    }

    /// Checked rows for reconcile: every wire id must resolve through
    /// `hosted_ids::app_id`; an unresolvable id fails the listing closed
    /// instead of being truncated or dropped silently.
    #[cfg(test)]
    pub fn rows(&self) -> io::Result<Vec<PtyInfoRow>> {
        self.list()?
            .iter()
            .map(|info| {
                let app_pty_id = hosted_ids::app_id(info.id)
                    .map_err(|e| invalid(format!("hosted shell {}: {e}", info.id)))?;
                Ok(PtyInfoRow {
                    app_pty_id,
                    exited: info.exit.is_some(),
                })
            })
            .collect()
    }

    #[cfg(test)]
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

    #[cfg(test)]
    pub fn write(&self, id: u64, bytes: &[u8]) -> io::Result<()> {
        self.check_live()?;
        self.ws.pty_write(id, bytes)
    }

    /// Stop streaming this shell to us. The shell keeps running; only
    /// an explicit validated stop (`stop`) closes it.
    #[cfg(test)]
    pub fn detach(&self, id: u64) -> io::Result<()> {
        self.check_live()?;
        self.attached.lock().unwrap().remove(&id);
        self.ws.pty_detach(id)
    }

    #[cfg(test)]
    pub fn stop(&self, id: u64) -> io::Result<()> {
        self.check_live()?;
        self.attached.lock().unwrap().remove(&id);
        self.ws.pty_close(id)
    }
}

#[cfg(test)]
pub(super) mod tests;

/// Verified hosted reattach: inventory row must match endpoint instance AND pane.
pub(crate) fn reattach_verified(
    endpoint: &VerifiedEndpoint,
    claimed_instance: &str,
    claimed_pane: u32,
    listing: &[PtyInfo],
) -> Option<u64> {
    if !instance_matches(endpoint, claimed_instance) {
        return None;
    }
    listing
        .iter()
        .find(|r| r.id == claimed_pane as u64 && r.exit.is_none())
        .map(|r| r.id)
}

#[cfg(test)]
mod reconcile_tests;

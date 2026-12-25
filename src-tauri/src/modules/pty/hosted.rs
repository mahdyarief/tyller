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
use tyller_remote_protocol::{client::PtyEvent as ClientPtyEvent, message::{PtyEvent as SnapshotEvent, PtySnapshot}};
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
pub(super) mod tests {
    use super::*;
    use std::io::{PipeReader, PipeWriter};
    use std::time::Duration;
    use tyller_remote_protocol::client::Options;
    use tyller_remote_protocol::frame::{MAX_FRAME,read_frame, write_frame};
    use tyller_remote_protocol::handshake::{
        Hello, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_WORKSPACE,
    };
    use tyller_remote_protocol::message::{
        decode, encode, Call, Envelope, PtyExitInfo, Reply, WireError,
    };

    pub(in super::super) const HOST_CAPS: [&str; 5] = [
        CAP_WORKSPACE,
        CAP_PTY,
        CAP_HOST,
        CAP_HOST_REPLAY,
        CAP_HOST_EXIT_MEMORY,
    ];

    pub(in super::super) struct Agent {
        from_client: PipeReader,
        to_client: PipeWriter,
    }

    impl Agent {
        pub(in super::super) fn recv(&mut self) -> Envelope {
            let frame = read_frame(&mut self.from_client, MAX_FRAME).expect("client frame").expect("client frame present");
            decode(&frame).expect("client envelope")
        }

        fn send(&mut self, envelope: &Envelope) {
            write_frame(&mut self.to_client, &encode(envelope).expect("envelope"), MAX_FRAME).expect("agent frame");
        }

        fn request(&mut self) -> (u64, Call) {
            match self.recv() {
                Envelope::Request { id, call } => (id, call),
                other => panic!("expected a request, got {other:?}"),
            }
        }

        fn reply(&mut self, id: u64, result: Result<Reply, WireError>) {
            self.send(&Envelope::Response { id, result });
        }
    }

    fn endpoint() -> VerifiedEndpoint {
        VerifiedEndpoint {
            profile: "test-profile".to_string(),
            socket_path: "/nonexistent/host.sock".to_string(),
            instance: "inst-1".to_string(),
            generation: 7,
        }
    }

    fn snapshot(id: u64, sequence: u64, truncated: bool) -> PtySnapshot {
        PtySnapshot {
            id,
            sequence,
            cols: 80,
            rows: 24,
            truncated,
            events: vec![
                SnapshotEvent::Output {
                    bytes: b"hi".to_vec(),
                },
                SnapshotEvent::Resize {
                    cols: 100,
                    rows: 30,
                },
            ],
            facts: Default::default(),
            exit: None,
        }
    }

    /// Connect a real client to a scripted agent over pipes and settle
    /// the handshake + SetRoots. `required` empty lets the capability
    /// gate be exercised at `build` instead of at negotiate.
    pub(in super::super) fn connect_agent(
        caps: &[&str],
        required: &[&str],
    ) -> (Arc<RemoteWorkspace>, Agent) {
        let caps: Vec<String> = caps.iter().map(|c| c.to_string()).collect();
        let required: Vec<String> = required.iter().map(|c| c.to_string()).collect();
        let (client_read, mut agent_write) = io::pipe().unwrap();
        let (mut agent_read, client_write) = io::pipe().unwrap();
        let join = std::thread::spawn(move || {
            let hello =
                match decode(&read_frame(&mut agent_read, MAX_FRAME).expect("hello frame").expect("hello frame present")).expect("hello") {
                    Envelope::Hello(hello) => hello,
                    other => panic!("expected Hello, got {other:?}"),
                };
            let mut reply = Hello::local("fake-host", "0.0.0-test", &caps.iter().map(String::as_str).collect::<Vec<_>>());
            reply.protocol = hello.protocol;
            write_frame(&mut agent_write, &encode(&Envelope::Hello(reply)).expect("envelope"), MAX_FRAME).unwrap();
            match decode(&read_frame(&mut agent_read, MAX_FRAME).expect("setroots frame").expect("setroots frame present")).expect("setroots") {
                Envelope::Request {
                    id,
                    call: Call::SetRoots { .. },
                } => {
                    write_frame(
                        &mut agent_write,
                        &encode(&Envelope::Response {
                            id,
                            result: Ok(Reply::Unit),
                        })
                        .expect("envelope"),
                        MAX_FRAME,
                    )
                    .unwrap();
                }
                other => panic!("expected SetRoots, got {other:?}"),
            }
            Agent {
                from_client: agent_read,
                to_client: agent_write,
            }
        });
        let options = Options {
            required: required.iter().map(|c| c.to_string()).collect(),
            connect_timeout: Duration::from_secs(5),
            call_timeout: Duration::from_secs(5),
            ..Options::default()
        };
        let ws = RemoteWorkspace::connect(
            client_read,
            client_write,
            WorkspaceEnv::Local,
            vec!["/".to_string()],
            options,
        )
        .expect("negotiate");
        (Arc::new(ws), join.join().expect("agent handshake"))
    }

    fn transport(agent_caps: &[&str]) -> (HostedTransport, Agent) {
        let (ws, agent) = connect_agent(agent_caps, &[]);
        let transport = HostedTransport::build(ws, endpoint()).expect("hosted build");
        (transport, agent)
    }

    fn wire_info(id: u64, started_ms: u64, exit: Option<Option<i32>>) -> WirePtyInfo {
        WirePtyInfo {
            id,
            started_ms,
            cwd: None,
            title: None,
            agent: None,
            exit: exit.map(|code| PtyExitInfo {
                code,
                at_ms: started_ms + 10,
                reason: None,
            }),
            clients: 0,
            cols: 80,
            rows: 24,
        }
    }

    #[test]
    fn instance_mismatch_blocks_every_attach() {
        let ep = endpoint();
        let listing = vec![PtyInfo {
            id: 3,
            started_ms: 1,
            exit: None,
        }];
        assert_eq!(
            attachable(&ep, "inst-1", &[hosted_ids::app_id(3).unwrap()], &listing).len(),
            1
        );
        assert!(attachable(&ep, "inst-2", &[hosted_ids::app_id(3).unwrap()], &listing).is_empty());
        assert!(attachable(&ep, "", &[hosted_ids::app_id(3).unwrap()], &listing).is_empty());
    }

    #[test]
    fn exited_and_unlisted_shells_are_not_attachable() {
        let ep = endpoint();
        let held = hosted_ids::app_id(3).unwrap();
        let exited = hosted_ids::app_id(4).unwrap();
        let unlisted = hosted_ids::app_id(9).unwrap();
        let listing = vec![
            PtyInfo {
                id: 3,
                started_ms: 1,
                exit: None,
            },
            PtyInfo {
                id: 4,
                started_ms: 2,
                exit: Some(0),
            },
        ];
        assert_eq!(
            attachable(&ep, "inst-1", &[held, exited, unlisted], &listing),
            vec![held]
        );
        // Unknown exit code is still exited, never open.
        let mapped = PtyInfo::from_wire(&wire_info(4, 2, Some(None)));
        assert_eq!(mapped.exit, Some(-1));
    }

    #[test]
    fn hosted_list_rows_map_checked_ids() {
        let (transport, mut agent) = transport(&HOST_CAPS);
        let join = std::thread::spawn(move || {
            let (id, call) = agent.request();
            assert!(matches!(call, Call::HostList));
            agent.reply(
                id,
                Ok(Reply::HostPtys(vec![
                    wire_info(3, 100, None),
                    wire_info(4, 200, Some(None)),
                ])),
            );
            agent
        });
        let rows = transport.rows().expect("rows");
        assert_eq!(
            rows,
            vec![
                PtyInfoRow {
                    app_pty_id: hosted_ids::app_id(3).unwrap(),
                    exited: false
                },
                PtyInfoRow {
                    app_pty_id: hosted_ids::app_id(4).unwrap(),
                    exited: true
                },
            ]
        );
        let _ = join.join().expect("agent");
    }

    #[test]
    fn hosted_missing_capability_fails_closed() {
        let (ws, _agent) = connect_agent(&[CAP_WORKSPACE, CAP_PTY, CAP_HOST], &[]);
        let error = HostedTransport::build(ws, endpoint()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains(CAP_HOST_REPLAY), "{error}");
    }

    #[test]
    fn hosted_attach_applies_replay_once_and_buffers_live() {
        let (transport, mut agent) = transport(&HOST_CAPS);
        let client = {
            let transport = &transport;
            std::thread::scope(|scope| {
                let attach = scope.spawn(move || transport.attach(7, 0));
                let (id, call) = agent.request();
                match call {
                    Call::PtyAttach { id: pty, after_seq } => {
                        assert_eq!((pty, after_seq), (7, 0));
                    }
                    other => panic!("expected PtyAttach, got {other:?}"),
                }
                // Live output before the snapshot reply must land in the
                // events channel, not in the snapshot or on the floor.
                agent.send(&Envelope::PtyData {
                    id: 7,
                    seq: 10,
                    bytes: b"live".to_vec(),
                });
                agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7, 9, true))));
                match agent.recv() {
                    Envelope::PtyCredit { id: pty, bytes } => {
                        assert_eq!((pty, bytes), (7, 2), "replay bytes credited back");
                    }
                    other => panic!("expected replay credit, got {other:?}"),
                }
                attach.join().expect("attach thread").expect("attach")
            })
        };
        let (snapshot, events) = client;
        assert_eq!(snapshot.sequence, 9);
        assert!(snapshot.truncated);
        assert_eq!(snapshot.events.len(), 2);
        let live = events
            .recv_timeout(Duration::from_secs(5))
            .expect("buffered live event");
        assert_eq!(live, ClientPtyEvent::Data(b"live".to_vec()));
        // Duplicate attach is refused before any wire call.
        let error = transport.attach(7, 0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn hosted_recycled_id_error_propagates_and_detaches() {
        let (transport, mut agent) = transport(&HOST_CAPS);
        let refresher = &transport;
        let result = std::thread::scope(|scope| {
            let attach = scope.spawn(move || refresher.attach(7, 0));
            let (id, call) = agent.request();
            assert!(matches!(call, Call::PtyAttach { id: 7, .. }), "{call:?}");
            agent.reply(
                id,
                Err(WireError::Protocol("terminal 7 is not open".into())),
            );
            match agent.recv() {
                Envelope::PtyDetach { id: pty } => assert_eq!(pty, 7),
                other => panic!("expected best-effort detach, got {other:?}"),
            }
            attach.join().expect("attach thread")
        });
        let error = result.expect_err("recycled id must fail");
        assert!(error.to_string().contains("not open"), "{error}");
    }

    #[test]
    fn hosted_detach_detaches_and_stop_closes() {
        let (transport, mut agent) = transport(&HOST_CAPS);
        // Seed the attached set through a real attach.
        std::thread::scope(|scope| {
            let t = &transport;
            let attach = scope.spawn(move || t.attach(7, 0));
            let (id, _) = agent.request();
            agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7, 0, false))));
            let _credit = agent.recv();
            attach.join().expect("attach").expect("attach");
        });
        let detacher = &transport;
        std::thread::scope(|scope| {
            let detach = scope.spawn(move || detacher.detach(7));
            match agent.recv() {
                Envelope::PtyDetach { id } => assert_eq!(id, 7),
                other => panic!("expected PtyDetach, got {other:?}"),
            }
            detach.join().expect("detach").expect("detach");
        });
        let stopper = &transport;
        std::thread::scope(|scope| {
            let stop = scope.spawn(move || stopper.stop(7));
            match agent.recv() {
                Envelope::PtyClose { id } => assert_eq!(id, 7),
                other => panic!("expected PtyClose, got {other:?}"),
            }
            stop.join().expect("stop").expect("stop");
        });
    }

    #[test]
    fn hosted_exit_event_passes_through() {
        let (transport, mut agent) = transport(&HOST_CAPS);
        let events = std::thread::scope(|scope| {
            let t = &transport;
            let attach = scope.spawn(move || t.attach(7, 0));
            let (id, _) = agent.request();
            agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7, 0, false))));
            let _credit = agent.recv();
            let (_, events) = attach.join().expect("attach").expect("attach");
            agent.send(&Envelope::PtyExit {
                id: 7,
                code: Some(3),
                reason: Some("done".into()),
            });
            events
        });
        match events
            .recv_timeout(Duration::from_secs(5))
            .expect("exit event")
        {
            ClientPtyEvent::Exit { code, reason } => {
                assert_eq!(code, Some(3));
                assert_eq!(reason.as_deref(), Some("done"));
            }
            other => panic!("expected Exit, got {other:?}"),
        }
    }

    #[test]
    fn hosted_closed_generation_fails_closed() {
        let (transport, agent) = transport(&HOST_CAPS);
        drop(agent.to_client);
        // The blocked call wakes with the ended generation, and later
        // operations refuse immediately instead of retrying mutations.
        let error = transport.list().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted, "{error}");
        let write_error = transport.write(7, b"x").unwrap_err();
        assert_eq!(write_error.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(transport.generation(), 7);
    }

    #[cfg(unix)]
    #[test]
    fn hosted_instance_mismatch_before_dial_and_missing_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("host.sock");
        std::fs::write(dir.path().join("control.json"), r#"{"instance":"other"}"#).unwrap();
        let mut ep = endpoint();
        ep.socket_path = socket.to_string_lossy().into_owned();
        let error = HostedTransport::connect(ep.clone()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("before connect"), "{error}");
        // With the instance matching but no socket: dial error, and no
        // auto-start materializes a socket.
        std::fs::write(dir.path().join("control.json"), r#"{"instance":"inst-1"}"#).unwrap();
        let error = HostedTransport::connect(ep).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
        assert!(!socket.exists(), "connect must never start a daemon");
    }

    #[cfg(unix)]
    #[test]
    fn hosted_instance_change_after_connect_is_refused() {
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("host.sock");
        let control = dir.path().join("control.json");
        std::fs::write(&control, r#"{"instance":"inst-1"}"#).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        let agent_control = control.clone();
        let agent = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = stream.try_clone().unwrap();
            let mut writer = stream;
            let _hello = match decode(&read_frame(&mut reader, MAX_FRAME).expect("hello").expect("hello present")).expect("hello") {
                Envelope::Hello(hello) => hello,
                other => panic!("expected Hello, got {other:?}"),
            };
            let reply = Hello::local("fake-host", "0.0.0-test", &HOST_CAPS);
            write_frame(&mut writer, &encode(&Envelope::Hello(reply)).expect("envelope"), MAX_FRAME).unwrap();
            match decode(&read_frame(&mut reader, MAX_FRAME).expect("setroots").expect("setroots present")).expect("setroots") {
                Envelope::Request {
                    id,
                    call: Call::SetRoots { .. },
                } => {
                    // The instance flips after the handshake, before the
                    // post-connect re-check runs.
                    std::fs::write(&agent_control, r#"{"instance":"inst-2"}"#).unwrap();
                    write_frame(
                        &mut writer,
                        &encode(&Envelope::Response {
                            id,
                            result: Ok(Reply::Unit),
                        })
                        .expect("envelope"),
                        MAX_FRAME,
                    )
                    .unwrap();
                }
                other => panic!("expected SetRoots, got {other:?}"),
            }
        });
        let mut ep = endpoint();
        ep.socket_path = socket.to_string_lossy().into_owned();
        let error = HostedTransport::connect(ep).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        assert!(
            error.to_string().contains("changed during connect"),
            "{error}"
        );
        let _ = agent.join();
    }
}

/// Verified hosted reattach: inventory row must match endpoint instance AND pane.
pub(crate) fn reattach_verified(
    endpoint: &VerifiedEndpoint,
    claimed_instance: &str,
    claimed_pane: u32,
    listing: &[PtyInfo],
) -> Option<u64> {
    if !instance_matches(endpoint, claimed_instance) { return None; }
    listing.iter().find(|r| r.id == claimed_pane as u64 && r.exit.is_none()).map(|r| r.id)
}

#[cfg(test)]
mod reconcile_tests {
    use super::*;
    #[test]
    fn reattach_requires_instance_and_open_pane() {
        let endpoint = VerifiedEndpoint { profile: "p".into(), socket_path: "/s".into(), instance: "inst-1".into(), generation: 1 };
        let listing = vec![PtyInfo { id: 7, started_ms: 1, exit: None }];
        assert_eq!(reattach_verified(&endpoint, "inst-1", 7, &listing), Some(7));
        assert_eq!(reattach_verified(&endpoint, "wrong", 7, &listing), None, "instance mismatch fails closed, no ghost");
        assert_eq!(reattach_verified(&endpoint, "inst-1", 999, &listing), None, "unknown pane fails closed");
    }
}

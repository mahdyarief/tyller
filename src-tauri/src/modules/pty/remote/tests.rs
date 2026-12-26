use super::*;
use std::io::{PipeReader, PipeWriter};
use std::time::Duration;
use tyller_remote_protocol::client::Options;
use tyller_remote_protocol::frame::{read_frame, write_frame, MAX_FRAME};
use tyller_remote_protocol::handshake::{
    Hello, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_WORKSPACE,
};
use tyller_remote_protocol::message::{
    decode, encode, Call, Envelope, PtyExitInfo, Reply, WireError,
};
use tyller_workspace_core::env::WorkspaceEnv;

const HOST_CAPS: [&str; 5] = [
    CAP_WORKSPACE,
    tyller_remote_protocol::handshake::CAP_PTY,
    tyller_remote_protocol::handshake::CAP_HOST,
    CAP_HOST_REPLAY,
    CAP_HOST_EXIT_MEMORY,
];

struct Agent {
    from_client: PipeReader,
    to_client: PipeWriter,
}

impl Agent {
    fn recv(&mut self) -> Envelope {
        let frame = read_frame(&mut self.from_client, MAX_FRAME)
            .expect("client frame")
            .expect("client frame present");
        decode(&frame).expect("client envelope")
    }

    fn send(&mut self, envelope: &Envelope) {
        write_frame(
            &mut self.to_client,
            &encode(envelope).expect("envelope"),
            MAX_FRAME,
        )
        .expect("agent frame");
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

fn ep(protocol: u32, attach: bool, replay: bool) -> RemoteEndpoint {
    RemoteEndpoint {
        host_id: "ssh-synthetic".into(),
        generation: 2,
        capabilities: Some(HostCapabilities {
            protocol,
            supports_pty_attach: attach,
            supports_replay: replay,
        }),
    }
}

#[test]
fn only_v5_with_attach_and_replay_is_ready() {
    assert_eq!(verdict(&ep(5, true, true)), RemoteVerdict::Ready);
    assert_eq!(verdict(&ep(4, true, true)), RemoteVerdict::ProtocolMismatch);
    assert_eq!(verdict(&ep(5, false, true)), RemoteVerdict::Disconnected);
    let none = RemoteEndpoint {
        host_id: "x".into(),
        generation: 1,
        capabilities: None,
    };
    assert_eq!(verdict(&none), RemoteVerdict::Disconnected);
}

fn host() -> SshHost {
    "ssh-synthetic".try_into().unwrap()
}

/// Connect a real client to a scripted agent over pipes and settle
/// the handshake + SetRoots. `required` empty lets the capability
/// gate be exercised at `from_parts` instead of at negotiate.
fn connect_agent(caps: &[&str]) -> (Arc<RemoteWorkspace>, Agent) {
    let caps: Vec<String> = caps.iter().map(|c| c.to_string()).collect();
    let (client_read, mut agent_write) = io::pipe().unwrap();
    let (mut agent_read, client_write) = io::pipe().unwrap();
    let caps: Vec<String> = caps.iter().map(|c| c.to_string()).collect();
    let join = std::thread::spawn(move || {
        let hello = match decode(
            &read_frame(&mut agent_read, MAX_FRAME)
                .expect("hello frame")
                .expect("hello frame present"),
        )
        .expect("hello")
        {
            Envelope::Hello(hello) => hello,
            other => panic!("expected Hello, got {other:?}"),
        };
        let mut reply = Hello::local(
            "fake-agent",
            "0.0.0-test",
            &caps.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        reply.protocol = hello.protocol;
        write_frame(
            &mut agent_write,
            &encode(&Envelope::Hello(reply)).expect("envelope"),
            MAX_FRAME,
        )
        .unwrap();
        match decode(
            &read_frame(&mut agent_read, MAX_FRAME)
                .expect("setroots frame")
                .expect("setroots frame present"),
        )
        .expect("setroots")
        {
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

fn transport(agent_caps: &[&str]) -> (RemoteTransport, Agent) {
    let (ws, agent) = connect_agent(agent_caps);
    let transport = RemoteTransport::from_parts(host(), 9, ws).expect("remote build");
    (transport, agent)
}

fn snapshot(id: u64) -> PtySnapshot {
    PtySnapshot {
        id,
        sequence: 4,
        cols: 80,
        rows: 24,
        truncated: false,
        events: vec![SnapshotEvent::Output {
            bytes: b"hi".to_vec(),
        }],
        facts: Default::default(),
        exit: None,
    }
}

#[test]
fn remote_lease_generation_zero_is_refused() {
    let (ws, _agent) = connect_agent(&HOST_CAPS);
    let lease = RemoteLease {
        host: host(),
        generation: 0,
        client: ws,
    };
    let error = RemoteTransport::from_lease(lease).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("generation 0"), "{error}");
}

#[test]
fn remote_lease_pins_host_and_generation() {
    let (ws, _agent) = connect_agent(&HOST_CAPS);
    let lease = RemoteLease {
        host: host(),
        generation: 11,
        client: ws,
    };
    let transport = RemoteTransport::from_lease(lease).expect("lease");
    assert_eq!(transport.host().as_str(), "ssh-synthetic");
    assert_eq!(transport.generation(), 11);
}

#[test]
fn remote_capability_absence_fails_closed() {
    let (ws, _agent) = connect_agent(&[CAP_WORKSPACE]);
    let error = RemoteTransport::from_parts(host(), 2, ws).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn remote_attach_buffers_live_events_until_snapshot() {
    let (transport, mut agent) = transport(&HOST_CAPS);
    let got = std::thread::scope(|scope| {
        let t = &transport;
        let attach = scope.spawn(move || t.attach(7, 0));
        let (id, call) = agent.request();
        assert!(
            matches!(
                call,
                Call::PtyAttach {
                    id: 7,
                    after_seq: 0
                }
            ),
            "{call:?}"
        );
        // Live output before the snapshot reply must land in the
        // events channel, not in the snapshot or on the floor.
        agent.send(&Envelope::PtyData {
            id: 7,
            seq: 5,
            bytes: b"live".to_vec(),
        });
        agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7))));
        match agent.recv() {
            Envelope::PtyCredit { id: pty, bytes } => {
                assert_eq!((pty, bytes), (7, 2), "replay bytes credited back");
            }
            other => panic!("expected replay credit, got {other:?}"),
        }
        attach.join().expect("attach thread").expect("attach")
    });
    let (snapshot, events) = got;
    assert_eq!((snapshot.id, snapshot.sequence), (7, 4));
    let live = events
        .recv_timeout(Duration::from_secs(5))
        .expect("buffered live event");
    assert_eq!(live, ClientPtyEvent::Data(b"live".to_vec()));
}

#[test]
fn remote_duplicate_attach_is_refused_before_the_wire() {
    let (transport, mut agent) = transport(&HOST_CAPS);
    std::thread::scope(|scope| {
        let t = &transport;
        let attach = scope.spawn(move || t.attach(7, 0));
        let (id, _) = agent.request();
        agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7))));
        let _credit = agent.recv();
        attach.join().expect("attach").expect("attach");
    });
    let error = transport.attach(7, 0).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
}

#[test]
fn remote_detach_never_closes_and_stop_closes_once() {
    let (transport, mut agent) = transport(&HOST_CAPS);
    std::thread::scope(|scope| {
        let t = &transport;
        let attach = scope.spawn(move || t.attach(7, 0));
        let (id, _) = agent.request();
        agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7))));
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
fn remote_recycled_id_error_propagates() {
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
fn remote_failed_write_after_close_is_error() {
    let (transport, agent) = transport(&HOST_CAPS);
    drop(agent.to_client);
    // The reader notices the dropped agent writer and closes the
    // shared session; a write from then on must fail, never succeed.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let error = loop {
        match transport.write(7, b"x") {
            Ok(()) => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "write kept succeeding after the agent closed"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => break error,
        }
    };
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted, "{error}");
    assert_eq!(transport.generation(), 9);
}

#[test]
fn remote_exit_event_passes_through() {
    let (transport, mut agent) = transport(&HOST_CAPS);
    let events = std::thread::scope(|scope| {
        let t = &transport;
        let attach = scope.spawn(move || t.attach(7, 0));
        let (id, _) = agent.request();
        agent.reply(id, Ok(Reply::PtySnapshot(snapshot(7))));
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
fn remote_exited_snapshot_keeps_exit_info() {
    let (transport, mut agent) = transport(&HOST_CAPS);
    let got = std::thread::scope(|scope| {
        let t = &transport;
        let attach = scope.spawn(move || t.attach(7, 0));
        let (id, _) = agent.request();
        let mut snap = snapshot(7);
        snap.exit = Some(PtyExitInfo {
            code: Some(0),
            at_ms: 12,
            reason: None,
        });
        agent.reply(id, Ok(Reply::PtySnapshot(snap)));
        let _credit = agent.recv();
        attach.join().expect("attach").expect("attach")
    });
    assert_eq!(got.0.exit.as_ref().and_then(|e| e.code), Some(0));
}

use super::*;

/// `ENABLED` and `CONFIG` are process-wide.
pub(super) static SERIAL: Mutex<()> = Mutex::new(());

#[test]
fn set_enabled_false_returns_disabled() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let state = PtyState::default();
    let status = set_enabled(&state, false).expect("disable must not fail");
    assert!(!status.enabled);
    assert!(!enabled());
}

#[test]
fn apply_setting_records_choice_without_socket() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // Disabled setting must never create a socket or start a host.
    apply_setting(false);
    assert!(!enabled());
    apply_setting(true);
    assert!(enabled());
    apply_setting(false);
    assert!(!enabled());
}

#[test]
fn host_status_without_config_reports_unavailable() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // When no app/config is present, status must not panic.
    let status = status();
    // Either a real config resolved earlier or the unavailable reason.
    if status.reason.is_some() {
        assert!(!status.running);
        assert_eq!(status.shells, 0);
    }
}

#[test]
fn detached_without_connection_is_empty() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let state = PtyState::default();
    assert!(detached(&state).is_empty());
}

#[test]
fn set_enabled_on_with_temp_socket_fails_closed() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // Point CONFIG at a socket that no host answers; enabling must fail
    // and leave `enabled()` false.
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("host.sock");
    let config = Config {
        spec: tyller_remote_protocol::host::start::StartSpec {
            program: dir.path().join("no-such-agent"),
            log: None,
            socket: socket.clone(),
            idle_exit: Duration::from_secs(30),
            app: None,
        },
        version: "test".into(),
        #[cfg(unix)]
        sha256: None,
    };
    let _ = CONFIG.set(config);
    let state = PtyState::default();
    let result = set_enabled(&state, true);
    assert!(result.is_err(), "enabling against a dead socket must fail");
    assert!(!enabled(), "a failed start leaves terminals in-process");
    // status reflects not running
    let st = status();
    assert!(!st.running);
}

fn wire_info(id: u64, started_ms: u64) -> tyller_remote_protocol::message::PtyInfo {
    tyller_remote_protocol::message::PtyInfo {
        id,
        started_ms,
        cwd: Some("/work".into()),
        title: Some("shell".into()),
        agent: None,
        exit: None,
        clients: 0,
        cols: 80,
        rows: 24,
    }
}

struct FakeAgent {
    from_client: std::io::PipeReader,
    to_client: std::io::PipeWriter,
}

impl FakeAgent {
    fn recv(&mut self) -> tyller_remote_protocol::message::Envelope {
        use tyller_remote_protocol::frame::{read_frame, MAX_FRAME};
        let frame = read_frame(&mut self.from_client, MAX_FRAME)
            .expect("client frame")
            .expect("client frame present");
        tyller_remote_protocol::message::decode(&frame).expect("client envelope")
    }

    fn send(&mut self, envelope: &tyller_remote_protocol::message::Envelope) {
        use tyller_remote_protocol::frame::{write_frame, MAX_FRAME};
        write_frame(
            &mut self.to_client,
            &tyller_remote_protocol::message::encode(envelope).expect("envelope"),
            MAX_FRAME,
        )
        .expect("agent frame");
    }

    fn request(&mut self) -> (u64, tyller_remote_protocol::message::Call) {
        match self.recv() {
            tyller_remote_protocol::message::Envelope::Request { id, call } => (id, call),
            other => panic!("expected a request, got {other:?}"),
        }
    }

    fn reply(&mut self, id: u64, reply: tyller_remote_protocol::message::Reply) {
        self.send(&tyller_remote_protocol::message::Envelope::Response {
            id,
            result: Ok(reply),
        });
    }
}

fn fake_remote_ws(
    script: impl FnOnce(&mut FakeAgent) + Send + 'static,
) -> (Arc<RemoteWorkspace>, std::thread::JoinHandle<()>) {
    use std::io;
    use tyller_remote_protocol::client::Options;
    use tyller_remote_protocol::frame::{read_frame, write_frame, MAX_FRAME};
    use tyller_remote_protocol::handshake::{
        Hello, CAP_HOST, CAP_HOST_DETACHED, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY,
        CAP_WORKSPACE,
    };
    use tyller_remote_protocol::message::{decode, encode, Call, Envelope, Reply};

    let caps = [
        CAP_WORKSPACE,
        CAP_PTY,
        CAP_HOST,
        CAP_HOST_DETACHED,
        CAP_HOST_REPLAY,
        CAP_HOST_EXIT_MEMORY,
    ];
    let (client_read, mut agent_write) = io::pipe().unwrap();
    let (mut agent_read, client_write) = io::pipe().unwrap();
    let caps_vec: Vec<String> = caps.iter().map(|cap| cap.to_string()).collect();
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
            "fake-host",
            "0.0.0-test",
            &caps_vec.iter().map(String::as_str).collect::<Vec<_>>(),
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
        let mut agent = FakeAgent {
            from_client: agent_read,
            to_client: agent_write,
        };
        script(&mut agent);
    });
    let options = Options {
        connect_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        ..Options::default()
    };
    let ws = RemoteWorkspace::connect(
        client_read,
        client_write,
        tyller_workspace_core::env::WorkspaceEnv::Local,
        vec!["/".to_string()],
        options,
    )
    .expect("negotiate");
    (Arc::new(ws), join)
}

#[test]
fn detached_lists_host_shell_and_stop_detached_closes_exact_identity() {
    use tyller_remote_protocol::message::{Call, Reply};
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    *CONNECTION.lock().unwrap() = None;
    *TEST_INSTANCE.lock().unwrap() = None;
    let shell = wire_info(7, 1234);
    let expected = shell.clone();
    let (ws, join) = fake_remote_ws(move |agent| {
        let (id, call) = agent.request();
        assert!(matches!(call, Call::HostList));
        agent.reply(id, Reply::HostPtys(vec![expected.clone()]));
        let (id, call) = agent.request();
        assert!(matches!(call, Call::HostList));
        agent.reply(id, Reply::HostPtys(vec![expected.clone()]));
        let (id, call) = agent.request();
        match call {
            Call::PtyCloseDetached {
                id: shell_id,
                started_ms,
                instance,
            } => {
                assert_eq!(
                    (shell_id, started_ms, instance),
                    (7, 1234, "inst-test".to_string())
                );
            }
            other => panic!("expected PtyCloseDetached, got {other:?}"),
        }
        agent.reply(id, Reply::Unit);
    });
    *CONNECTION.lock().unwrap() = Some(ws);
    *TEST_INSTANCE.lock().unwrap() = Some("inst-test".into());
    let state = PtyState::default();
    let listed = detached(&state);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, 7);
    assert_eq!(listed[0].started_ms, 1234);
    let protected = HashSet::new();
    assert!(stop_detached(&state, &protected, 7, 1234, "inst-test").unwrap());
    let _ = CONNECTION.lock().unwrap().take();
    *TEST_INSTANCE.lock().unwrap() = None;
    join.join().unwrap();
}

#[test]
fn stop_detached_refuses_a_protected_shell() {
    use tyller_remote_protocol::message::{Call, Reply};
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    *CONNECTION.lock().unwrap() = None;
    *TEST_INSTANCE.lock().unwrap() = None;
    let shell = wire_info(7, 1234);
    let expected = shell.clone();
    let (ws, join) = fake_remote_ws(move |agent| {
        let (id, call) = agent.request();
        assert!(matches!(call, Call::HostList));
        agent.reply(id, Reply::HostPtys(vec![expected.clone()]));
    });
    *CONNECTION.lock().unwrap() = Some(ws);
    *TEST_INSTANCE.lock().unwrap() = Some("inst-test".into());
    let state = PtyState::default();
    let protected: HashSet<u64> = [7].into_iter().collect();
    let err = stop_detached(&state, &protected, 7, 1234, "inst-test").unwrap_err();
    assert!(err.contains("no longer detached or is in use"), "{err}");
    let _ = CONNECTION.lock().unwrap().take();
    *TEST_INSTANCE.lock().unwrap() = None;
    join.join().unwrap();
}

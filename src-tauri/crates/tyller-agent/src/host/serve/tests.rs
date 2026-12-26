use super::*;
use crate::host::HostOptions;
use std::os::unix::fs::PermissionsExt;

fn test_opts(dir: &Path) -> HostOptions {
    HostOptions {
        socket: Some(dir.join("host.sock")),
        log: Some(dir.join("host.log")),
        idle_exit: Duration::from_millis(300),
        app: None,
    }
}

#[test]
fn the_listener_creates_a_0700_dir_and_0600_socket() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    let opts = test_opts(&dir);
    let handle = std::thread::spawn({
        let opts = opts.clone();
        move || run_unix(opts)
    });
    let socket = dir.join("host.sock");
    let until = Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        assert!(Instant::now() < until, "socket never appeared");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Idle-exit with no shells and no clients ends the host.
    handle.join().unwrap().unwrap();
    assert!(!socket.exists(), "socket removed on exit");
}

#[test]
fn a_looser_existing_dir_is_tightened_to_0700() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    prepare_dir(&dir).unwrap();
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn a_refused_second_bind_surfaces_the_error() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    let opts = test_opts(&dir);
    let first = std::thread::spawn({
        let opts = opts.clone();
        move || run_unix(opts)
    });
    let socket = dir.join("host.sock");
    let until = Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    // The live socket accepts a connect, so remove_stale leaves it and
    // the second bind fails.
    let err = run_unix(opts).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
    // Cleanup: idle-exit ends the first host (300 ms grace).
    first.join().unwrap().unwrap();
}

fn connect(sock: &Path, root: &str) -> tyller_remote_protocol::client::RemoteWorkspace {
    use tyller_remote_protocol::client;
    use tyller_workspace_core::env::WorkspaceEnv;
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match std::os::unix::net::UnixStream::connect(sock) {
            Ok(s) => {
                let r = s.try_clone().unwrap();
                return client::RemoteWorkspace::connect(
                    r,
                    s,
                    WorkspaceEnv::Local,
                    vec![root.to_string()],
                    client::Options::default(),
                )
                .unwrap();
            }
            Err(_e) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("connect {}: {e}", sock.display()),
        }
    }
}

fn read_until(
    remote: &tyller_remote_protocol::client::RemoteWorkspace,
    id: u64,
    events: &std::sync::mpsc::Receiver<tyller_remote_protocol::client::PtyEvent>,
    needle: &str,
) -> String {
    use std::sync::mpsc::RecvTimeoutError;
    // Long enough for a full-suite run on a busy machine (this test runs
    // beside ~1800 others); a hung host still fails, just later.
    let until = Instant::now() + Duration::from_secs(60);
    let mut out = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(tyller_remote_protocol::client::PtyEvent::Data(bytes)) => {
                remote.pty_credit(id, bytes.len() as u64).unwrap();
                if bytes.windows(4).any(|w| w == b"\x1b[6n") {
                    let _ = remote.pty_write(id, b"\x1b[1;1R");
                }
                out.extend_from_slice(&bytes);
                let s = String::from_utf8_lossy(&out);
                if s.contains(needle) {
                    return s.into_owned();
                }
            }
            Ok(tyller_remote_protocol::client::PtyEvent::Exit { code, reason }) => {
                panic!(
                    "shell exited early code={code:?} reason={reason:?} out={}",
                    String::from_utf8_lossy(&out)
                );
            }
            Err(RecvTimeoutError::Timeout) => panic!(
                "timed out waiting for {needle:?}, got {}",
                String::from_utf8_lossy(&out)
            ),
            Err(e) => panic!("recv: {e}"),
        }
    }
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn a_shell_opened_by_one_connection_survives_and_is_attachable_over_the_socket() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    let sock = dir.join("host.sock");
    let opts = HostOptions {
        socket: Some(sock.clone()),
        log: None,
        idle_exit: Duration::from_secs(30),
        app: None,
    };
    let handle = std::thread::spawn(move || run_unix(opts));

    let root = std::env::temp_dir().to_string_lossy().into_owned();
    let c1 = connect(&sock, &root);
    let spec = tyller_remote_protocol::message::PtySpec {
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf HELLO41; read x; printf BYE41_%s $x".into(),
        ]),
        cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
        cols: 80,
        rows: 24,
        env: vec![],
        blocks: false,
    };
    let (id, _prog, events) = c1.pty_open(spec).unwrap();
    let out = read_until(&c1, id, &events, "HELLO41");
    assert!(out.contains("HELLO41"));
    drop(events);
    drop(c1); // disconnect; shell must keep running (host mode)

    let c2 = connect(&sock, &root);
    let list = c2.host_list().unwrap();
    assert!(
        list.iter().any(|p| p.id == id && p.exit.is_none()),
        "shell still live: {list:?}"
    );
    let ev2 = c2.pty_attach_events(id).unwrap();
    let snap = c2.pty_attach(id, 0).unwrap();
    assert_eq!(snap.id, id);
    let replay: String = snap
        .events
        .iter()
        .filter_map(|e| match e {
            tyller_remote_protocol::message::PtyEvent::Output { bytes } => {
                Some(String::from_utf8_lossy(bytes).into_owned())
            }
            _ => None,
        })
        .collect();
    // The replay or the live stream must carry the marker.
    if !replay.contains("HELLO41") {
        let out2 = read_until(&c2, id, &ev2, "HELLO41");
        assert!(out2.contains("HELLO41"));
    }
    c2.pty_write(id, b"ok\n").unwrap();
    let out3 = read_until(&c2, id, &ev2, "BYE41_ok");
    assert!(out3.contains("BYE41_ok"));
    c2.pty_close(id).unwrap();
    drop(c2);
    handle.join().unwrap().unwrap();
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn a_host_whose_app_is_gone_exits_on_the_grace_unless_a_shell_is_live() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    let sock = dir.join("host.sock");
    let opts = HostOptions {
        socket: Some(sock.clone()),
        log: None,
        idle_exit: Duration::from_millis(300),
        app: Some(std::path::PathBuf::from(
            "/nonexistent/tyller-installed-app",
        )),
    };
    let handle = std::thread::spawn(move || run_unix(opts));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !handle.is_finished() {
        assert!(
            std::time::Instant::now() < deadline,
            "an idle host with no app must exit"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    handle.join().unwrap().unwrap();

    // The same host, with one shell: it stays past the grace.
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    let sock = dir.join("host.sock");
    let opts = HostOptions {
        socket: Some(sock.clone()),
        log: None,
        idle_exit: Duration::from_millis(300),
        app: Some(std::path::PathBuf::from(
            "/nonexistent/tyller-installed-app",
        )),
    };
    let handle = std::thread::spawn(move || run_unix(opts));
    let root = std::env::temp_dir().to_string_lossy().into_owned();
    let c = connect(&sock, &root);
    let spec = tyller_remote_protocol::message::PtySpec {
        command: Some(vec!["/bin/sh".into(), "-c".into(), "sleep 3".into()]),
        cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
        cols: 80,
        rows: 24,
        env: vec![],
        blocks: false,
    };
    let (id, _, _events) = c.pty_open(spec).unwrap();
    std::thread::sleep(Duration::from_millis(900));
    assert!(
        sock.exists(),
        "a shell keeps the host alive even with its app gone"
    );
    c.pty_close(id).unwrap();
    drop(c);
    handle.join().unwrap().unwrap();
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn a_live_shell_keeps_the_host_alive_past_the_idle_grace() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("tyller");
    let sock = dir.join("host.sock");
    let opts = HostOptions {
        socket: Some(sock.clone()),
        log: None,
        idle_exit: Duration::from_millis(300),
        app: None,
    };
    let handle = std::thread::spawn(move || run_unix(opts));
    let root = std::env::temp_dir().to_string_lossy().into_owned();
    let c = connect(&sock, &root);
    let spec = tyller_remote_protocol::message::PtySpec {
        command: Some(vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()]),
        cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
        cols: 80,
        rows: 24,
        env: vec![],
        blocks: false,
    };
    let (id, _, _ev) = c.pty_open(spec).unwrap();
    // past the grace: host must still be alive because a shell is live.
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        sock.exists(),
        "host must not idle-exit while a shell is live"
    );
    let c2 = connect(&sock, &root);
    let list = c2.host_list().unwrap();
    assert!(list.iter().any(|p| p.id == id && p.exit.is_none()));
    c2.pty_close(id).unwrap();
    drop(c2);
    drop(c);
    // now no clients and no live shells -> exits on grace
    handle.join().unwrap().unwrap();
}

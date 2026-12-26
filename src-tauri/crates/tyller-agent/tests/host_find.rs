//! Task 4.3 from the outside: two clients racing for one socket start
//! exactly one host, and both reach it. Uses a temp socket and its own host
//! process; stops that process by pid before it ends.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tyller_agent::host::find;
use tyller_agent::host::start::StartSpec;

fn agent() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tyller-agent"))
}

fn spec(socket: &Path) -> StartSpec {
    StartSpec {
        program: agent(),
        socket: socket.to_path_buf(),
        log: None,
        idle_exit: Duration::from_secs(30),
        app: None,
    }
}

/// Processes whose command line runs a host for `socket`.
fn hosts_for(socket: &Path) -> Vec<u32> {
    let needle = socket.to_string_lossy().into_owned();
    let mut pids = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if cmdline.contains(&needle) && cmdline.contains(" host ") {
            pids.push(pid);
        }
    }
    pids
}

fn stop(pids: &[u32]) {
    for pid in pids {
        // SAFETY: a pid this test found by its own socket path; SIGTERM only.
        unsafe { libc::kill(*pid as libc::pid_t, libc::SIGTERM) };
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && pids
            .iter()
            .any(|pid| Path::new(&format!("/proc/{pid}")).exists())
    {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn two_clients_racing_start_exactly_one_host() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    let spec = spec(&socket);
    let (a, b) = std::thread::scope(|scope| {
        let first = scope.spawn(|| find::find_or_start(&spec, Duration::from_secs(10)));
        let second = scope.spawn(|| find::find_or_start(&spec, Duration::from_secs(10)));
        (first.join().unwrap(), second.join().unwrap())
    });
    let a = a.expect("the first client reaches the host");
    let b = b.expect("the second client reaches the host");
    assert!(socket.exists(), "the host is listening");

    let pids = hosts_for(&socket);
    assert_eq!(pids.len(), 1, "one host for one socket, found {pids:?}");
    assert_eq!(
        a.launched.is_some() as u8 + b.launched.is_some() as u8,
        1,
        "exactly one client started it"
    );

    // A later client finds the running host and starts nothing.
    let third = find::find_or_start(&spec, Duration::from_secs(2)).expect("connect");
    assert!(third.launched.is_none());

    drop((a, b, third));
    stop(&pids);
    assert!(hosts_for(&socket).is_empty(), "the host was stopped");
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn a_host_connection_is_checked_by_capability_not_version() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    let spec = spec(&socket);
    let (workspace, launched) =
        find::connect_workspace(&spec, Duration::from_secs(10), vec!["/".into()]).expect("connect");
    assert!(launched.is_some());
    use tyller_remote_protocol::handshake::{
        CAP_HOST, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY,
    };
    for cap in [CAP_PTY, CAP_HOST, CAP_HOST_REPLAY, CAP_HOST_EXIT_MEMORY] {
        assert!(workspace.session().has(cap), "the host offers {cap}");
    }
    let pids = hosts_for(&socket);
    drop(workspace);
    stop(&pids);
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn a_socket_that_refuses_is_replaced_by_a_fresh_host() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    // A dead socket file: bound, then the listener dropped, the file left.
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    drop(listener);
    assert!(socket.exists(), "the stale file is there");

    let spec = spec(&socket);
    let connected = find::find_or_start(&spec, Duration::from_secs(10)).expect("replaces it");
    assert!(connected.launched.is_some());
    let pids = hosts_for(&socket);
    assert_eq!(pids.len(), 1);
    drop(connected);
    stop(&pids);
}

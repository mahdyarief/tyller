//! Host mode (protocol v5): a terminal outlives the connection that opened
//! it, and another connection can attach, list it and read its tail.

use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tyller_agent::serve::{serve_with_ptys, Options};
use tyller_remote_protocol::client::{self, PtyEvent, RemoteWorkspace};
use tyller_remote_protocol::message::PtySpec;
use tyller_workspace_core::env::WorkspaceEnv;
use tyller_workspace_core::host::HostWorkspace;
use tyller_workspace_core::workspace::Workspace;

struct End {
    remote: Option<RemoteWorkspace>,
    agent: Option<JoinHandle<io::Result<()>>>,
}

fn connect_host(ptys: tyller_agent::pty::Ptys, root: &str) -> End {
    let (agent_in, to_agent) = io::pipe().unwrap();
    let (from_agent, agent_out) = io::pipe().unwrap();
    let root = root.to_string();
    let agent = thread::spawn(move || {
        let ws = Arc::new(HostWorkspace::new(WorkspaceEnv::Local));
        serve_with_ptys(
            agent_in,
            agent_out,
            ws,
            Options {
                host_mode: true,
                ..Options::default()
            },
            ptys,
        )
    });
    let remote = RemoteWorkspace::connect(
        from_agent,
        to_agent,
        WorkspaceEnv::Local,
        vec![root],
        client::Options::default(),
    )
    .unwrap();
    End {
        remote: Some(remote),
        agent: Some(agent),
    }
}

type Exit = Option<(Option<u32>, Option<String>)>;

fn read_until(
    remote: &RemoteWorkspace,
    id: u64,
    events: &mpsc::Receiver<PtyEvent>,
    done: impl Fn(&str) -> bool,
) -> (String, Exit) {
    let until = Instant::now() + Duration::from_secs(30);
    let mut out = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(PtyEvent::Data(bytes)) => {
                remote.pty_credit(id, bytes.len() as u64).unwrap();
                if bytes.windows(4).any(|w| w == b"\x1b[6n") {
                    let _ = remote.pty_write(id, b"\x1b[1;1R");
                }
                out.extend_from_slice(&bytes);
                let recent = &out[out.len().saturating_sub(bytes.len() + 64 * 1024)..];
                if done(&String::from_utf8_lossy(recent)) {
                    return (String::from_utf8_lossy(&out).into_owned(), None);
                }
            }
            Ok(PtyEvent::Exit { code, reason }) => {
                return (
                    String::from_utf8_lossy(&out).into_owned(),
                    Some((code, reason)),
                )
            }
            Err(RecvTimeoutError::Timeout) => {
                panic!("timed out; so far: {}", String::from_utf8_lossy(&out))
            }
            Err(RecvTimeoutError::Disconnected) => panic!("channel closed without exit"),
        }
    }
}

#[cfg(windows)]
fn run(script: &str) -> Vec<String> {
    vec!["cmd.exe".into(), "/d".into(), "/c".into(), script.into()]
}
#[cfg(unix)]
fn run(script: &str) -> Vec<String> {
    vec!["/bin/sh".into(), "-c".into(), script.into()]
}
#[cfg(windows)]
fn interactive() -> Vec<String> {
    vec!["cmd.exe".into(), "/d".into(), "/q".into(), "/k".into()]
}
#[cfg(unix)]
fn interactive() -> Vec<String> {
    vec!["/bin/sh".into(), "-i".into()]
}

#[test]
fn a_dropped_connection_leaves_its_shell_running_and_the_next_connection_can_list_and_attach_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = HostWorkspace::new(WorkspaceEnv::Local);
    let root = host.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let ptys = tyller_agent::pty::Ptys::host();

    let mut c1 = connect_host(ptys.clone(), &root);
    let (id, _program, events1) = {
        let remote = c1.remote.as_ref().unwrap();
        let spec = PtySpec {
            cwd: Some(root.clone()),
            cols: 80,
            rows: 24,
            command: Some(interactive()),
            env: vec![],
            blocks: false,
        };
        remote.pty_open(spec).unwrap()
    };
    let remote1 = c1.remote.as_ref().unwrap();
    remote1.pty_write(id, b"echo round-one\r").unwrap();
    let (out, exit) = read_until(remote1, id, &events1, |s| s.contains("round-one"));
    assert!(exit.is_none(), "{out:?}");
    drop(events1);
    drop(c1.remote.take()); // drop the connection
    c1.agent.take().unwrap().join().unwrap().unwrap(); // agent loop ends (detached)

    // Shell still there.
    let mut c2 = connect_host(ptys.clone(), &root);
    let remote2 = c2.remote.as_ref().unwrap();
    let list = remote2.host_list().unwrap();
    let info = list.iter().find(|p| p.id == id).expect("shell listed");
    assert!(info.exit.is_none(), "still running");

    let events2 = remote2.pty_attach_events(id).unwrap();
    let snapshot = remote2.pty_attach(id, 0).unwrap();
    assert_eq!(snapshot.id, id);
    assert!(snapshot.exit.is_none());
    // The tail is in the snapshot's events (or arrives live); send a marker and
    // see it, proving the same shell is alive.
    remote2.pty_write(id, b"echo round-two\r").unwrap();
    let (out2, exit2) = read_until(remote2, id, &events2, |s| s.contains("round-two"));
    assert!(exit2.is_none(), "{out2:?}");

    // Clean up: close the shell.
    remote2.pty_close(id).unwrap();
    let (_, exit3) = read_until(remote2, id, &events2, |_| false);
    assert!(exit3.is_some());
    drop(c2.remote.take());
    c2.agent.take().unwrap().join().unwrap().unwrap();
}

#[test]
fn an_exited_shell_stays_listable_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let host = HostWorkspace::new(WorkspaceEnv::Local);
    let root = host.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let ptys = tyller_agent::pty::Ptys::host();

    let mut c1 = connect_host(ptys.clone(), &root);
    let remote1 = c1.remote.as_ref().unwrap();
    let (id, _p, events) = remote1
        .pty_open(PtySpec {
            cwd: Some(root.clone()),
            cols: 80,
            rows: 24,
            command: Some(run("exit 7")),
            env: vec![],
            blocks: false,
        })
        .unwrap();
    let (_, exit) = read_until(remote1, id, &events, |_| false);
    assert_eq!(exit.as_ref().and_then(|(c, _)| *c), Some(7));
    drop(events);
    drop(c1.remote.take());
    c1.agent.take().unwrap().join().unwrap().unwrap();

    let mut c2 = connect_host(ptys.clone(), &root);
    let remote2 = c2.remote.as_ref().unwrap();
    let list = remote2.host_list().unwrap();
    let info = list
        .iter()
        .find(|p| p.id == id)
        .expect("exited shell listed");
    let ex = info.exit.as_ref().expect("exit recorded");
    assert_eq!(ex.code, Some(7));

    let events2 = remote2.pty_attach_events(id).unwrap();
    let snap = remote2.pty_attach(id, 0).unwrap();
    assert!(snap.exit.is_some());
    // No live exit follows for an already-exited shell.
    assert!(matches!(
        events2.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout)
    ));
    drop(c2.remote.take());
    c2.agent.take().unwrap().join().unwrap().unwrap();
}

#[test]
fn detach_and_reattach_survive_until_explicit_close() {
    let dir = tempfile::tempdir().unwrap();
    let host = HostWorkspace::new(WorkspaceEnv::Local);
    let root = host.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let ptys = tyller_agent::pty::Ptys::host();

    let mut c1 = connect_host(ptys.clone(), &root);
    let remote1 = c1.remote.as_ref().unwrap();
    let (id, _p, events1) = remote1
        .pty_open(PtySpec {
            cwd: Some(root.clone()),
            cols: 80,
            rows: 24,
            command: Some(interactive()),
            env: vec![],
            blocks: false,
        })
        .unwrap();
    let (_, exit) = read_until(remote1, id, &events1, |s| !s.is_empty());
    assert!(exit.is_none());
    drop(events1);
    remote1.pty_detach(id).unwrap();
    remote1.pty_detach(id).unwrap();

    // Detached is not closed: the shell is still listed as running, and a
    // later connection can attach and drive it.
    let mut c2 = connect_host(ptys.clone(), &root);
    let remote2 = c2.remote.as_ref().unwrap();
    let list = remote2.host_list().unwrap();
    let info = list
        .iter()
        .find(|p| p.id == id)
        .expect("detached shell listed");
    assert!(info.exit.is_none(), "a detach must not end the shell");

    let events2 = remote2.pty_attach_events(id).unwrap();
    let snap = remote2.pty_attach(id, 0).unwrap();
    assert!(snap.exit.is_none());
    assert!(!snap.truncated || !snap.events.is_empty());
    remote2.pty_close(id).unwrap();
    let (_, exit2) = read_until(remote2, id, &events2, |_| false);
    assert!(exit2.is_some(), "explicit close ends the shell");

    drop(c1.remote.take());
    c1.agent.take().unwrap().join().unwrap().unwrap();
    drop(c2.remote.take());
    c2.agent.take().unwrap().join().unwrap().unwrap();
}

#[test]
fn the_second_client_size_changes_nothing_until_it_claims_or_types() {
    let dir = tempfile::tempdir().unwrap();
    let host = HostWorkspace::new(WorkspaceEnv::Local);
    let root = host.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let ptys = tyller_agent::pty::Ptys::host();

    let mut c1 = connect_host(ptys.clone(), &root);
    let remote1 = c1.remote.as_ref().unwrap();
    let (id, _p, _events1) = remote1
        .pty_open(PtySpec {
            cwd: Some(root.clone()),
            cols: 80,
            rows: 24,
            command: Some(interactive()),
            env: vec![],
            blocks: false,
        })
        .unwrap();

    let mut c2 = connect_host(ptys.clone(), &root);
    let remote2 = c2.remote.as_ref().unwrap();

    // c1 is controller (it opened the shell, at 80x24). c2 claims explicitly.
    let claim = remote2.pty_claim_size(id, 133, 41).unwrap();
    assert!(claim.applied);
    assert_eq!((claim.cols, claim.rows), (133, 41));

    // c1 (no longer controller) resize is ignored; size stays 133x41.
    remote1.pty_resize(id, 90, 30).unwrap();
    let held = remote2.pty_claim_size(id, 133, 41).unwrap();
    assert!(held.applied);
    assert_eq!((held.cols, held.rows), (133, 41));

    // Typing claims: c1 types, now its resize applies.
    remote1.pty_write(id, b"echo hi\r").unwrap();
    remote1.pty_resize(id, 90, 30).unwrap();
    // c2 claims the size it shows and takes control back at 90x30.
    let now = remote2.pty_claim_size(id, 90, 30).unwrap();
    assert!(now.applied);
    assert_eq!((now.cols, now.rows), (90, 30));

    // Detach the controller (c2 via detach) leaves the next claim available.
    remote2.pty_detach(id).unwrap();
    let after = remote1.pty_claim_size(id, 70, 20).unwrap();
    assert!(after.applied);
    assert_eq!((after.cols, after.rows), (70, 20));

    // a_detached_controller_leaves_the_next_claim_available, again:
    remote1.pty_detach(id).unwrap();
    let again = remote2.pty_claim_size(id, 60, 18).unwrap();
    assert!(again.applied);
    assert_eq!((again.cols, again.rows), (60, 18));

    remote2.pty_close(id).unwrap();
    drop(c1.remote.take());
    c1.agent.take().unwrap().join().unwrap().unwrap();
    drop(c2.remote.take());
    c2.agent.take().unwrap().join().unwrap().unwrap();
}

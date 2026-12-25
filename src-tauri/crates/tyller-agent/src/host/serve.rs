//! The host listener (Unix): 0700 directory, 0600 socket, peer-uid check,
//! one shared `Ptys::host()` across connections. Runs until the idle
//! watcher fires or the listener fails; connections end when the client
//! hangs up, and their shells keep running (protocol v5).

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use tyller_workspace_core::env::WorkspaceEnv;
use tyller_workspace_core::host::HostWorkspace;

use crate::host::control;
use crate::host::peer;
use crate::host::{current_uid, note, HostOptions};
use crate::pty::Ptys;
use crate::serve::{serve_with_ptys, Options};

/// Poll for the listener accepting and the idle watcher checking.
const POLL: Duration = Duration::from_millis(200);

/// True when the shared set has at least one shell that has not exited
/// (exited stays listable but does not keep the host alive alone).
fn has_live_shell(ptys: &Ptys) -> bool {
    ptys.list().iter().any(|p| p.exit.is_none())
}

/// Runs the host until idle-exit fires or the listener breaks.
///
/// Setup order is the security order: runtime dir (0700, owner-checked),
/// stale socket replaced, bind, chmod 0600. A socket path that is a live
/// host's socket fails the bind -- the find-or-start lock of Task 4.3 is
/// what keeps two hosts from racing; here a second host simply errors.
pub fn run_unix(opts: HostOptions) -> io::Result<()> {
    let socket = opts.socket_path();
    let dir = opts.runtime_dir();
    prepare_dir(&dir)?;
    remove_stale(&socket);
    let listener = UnixListener::bind(&socket).map_err(|e| {
        io::Error::new(e.kind(), format!("bind {}: {e}", socket.display()))
    })?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
        .map_err(|e| io::Error::new(e.kind(), format!("chmod {}: {e}", socket.display())))?;
    listener.set_nonblocking(true)?;

    let log = opts.log.as_deref().and_then(super::open_log);
    let mut logw = log;
    let mut write_log = |line: &str| {
        note(line);
        if let Some(f) = logw.as_mut() {
            let _ = writeln!(f, "{line}");
            let _ = f.flush();
        }
    };
    write_log(&format!(
        "listening on {} (pid {}, instance host)",
        socket.display(),
        std::process::id()
    ));

    if let Some(app) = &opts.app {
        // Uninstalling leaves no hook behind on AppImage and macOS; the
        // idle rule is what stops the host then. Say what started it.
        write_log(&format!(
            "started by {} ({})",
            app.display(),
            if app.exists() { "present" } else { "not found" }
        ));
    }
    // The control endpoint belongs to the host now: a shell that outlives
    // the app must not call a port the app used to own. Its socket is
    // removed with the host's; the descriptor names it for `tyller-cli`.
    let ptys = Ptys::host();
    let control = control::Control::new();
    let control_socket = opts.control_socket_path();
    let descriptor = opts.descriptor_path();
    let _ = fs::remove_file(&control_socket);
    let control_listener = control::listen(&control_socket, control.clone()).map_err(|e| {
        io::Error::new(e.kind(), format!("bind control {}: {e}", control_socket.display()))
    })?;
    if let Err(error) = control::write_descriptor_with(
        &descriptor,
        &control_socket,
        control.token(),
        ptys.instance_id(),
    ) {
        write_log(&format!("cannot write {}: {error}", descriptor.display()));
    }

    let ws = Arc::new(HostWorkspace::new(WorkspaceEnv::Local));
    let stop = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let idle_since: Arc<std::sync::Mutex<Option<Instant>>> =
        Arc::new(std::sync::Mutex::new(None));
    // Client threads report when they end so the idle watcher can notice
    // the last client leaving.
    let (ended_tx, ended_rx) = mpsc::channel::<()>();

    let watcher = {
        let ptys = ptys.clone();
        let idle_since = idle_since.clone();
        let stop = stop.clone();
        let grace = opts.idle_exit;
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(POLL);
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if grace.is_zero() {
                    *idle_since.lock().unwrap() = None;
                    continue;
                }
                let busy = has_live_shell(&ptys);
                let mut since = idle_since.lock().unwrap();
                match (*since, busy) {
                    (None, false) => *since = Some(Instant::now()),
                    (Some(t), false) if t.elapsed() >= grace => {
                        drop(since);
                        stop.store(true, Ordering::Relaxed);
                        let _ = done_tx.send(());
                        return;
                    }
                    (_, true) => *since = None,
                    _ => {}
                }
            }
        })
    };

    let mut connections: Vec<std::thread::JoinHandle<()>> = Vec::new();
    let mut result: io::Result<()> = Ok(());
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                // On macOS an accepted socket inherits O_NONBLOCK from the listener.
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                *idle_since.lock().unwrap() = None;
                match peer::peer_uid(&stream) {
                    Ok(uid) if peer::is_own_peer(uid, current_uid()) => {
                        let ptys = ptys.clone();
                        let ws = ws.clone();
                        let ended = ended_tx.clone();
                        connections.push(std::thread::spawn(move || {
                            let _ = serve_one(stream, ptys, ws);
                            let _ = ended.send(());
                        }));
                    }
                    Ok(uid) => {
                        write_log(&format!(
                            "refused peer uid {uid} (host uid {}): dropped, not answered",
                            current_uid()
                        ));
                        drop(stream);
                    }
                    Err(error) => {
                        write_log(&format!("refused peer, credentials unreadable: {error}"));
                        drop(stream);
                    }
                }
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                if done_rx.try_recv().is_ok() {
                    break;
                }
                // Reap ended clients so the vector does not grow forever.
                while ended_rx.try_recv().is_ok() {}
                connections.retain(|h| !h.is_finished());
                std::thread::sleep(POLL);
            }
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }

    stop.store(true, Ordering::Relaxed);
    let _ = watcher.join();
    // Connections are detached clients: their serve threads end when the
    // client hangs up. Do not block shutdown on a client that rows away
    // slowly -- drop the joins; the process exit reaps them. But close our
    // shells so a shutdown does not leave orphans *we* started silently:
    // shells the app opened outlive a *connection*, not the host process.
    ptys.close_all("the host is exiting");
    drop(connections);
    drop(listener);
    drop(control_listener);
    let _ = fs::remove_file(&socket);
    let _ = fs::remove_file(&control_socket);
    let _ = fs::remove_file(&descriptor);
    result
}

fn serve_one(
    stream: UnixStream,
    ptys: Ptys,
    ws: Arc<HostWorkspace>,
) -> io::Result<()> {
    let options = Options {
        host_mode: true,
        ..Options::default()
    };
    let (reader, writer) = {
        let r = stream.try_clone()?;
        (r, stream)
    };
    serve_with_ptys(reader, writer, ws, options, ptys)
}

/// Creates `dir` 0700 if missing, fixes its mode if we own it looser, and
/// refuses a directory owned by someone else.
fn prepare_dir(dir: &Path) -> io::Result<()> {
    match fs::metadata(dir) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err(io::Error::new(io::ErrorKind::NotADirectory,
                    format!("{} is not a directory", dir.display())));
            }
            if meta.uid() != current_uid() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied,
                    format!("{} is not owned by uid {}", dir.display(), current_uid())));
            }
            if meta.permissions().mode() & 0o077 != 0 {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        }
        Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        }
        Err(e) => Err(e),
    }
}

/// Unlinks a stale socket file. A live host's socket refuses nothing --
/// `UnixStream::connect` succeeds against it -- so a failed connect means
/// the file is stale. A non-socket file at the path is left alone (the
/// bind will fail and say so).
fn remove_stale(socket: &Path) {
    if !socket.exists() {
        return;
    }
    let is_socket = fs::metadata(socket)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false);
    if !is_socket {
        return;
    }
    if UnixStream::connect(socket).is_err() {
        let _ = fs::remove_file(socket);
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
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
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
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
                        r, s, WorkspaceEnv::Local, vec![root.to_string()], client::Options::default(),
                    ).unwrap();
                }
                Err(_e) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("connect {}: {e}", sock.display()),
            }
        }
    }

    fn read_until(remote: &tyller_remote_protocol::client::RemoteWorkspace, id: u64,
        events: &std::sync::mpsc::Receiver<tyller_remote_protocol::client::PtyEvent>,
        needle: &str) -> String {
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
                    if bytes.windows(4).any(|w| w == b"\x1b[6n") { let _ = remote.pty_write(id, b"\x1b[1;1R"); }
                    out.extend_from_slice(&bytes);
                    let s = String::from_utf8_lossy(&out);
                    if s.contains(needle) { return s.into_owned(); }
                }
                Ok(tyller_remote_protocol::client::PtyEvent::Exit { code, reason }) => {
                    panic!("shell exited early code={code:?} reason={reason:?} out={}", String::from_utf8_lossy(&out));
                }
                Err(RecvTimeoutError::Timeout) => panic!("timed out waiting for {needle:?}, got {}", String::from_utf8_lossy(&out)),
                Err(e) => panic!("recv: {e}"),
            }
        }
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet")]
    fn a_shell_opened_by_one_connection_survives_and_is_attachable_over_the_socket() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("tyller");
        let sock = dir.join("host.sock");
        let opts = HostOptions { socket: Some(sock.clone()), log: None, idle_exit: Duration::from_secs(30), app: None };
        let handle = std::thread::spawn(move || run_unix(opts));

        let root = std::env::temp_dir().to_string_lossy().into_owned();
        let c1 = connect(&sock, &root);
        let spec = tyller_remote_protocol::message::PtySpec {
            command: Some(vec!["/bin/sh".into(), "-c".into(),
                "printf HELLO41; read x; printf BYE41_%s $x".into()]),
            cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
            cols: 80, rows: 24, env: vec![], blocks: false,
        };
        let (id, _prog, events) = c1.pty_open(spec).unwrap();
        let out = read_until(&c1, id, &events, "HELLO41");
        assert!(out.contains("HELLO41"));
        drop(events);
        drop(c1); // disconnect; shell must keep running (host mode)

        let c2 = connect(&sock, &root);
        let list = c2.host_list().unwrap();
        assert!(list.iter().any(|p| p.id == id && p.exit.is_none()), "shell still live: {list:?}");
        let ev2 = c2.pty_attach_events(id).unwrap();
        let snap = c2.pty_attach(id, 0).unwrap();
        assert_eq!(snap.id, id);
        let replay: String = snap.events.iter().filter_map(|e| match e {
            tyller_remote_protocol::message::PtyEvent::Output { bytes } => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        }).collect();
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
    #[cfg_attr(target_os = "macos", ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet")]
    fn a_host_whose_app_is_gone_exits_on_the_grace_unless_a_shell_is_live() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("tyller");
        let sock = dir.join("host.sock");
        let opts = HostOptions {
            socket: Some(sock.clone()),
            log: None,
            idle_exit: Duration::from_millis(300),
            app: Some(std::path::PathBuf::from("/nonexistent/tyller-installed-app")),
        };
        let handle = std::thread::spawn(move || run_unix(opts));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() {
            assert!(std::time::Instant::now() < deadline, "an idle host with no app must exit");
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
            app: Some(std::path::PathBuf::from("/nonexistent/tyller-installed-app")),
        };
        let handle = std::thread::spawn(move || run_unix(opts));
        let root = std::env::temp_dir().to_string_lossy().into_owned();
        let c = connect(&sock, &root);
        let spec = tyller_remote_protocol::message::PtySpec {
            command: Some(vec!["/bin/sh".into(), "-c".into(), "sleep 3".into()]),
            cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
            cols: 80, rows: 24, env: vec![], blocks: false,
        };
        let (id, _, _events) = c.pty_open(spec).unwrap();
        std::thread::sleep(Duration::from_millis(900));
        assert!(sock.exists(), "a shell keeps the host alive even with its app gone");
        c.pty_close(id).unwrap();
        drop(c);
        handle.join().unwrap().unwrap();
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet")]
    fn a_live_shell_keeps_the_host_alive_past_the_idle_grace() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("tyller");
        let sock = dir.join("host.sock");
        let opts = HostOptions { socket: Some(sock.clone()), log: None, idle_exit: Duration::from_millis(300), app: None };
        let handle = std::thread::spawn(move || run_unix(opts));
        let root = std::env::temp_dir().to_string_lossy().into_owned();
        let c = connect(&sock, &root);
        let spec = tyller_remote_protocol::message::PtySpec {
            command: Some(vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()]),
            cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
            cols: 80, rows: 24, env: vec![], blocks: false,
        };
        let (id, _, _ev) = c.pty_open(spec).unwrap();
        // past the grace: host must still be alive because a shell is live.
        std::thread::sleep(Duration::from_millis(800));
        assert!(sock.exists(), "host must not idle-exit while a shell is live");
        let c2 = connect(&sock, &root);
        let list = c2.host_list().unwrap();
        assert!(list.iter().any(|p| p.id == id && p.exit.is_none()));
        c2.pty_close(id).unwrap();
        drop(c2); drop(c);
        // now no clients and no live shells -> exits on grace
        handle.join().unwrap().unwrap();
    }
}

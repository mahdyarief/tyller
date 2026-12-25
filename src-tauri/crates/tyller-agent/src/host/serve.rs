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
mod tests;

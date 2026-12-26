//! Finding the host, or starting exactly one (Task 4.3).
//!
//! The client connects to the socket. If nothing is there it takes
//! `host.lock` next to it (`flock`, exclusive), looks again -- a client that
//! waited for the lock may find the winner's socket -- and only then starts
//! a host with [`start`]. It waits a bounded time for the socket to accept,
//! so a host that fails to start is an error the app can report instead of a
//! hang.
//!
//! The lock is never held by the host itself: it exists only long enough to
//! decide who starts. Prune (Task 4.5) takes the same lock so it cannot
//! remove a directory a host is about to run from.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::client::{Options, RemoteWorkspace};
use crate::handshake::{CAP_HOST, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY};
use tyller_workspace_core::env::WorkspaceEnv;

use crate::host::start::{self, Launched, StartSpec};

/// How long a client waits for a just-started host's socket.
pub const WAIT: Duration = Duration::from_secs(5);
/// How often that wait looks again.
const POLL: Duration = Duration::from_millis(25);

/// An exclusive `flock` on `host.lock`, released on drop (or process end).
pub struct Lock(File);

impl Lock {
    /// Creates the file 0600 if needed and waits for the lock.
    pub fn acquire(path: &Path) -> io::Result<Lock> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        // SAFETY: flock on a file this struct owns; it blocks until the
        // other holder is done and returns 0 or an errno.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Lock(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: same fd; the lock is ours. A failure here is harmless:
        // the file closes right after, which drops the lock too.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// A live connection, and whether this call is the one that started the
/// host (which the app records in `started`).
pub struct Connected {
    pub stream: UnixStream,
    pub launched: Option<Launched>,
}

/// `host.lock` in the socket's directory.
pub fn lock_path(socket: &Path) -> PathBuf {
    socket
        .parent()
        .map(|dir| dir.join("host.lock"))
        .unwrap_or_else(|| PathBuf::from("host.lock"))
}

/// Connects, or starts the host once and connects. A socket that exists but
/// refuses (a host that crashed) is treated as absent: [`start`] replaces
/// it (`remove_stale`). Anything else -- a permission error, a path that is
/// not a socket -- is returned as it is.
pub fn find_or_start(spec: &StartSpec, wait: Duration) -> io::Result<Connected> {
    match UnixStream::connect(&spec.socket) {
        Ok(stream) => {
            return Ok(Connected {
                stream,
                launched: None,
            })
        }
        Err(error) if absent(&error) => {}
        Err(error) => return Err(error),
    }
    let _lock = Lock::acquire(&lock_path(&spec.socket))?;
    // Another client may have started it while this one waited.
    if let Ok(stream) = UnixStream::connect(&spec.socket) {
        return Ok(Connected {
            stream,
            launched: None,
        });
    }
    let launched = start::start(spec)?;
    let deadline = Instant::now() + wait;
    loop {
        match UnixStream::connect(&spec.socket) {
            Ok(stream) => {
                return Ok(Connected {
                    stream,
                    launched: Some(launched),
                })
            }
            Err(error) if absent(&error) => {}
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "the host did not open {} within {}s (started as {launched:?})",
                    spec.socket.display(),
                    wait.as_secs()
                ),
            ));
        }
        std::thread::sleep(POLL);
    }
}

/// Connects to the host as a workspace client, starting it if needed.
///
/// The check is by capability, not by version (Task 4.8): this side requires
/// `host.v1`, the replay sequence (`host.replay`), exit memory and terminals,
/// so a host from the previous release keeps serving after an app update,
/// while a host too old to attach is refused with its missing capability
/// named. `workspace.v1` comes with the protocol itself.
pub fn connect_workspace(
    spec: &StartSpec,
    wait: Duration,
    roots: Vec<String>,
) -> io::Result<(RemoteWorkspace, Option<Launched>)> {
    let Connected { stream, launched } = find_or_start(spec, wait)?;
    let reader = stream.try_clone()?;
    let options = Options {
        program: "tyller".into(),
        version: String::new(),
        required: vec![
            CAP_PTY.into(),
            CAP_HOST.into(),
            CAP_HOST_REPLAY.into(),
            CAP_HOST_EXIT_MEMORY.into(),
        ],
        ..Options::default()
    };
    let workspace = RemoteWorkspace::connect(reader, stream, WorkspaceEnv::Local, roots, options)?;
    Ok((workspace, launched))
}

/// Connects to an already-running host and never starts or replaces it.
pub fn connect_workspace_existing(
    spec: &StartSpec,
    roots: Vec<String>,
) -> io::Result<RemoteWorkspace> {
    let stream = UnixStream::connect(&spec.socket)?;
    let reader = stream.try_clone()?;
    let options = Options {
        program: "tyller".into(),
        version: String::new(),
        required: vec![
            CAP_PTY.into(),
            CAP_HOST.into(),
            CAP_HOST_REPLAY.into(),
            CAP_HOST_EXIT_MEMORY.into(),
        ],
        ..Options::default()
    };
    RemoteWorkspace::connect(reader, stream, WorkspaceEnv::Local, roots, options)
}

/// Whether the error means "nothing is listening here", the two cases where
/// starting a host is the right answer.
fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_lock_lives_next_to_the_socket() {
        assert_eq!(
            lock_path(Path::new("/run/user/1000/tyller/host.sock")),
            PathBuf::from("/run/user/1000/tyller/host.lock")
        );
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
    )]
    fn a_program_that_cannot_run_is_an_error_not_a_hang() {
        use crate::host::start::StartSpec;
        let dir = tempfile::tempdir().unwrap();
        let spec = StartSpec {
            program: PathBuf::from("/nonexistent/tyller-agent"),
            socket: dir.path().join("host.sock"),
            log: None,
            idle_exit: Duration::from_secs(30),
            app: None,
        };
        // The wait is what a caller bounds: the app reports the reason and
        // opens the terminal in-process (Task 5.4).
        let error = match find_or_start(&spec, Duration::from_millis(300)) {
            Ok(_) => panic!("a host that cannot run must not appear"),
            Err(error) => error,
        };
        // `setsid` fails at once with NotFound; a user manager that accepts
        // the unit and then cannot exec it shows up as the bounded wait.
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::TimedOut
            ),
            "{error}"
        );
    }

    #[test]
    fn the_lock_is_exclusive_and_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.lock");
        let first = Lock::acquire(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        drop(first);
        // Would block forever if the drop did not release it.
        let _second = Lock::acquire(&path).unwrap();
    }
}

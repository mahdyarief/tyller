//! `tyller-agent host`: the per-user process that owns terminals past a
//! connection (Phase 4, Task 4.1).
//!
//! The host listens on a Unix socket in a 0700 runtime directory, the socket
//! itself is 0600, and every peer's uid must equal the host's own
//! (`SO_PEERCRED` on Linux, `LOCAL_PEERCRED` on macOS). A refused peer is
//! logged and dropped, never answered. There is no TCP anywhere: this
//! socket is full shell access.
//!
//! One `Ptys::host()` set is shared by every connection, so a shell
//! outlives the connection that opened it (protocol v5). The protocol
//! machinery is `serve_with_ptys` with `host_mode`; this module only owns
//! the listener, the peer check, an idle watcher, and the log.
//!
//! Platform scope: the socket server is Unix here. Windows (named pipe
//! with a current-user security descriptor) is not written yet (plan Task
//! 5.5); on Windows this module reports the socket unsupported instead of
//! silently listening on something else.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the host waits with no clients and no live shells before
/// exiting (10 minutes, same constant as the exited-shell memory).
/// `--idle-exit <secs>` overrides it; 0 disables the idle exit.
pub const IDLE_EXIT_GRACE: Duration = Duration::from_secs(600);

/// Rotated log: the live file plus one copy named `host.log.1`.
const ROTATED: &str = "host.log.1";
/// Rotate the log once it passes this many bytes.
pub const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Options for `tyller-agent host`.
#[derive(Clone, Debug)]
pub struct HostOptions {
    pub socket: Option<PathBuf>,
    pub log: Option<PathBuf>,
    pub idle_exit: Duration,
    /// The app that started this host, when the starter names it (Task 4.7).
    /// An uninstall that leaves no hook behind (AppImage, macOS) is covered
    /// by the idle rule; this is what the log and `started` say it was.
    pub app: Option<PathBuf>,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            socket: None,
            log: None,
            idle_exit: IDLE_EXIT_GRACE,
            app: None,
        }
    }
}

/// Parses `--socket <path>`, `--log <path>`, `--idle-exit <secs>` after the
/// `host` subcommand. Unknown or malformed arguments are an error, never
/// silently ignored: a host must not start somewhere other than asked.
pub fn parse_args(args: &[String]) -> Result<HostOptions, String> {
    let mut opts = HostOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" => {
                opts.socket = Some(PathBuf::from(take(args, i, "--socket")?));
                i += 2;
            }
            "--log" => {
                opts.log = Some(PathBuf::from(take(args, i, "--log")?));
                i += 2;
            }
            "--idle-exit" => {
                let value = take(args, i, "--idle-exit")?;
                let secs: u64 = value
                    .parse()
                    .map_err(|_| format!("--idle-exit {value:?} is not a number of seconds"))?;
                opts.idle_exit = Duration::from_secs(secs);
                i += 2;
            }
            "--app" => {
                opts.app = Some(PathBuf::from(take(args, i, "--app")?));
                i += 2;
            }
            "--import" => {
                return Err("--import is a Phase 7 handoff and is refused today".to_string())
            }
            other => return Err(format!("unknown host argument {other:?}")),
        }
    }
    Ok(opts)
}

fn take(args: &[String], i: usize, what: &str) -> Result<String, String> {
    args.get(i + 1)
        .cloned()
        .ok_or_else(|| format!("{what} needs a value"))
}

impl HostOptions {
    pub fn socket_path(&self) -> PathBuf {
        match &self.socket {
            Some(p) => p.clone(),
            None => runtime_dir().join("host.sock"),
        }
    }
    pub fn runtime_dir(&self) -> PathBuf {
        self.socket_path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }
    /// The lock file next to the socket (Task 4.3's find-or-start lock).
    pub fn lock_path(&self) -> PathBuf {
        self.runtime_dir().join("host.lock")
    }
    /// The control endpoint next to the socket (Task 4.4): shells and hooks
    /// call this, not a port in the app.
    pub fn control_socket_path(&self) -> PathBuf {
        self.runtime_dir().join("control.sock")
    }
    /// What `tyller-cli` and the app read to find the control endpoint.
    pub fn descriptor_path(&self) -> PathBuf {
        self.runtime_dir().join("control.json")
    }
}

pub use tyller_remote_protocol::host::current_uid;

pub(crate) fn note(message: &str) {
    eprintln!("tyller-agent host: {message}");
}

/// Opens (creating if needed) the log file, rotating it first when past
/// [`LOG_MAX_BYTES`]: old file becomes `host.log.1`. `None` when it could
/// not be opened (host still runs; the note on stderr says why).
pub fn open_log(path: &Path) -> Option<std::fs::File> {
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            note(&format!(
                "cannot create log directory {}: {error}",
                parent.display()
            ));
            return None;
        }
    }
    let rotated = path.with_file_name(ROTATED);
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() >= LOG_MAX_BYTES {
            let _ = std::fs::remove_file(&rotated);
            if let Err(error) = std::fs::rename(path, &rotated) {
                note(&format!("cannot rotate log {}: {error}", path.display()));
            }
        }
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(file) => Some(file),
        Err(error) => {
            note(&format!("cannot open log {}: {error}", path.display()));
            None
        }
    }
}

#[cfg(unix)]
pub use serve::run_unix as run;

#[cfg(not(unix))]
pub fn run(_opts: HostOptions) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the host socket is Unix-only in this build (no Windows named pipe yet)",
    ))
}

#[cfg(unix)]
pub mod control;
pub use tyller_remote_protocol::host::runtime_dir;
#[cfg(unix)]
pub use tyller_remote_protocol::host::{env, find, start};
#[cfg(unix)]
pub(crate) mod peer;
#[cfg(unix)]
pub(crate) mod serve;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_args_parse_socket_log_and_idle_exit() {
        let opts = parse_args(&[
            "--socket".into(),
            "/run/user/1000/tyller/host.sock".into(),
            "--log".into(),
            "/run/user/1000/tyller/host.log".into(),
            "--idle-exit".into(),
            "5".into(),
        ])
        .unwrap();
        assert_eq!(opts.idle_exit, Duration::from_secs(5));
        assert_eq!(
            opts.socket_path(),
            PathBuf::from("/run/user/1000/tyller/host.sock")
        );
        assert_eq!(opts.app, None);
        assert_eq!(
            opts.lock_path(),
            PathBuf::from("/run/user/1000/tyller/host.lock")
        );
    }
    #[test]
    fn host_args_default_to_ten_minute_grace() {
        let opts = parse_args(&[]).unwrap();
        assert_eq!(opts.idle_exit, IDLE_EXIT_GRACE);
        assert!(opts.socket_path().ends_with("host.sock"));
    }
    #[test]
    fn host_args_record_the_app_that_started_it() {
        let opts = parse_args(&["--app".into(), "/opt/Tyller/tyller".into()]).unwrap();
        assert_eq!(opts.app, Some(PathBuf::from("/opt/Tyller/tyller")));
        assert!(parse_args(&["--app".into()]).is_err());
    }

    #[test]
    fn host_args_refuse_import_and_unknown_arguments() {
        assert!(parse_args(&["--import".into(), "x".into(), "y".into()]).is_err());
        assert!(parse_args(&["--bogus".into()]).is_err());
        assert!(parse_args(&["--socket".into()]).is_err());
        assert!(parse_args(&["--idle-exit".into(), "soon".into()]).is_err());
    }
    #[test]
    fn a_log_past_the_cap_rotates_to_host_log_1() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("host.log");
        std::fs::write(&log, vec![b'x'; (LOG_MAX_BYTES + 1) as usize]).unwrap();
        drop(open_log(&log).expect("log opens"));
        assert_eq!(
            std::fs::metadata(dir.path().join(ROTATED)).unwrap().len(),
            LOG_MAX_BYTES + 1
        );
        assert_eq!(std::fs::read(&log).unwrap(), b"");
    }
    #[test]
    fn a_small_log_is_appended_not_rotated() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("host.log");
        std::fs::write(&log, b"old\n").unwrap();
        drop(open_log(&log).unwrap());
        assert_eq!(std::fs::read(&log).unwrap(), b"old\n");
        assert!(!dir.path().join(ROTATED).exists());
    }
}

//! Starting the host so it outlives whoever started it (Task 4.2).
//!
//! A host in the app's own control group dies with the app or with
//! `systemctl --user restart tyller-remote`. So the starter hands the host to
//! something longer-lived than itself:
//!
//! - Linux with systemd: `systemd-run --user` puts it in a transient unit of
//!   its own, named after its socket, and exits. The host is the unit's main
//!   process, not our child.
//! - Linux without a user manager (containers, musl distros): `setsid` with
//!   stdio on `/dev/null`, so no terminal and no process group ties it.
//! - macOS: a one-shot launchd job (written, not built, not run here).
//! - Windows: `CREATE_BREAKAWAY_FROM_JOB | DETACHED_PROCESS` (written, not
//!   built, not run here).
//!
//! The unit name is derived from the socket path, so one socket has one
//! host, and a test's temp socket never collides with the real one.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// What a caller must tell `start`.
#[derive(Clone, Debug)]
pub struct StartSpec {
    /// The agent binary to run, already copied out of the install location.
    pub program: PathBuf,
    pub socket: PathBuf,
    pub log: Option<PathBuf>,
    /// Passed as `--idle-exit`.
    pub idle_exit: Duration,
    /// The app binary that started the host, passed as `--app`, so a host
    /// whose uninstall left no hook behind can say what it was (Task 4.7).
    pub app: Option<PathBuf>,
}

impl StartSpec {
    /// The arguments after the binary's path.
    pub fn args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["host".into()];
        args.push("--socket".into());
        args.push(self.socket.clone().into_os_string());
        if let Some(log) = &self.log {
            args.push("--log".into());
            args.push(log.clone().into_os_string());
        }
        args.push("--idle-exit".into());
        args.push(self.idle_exit.as_secs().to_string().into());
        if let Some(app) = &self.app {
            args.push("--app".into());
            args.push(app.clone().into_os_string());
        }
        args
    }

    /// A stable name for this socket's transient unit.
    pub fn unit_name(&self) -> String {
        format!(
            "tyller-host-{:012x}",
            fnv1a(self.socket.as_os_str().to_string_lossy().as_bytes())
        )
    }
}

/// How the host was started, which the caller records (`started` JSON) and
/// the report says out loud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launched {
    /// A transient user unit; the unit, not a pid, is what to stop.
    Systemd { unit: String },
    /// A session leader of its own; its pid is only for the record.
    Detached { pid: u32 },
}

/// 64-bit FNV-1a; only ever used to name a unit.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

/// Whether a user manager can take the host. A session bus alone is not
/// enough: `systemd-run --user` talks to `$XDG_RUNTIME_DIR/systemd/private`,
/// which is what is checked, so a container without a user manager falls
/// back to `setsid` instead of failing.
pub fn systemd_available() -> bool {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .map(|dir| dir.join("systemd/private").exists())
        .unwrap_or(false)
}

/// The `systemd-run` invocation for `spec`, split so a test can read it.
pub fn systemd_command(spec: &StartSpec) -> (OsString, Vec<OsString>) {
    let unit = spec.unit_name();
    let mut args: Vec<OsString> = vec![
        "--user".into(),
        "--unit".into(),
        unit.into(),
        // Unload the unit when it exits, so a stopped host leaves no name.
        "--collect".into(),
        "--quiet".into(),
        "--property=Type=exec".into(),
        // The unit's cgroup holds only the host; stopping the unit stops the
        // host on purpose, stopping anything else does not.
        "--property=KillMode=mixed".into(),
        "--".into(),
    ];
    args.push(spec.program.clone().into_os_string());
    args.extend(spec.args());
    ("systemd-run".into(), args)
}

/// Starts the host and returns once it has been handed off. It does not
/// wait for the socket: `find_or_start` does, bounded.
pub fn start(spec: &StartSpec) -> io::Result<Launched> {
    #[cfg(target_os = "linux")]
    {
        if systemd_available() {
            let (program, args) = systemd_command(spec);
            // The unit inherits this command's environment, so the scrub
            // happens here: no APPDIR or LD_LIBRARY_PATH reaches a shell.
            let mut command = Command::new(program);
            command
                .args(args)
                .env_clear()
                .envs(crate::host::env::scrub_current());
            let status = command.status()?;
            if status.success() {
                return Ok(Launched::Systemd {
                    unit: spec.unit_name(),
                });
            }
            // Fall through to setsid: a user manager that refuses is not a
            // reason to leave the user without a host.
        }
        setsid(spec)
    }
    #[cfg(target_os = "macos")]
    {
        // Written, not built, not run on this machine.
        launchd(spec)
    }
    #[cfg(target_os = "windows")]
    {
        // Written, not built, not run on this machine.
        breakaway(spec)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("no way to start a host on {}", std::env::consts::OS),
        ))
    }
}

#[cfg(target_os = "linux")]
fn setsid(spec: &StartSpec) -> io::Result<Launched> {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new(&spec.program);
    command.args(spec.args());
    command.env_clear().envs(crate::host::env::scrub_current());
    command.stdin(std::process::Stdio::null());
    command.stdout(std::process::Stdio::null());
    command.stderr(std::process::Stdio::null());
    // SAFETY: `setsid` is async-signal-safe and touches nothing of ours
    // between fork and exec except making this process a session leader.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    Ok(Launched::Detached { pid: child.id() })
}

#[cfg(target_os = "macos")]
fn launchd(spec: &StartSpec) -> io::Result<Launched> {
    // Written, not built, not run: `launchctl submit` runs the host as a
    // job of the user's launchd, which is not this process's child and does
    // not end when the app quits.
    let label = spec.unit_name();
    let mut command = Command::new("launchctl");
    command.args(["submit", "-l", &label, "-p", "--"]);
    command.arg(&spec.program);
    command.args(spec.args());
    let status = command.status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "launchctl submit exited with {status}"
        )));
    }
    Ok(Launched::Systemd { unit: label })
}

#[cfg(target_os = "windows")]
fn breakaway(spec: &StartSpec) -> io::Result<Launched> {
    // Written, not built, not run: a job object would kill the host when the
    // app quits, so break away from it and detach from the console.
    use std::os::windows::process::CommandExt;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let child = Command::new(&spec.program)
        .args(spec.args())
        .creation_flags(CREATE_BREAKAWAY_FROM_JOB | DETACHED_PROCESS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(Launched::Detached { pid: child.id() })
}

/// The unit name a socket maps to; public for the stop path and tests.
pub fn unit_for(socket: &Path) -> String {
    format!(
        "tyller-host-{:012x}",
        fnv1a(socket.as_os_str().to_string_lossy().as_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(socket: &str) -> StartSpec {
        StartSpec {
            program: PathBuf::from("/data/tyller/host/0.9.9/tyller-agent"),
            socket: PathBuf::from(socket),
            log: Some(PathBuf::from("/data/tyller/host/host.log")),
            idle_exit: Duration::from_secs(600),
            app: None,
        }
    }

    #[test]
    fn host_arguments_carry_the_socket_the_log_and_the_grace() {
        let args: Vec<String> = spec("/run/user/1000/tyller/host.sock")
            .args()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "host",
                "--socket",
                "/run/user/1000/tyller/host.sock",
                "--log",
                "/data/tyller/host/host.log",
                "--idle-exit",
                "600",
            ]
        );
    }

    #[test]
    fn without_a_log_the_flag_is_absent() {
        let mut spec = spec("/tmp/x/host.sock");
        spec.log = None;
        let args: Vec<String> = spec
            .args()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            ["host", "--socket", "/tmp/x/host.sock", "--idle-exit", "600"]
        );
    }

    #[test]
    fn the_app_that_started_the_host_is_named_on_its_command_line() {
        let mut spec = spec("/run/user/1000/tyller/host.sock");
        spec.app = Some(PathBuf::from("/opt/Tyller.AppImage"));
        let args: Vec<String> = spec
            .args()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let at = args.iter().position(|a| a == "--app").expect("--app");
        assert_eq!(args[at + 1], "/opt/Tyller.AppImage");
    }

    #[test]
    fn the_systemd_command_hands_the_unit_its_own_process() {
        let spec = spec("/run/user/1000/tyller/host.sock");
        let (program, args) = systemd_command(&spec);
        let args: Vec<String> = args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(program, "systemd-run");
        assert_eq!(args[0], "--user");
        assert_eq!(args[1], "--unit");
        assert_eq!(args[2], spec.unit_name());
        assert!(args.contains(&"--collect".to_string()));
        assert!(args.contains(&"--property=Type=exec".to_string()));
        let separator = args
            .iter()
            .position(|a| a == "--")
            .expect("-- separates the unit from the command");
        assert_eq!(args[separator + 1], "/data/tyller/host/0.9.9/tyller-agent");
        assert_eq!(args[separator + 2], "host");
        assert_eq!(args.last().unwrap(), "600");
    }

    #[test]
    fn one_socket_one_unit_and_different_sockets_differ() {
        let a = unit_for(Path::new("/run/user/1000/tyller/host.sock"));
        let b = unit_for(Path::new("/run/user/1000/tyller/host.sock"));
        let c = unit_for(Path::new("/tmp/other/host.sock"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("tyller-host-"));
        assert!(a.len() <= 64, "a unit name stays short: {a}");
    }
}

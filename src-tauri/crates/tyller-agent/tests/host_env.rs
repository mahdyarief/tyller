//! Task 4.6 from the outside: a host started with a launcher's environment
//! spawns shells that have none of it. The host here is a child of this
//! test with an explicitly scrubbed environment (the same list `start`
//! uses), a temp socket, and a shell that prints its own `/proc/self/environ`.

#![cfg(unix)]

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tyller_agent::host::env::scrub;
use tyller_remote_protocol::client::{Options, PtyEvent, RemoteWorkspace};
use tyller_remote_protocol::message::PtySpec;
use tyller_workspace_core::env::WorkspaceEnv;

fn pairs(items: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    items
        .iter()
        .map(|(k, v)| (OsString::from(*k), OsString::from(*v)))
        .collect()
}

struct Host {
    child: Child,
    socket: PathBuf,
}

impl Host {
    fn start(dir: &Path) -> Host {
        let socket = dir.join("host.sock");
        let source = pairs(&[
            ("HOME", "/home/ada"),
            ("USER", "dy"),
            ("LOGNAME", "dy"),
            ("PATH", "/tmp/.mount_Tyller9/usr/bin:/usr/bin:/bin"),
            ("LANG", "C.UTF-8"),
            ("SHELL", "/bin/sh"),
            ("APPDIR", "/tmp/.mount_Tyller9"),
            ("APPIMAGE", "/home/ada/Tyller.AppImage"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_Tyller9/usr/lib"),
            ("GDK_BACKEND", "wayland"),
            ("TYLLER_CONTROL_ADDR", "127.0.0.1:9"),
        ]);
        let child = Command::new(env!("CARGO_BIN_EXE_tyller-agent"))
            .args([
                "host",
                "--socket",
                socket.to_str().unwrap(),
                "--idle-exit",
                "30",
            ])
            .env_clear()
            .envs(scrub(&source))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the host starts");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "the host never listened");
            std::thread::sleep(Duration::from_millis(20));
        }
        Host { child, socket }
    }

    fn connect(&self) -> RemoteWorkspace {
        let stream = std::os::unix::net::UnixStream::connect(&self.socket).expect("connect");
        let reader = stream.try_clone().unwrap();
        RemoteWorkspace::connect(
            reader,
            stream,
            WorkspaceEnv::Local,
            vec!["/".into()],
            Options::default(),
        )
        .expect("handshake")
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn environment_of(ws: &RemoteWorkspace) -> String {
    let (id, _program, rx) = ws
        .pty_open(PtySpec {
            cwd: None,
            cols: 80,
            rows: 24,
            command: Some(vec![
                "sh".into(),
                "-c".into(),
                "tr '\\0' '\\n' < /proc/self/environ".into(),
            ]),
            env: vec![("TYLLER_TEST_MARK".into(), "yes".into())],
            blocks: false,
        })
        .expect("the shell runs");
    let mut out = Vec::new();
    while let Ok(PtyEvent::Data(bytes)) = rx.recv_timeout(Duration::from_secs(10)) {
        let len = bytes.len() as u64;
        out.extend_from_slice(&bytes);
        ws.pty_credit(id, len).unwrap();
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn a_shell_of_a_scrubbed_host_has_no_launcher_variables() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let ws = host.connect();
    let env = environment_of(&ws);
    assert!(
        env.contains("HOME=/home/ada"),
        "the user's HOME stays:\n{env}"
    );
    assert!(
        env.contains("TYLLER_TEST_MARK=yes"),
        "the client's PtySpec.env arrives:\n{env}"
    );
    assert!(
        env.contains("PATH=/usr/bin:/bin"),
        "the bundle left PATH:\n{env}"
    );
    for dropped in [
        "APPDIR=",
        "APPIMAGE=",
        "LD_LIBRARY_PATH=",
        "GDK_BACKEND=",
        "TYLLER_CONTROL_ADDR=",
    ] {
        assert!(
            !env.contains(dropped),
            "{dropped} reached the shell:\n{env}"
        );
    }
    assert!(
        !env.contains("/.mount_"),
        "an AppImage mount reached the shell:\n{env}"
    );
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "the host socket path is used on Linux; on macOS the host has no proven starter yet"
)]
fn the_hosts_own_environment_is_what_the_shell_inherits() {
    // A second test for the same property from the other side: only the
    // scrubbed list was given to the host, so that is all a shell can see.
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let ws = host.connect();
    let mut reader = std::fs::File::open(format!("/proc/{}/environ", host.child.id())).unwrap();
    let mut own = Vec::new();
    reader.read_to_end(&mut own).unwrap();
    let own = String::from_utf8_lossy(&own).replace('\0', "\n");
    assert!(
        !own.contains("APPDIR="),
        "the host itself carries APPDIR:\n{own}"
    );
    assert!(
        !own.contains("LD_LIBRARY_PATH="),
        "the host itself carries LD_LIBRARY_PATH:\n{own}"
    );
    drop(ws);
}

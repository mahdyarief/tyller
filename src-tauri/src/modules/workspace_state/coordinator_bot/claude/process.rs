use super::super::{codex::launcher::Bridge, engine::EngineEvent};
use super::{protocol::Protocol, Stream, UNAVAILABLE};
use std::{
    io::{ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const BROKEN: &str = "engine_transport";
const LIMIT: usize = 256 * 1024;

// The isolated supervisor provides this relay and maps only the already authenticated
// pipes to it. The CLI has no host environment or authority to choose another server.
// --bare suppresses OAuth but still loads built-in plugins on 2.1.358.
// This profile requires a verified isolated home and a private relay.
const SETTINGS: &str = r#"{"disableAllHooks":true,"autoMemoryEnabled":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-flag-gate@builtin":false,"cc-plugin-flag@builtin":false,"cc-plugin-verbs@builtin":false}}"#;
const MCP: &str = r#"{"mcpServers":{"tyller":{"command":"tyller-bridge","args":[]}}}"#;

fn duplicate(pipe: impl AsRawFd) -> Result<OwnedFd, String> {
    let fd = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
    if fd < 0 {
        return Err(UNAVAILABLE.into());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
fn nonblocking(pipe: &impl AsRawFd) -> Result<(), String> {
    let fd = pipe.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(BROKEN.into());
        }
    }
    Ok(())
}

pub(in super::super) fn launch(
    program: &Path,
    dir: tempfile::TempDir,
    mut bridge: Bridge,
    model: Option<String>,
    context: String,
    input: String,
    resume: Option<String>,
) -> Result<Box<dyn Stream>, String> {
    if !program.is_absolute()
        || !dir.path().is_absolute()
        || dir
            .path()
            .read_dir()
            .map_err(|_| UNAVAILABLE)?
            .next()
            .is_some()
    {
        return Err(UNAVAILABLE.into());
    }
    let read = duplicate(bridge.0.stdout.take().ok_or(UNAVAILABLE)?)?;
    let write = duplicate(bridge.0.stdin.take().ok_or(UNAVAILABLE)?)?;
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .current_dir(dir.path())
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-p",
            "--disable-slash-commands",
            "--settings",
            SETTINGS,
            "--verbose",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--no-session-persistence",
            "--setting-sources",
            "",
            "--tools",
            "",
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--strict-mcp-config",
            "--mcp-config",
            MCP,
            "--allowedTools",
        ])
        .args(
            tyller_control_protocol::bot::TOOLS
                .iter()
                .map(|name| format!("mcp__tyller__{name}")),
        );
    // Never put a session reference in argv. The supervisor has mounted exactly
    // one matching private transcript, or none for a fresh turn.
    if resume.is_some() {
        cmd.arg("--continue");
    }
    if let Some(model) = model {
        if model.starts_with('-') || !crate::modules::agent_adapters::valid_model(&model) {
            return Err(UNAVAILABLE.into());
        }
        cmd.args(["--model", &model]);
    }
    // Only async-signal-safe descriptor operations in the child.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(read.as_raw_fd(), 3) < 0 || libc::dup2(write.as_raw_fd(), 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let input = serde_json::to_vec(&serde_json::json!({"context":context,"user":input}))
        .map_err(|_| BROKEN)?;
    let child = cmd.spawn().map_err(|_| UNAVAILABLE)?;
    let session = Session {
        child,
        _dir: dir,
        _bridge: bridge,
        input,
        offset: 0,
        output: Vec::new(),
        protocol: Protocol::new(resume),
        started: Instant::now(),
    };
    nonblocking(session.child.stdin.as_ref().unwrap())?;
    nonblocking(session.child.stdout.as_ref().unwrap())?;
    Ok(Box::new(session))
}

struct Session {
    child: Child,
    _dir: tempfile::TempDir,
    _bridge: Bridge,
    input: Vec<u8>,
    offset: usize,
    output: Vec<u8>,
    protocol: Protocol,
    started: Instant,
}
impl Session {
    fn step(&mut self) -> Result<bool, String> {
        if let Some(stdin) = self.child.stdin.as_mut() {
            match stdin.write(&self.input[self.offset..]) {
                Ok(0) => return Err(BROKEN.into()),
                Ok(n) => self.offset += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(_) => return Err(BROKEN.into()),
            }
            if self.offset == self.input.len() {
                self.child.stdin.take();
            }
        }
        if let Some(end) = self.output.iter().position(|&b| b == b'\n') {
            if end > LIMIT {
                return Err(BROKEN.into());
            }
            let frame = serde_json::from_slice(&self.output[..end]).map_err(|_| BROKEN)?;
            self.output.drain(..=end);
            self.protocol.frame(frame)?;
            return Ok(true);
        }
        if self.output.len() > LIMIT {
            return Err(BROKEN.into());
        }
        let mut buf = [0; 16384];
        match self.child.stdout.as_mut().unwrap().read(&mut buf) {
            Ok(0) => Err(BROKEN.into()),
            Ok(n) => {
                self.output.extend_from_slice(&buf[..n]);
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(false),
            _ => Err(BROKEN.into()),
        }
    }
    fn kill(&mut self) {
        // Keep the group leader unreaped until the group signal.
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
    }
}
impl Stream for Session {
    fn next(&mut self, timeout: Duration) -> Result<Option<EngineEvent>, String> {
        let until = Instant::now() + timeout;
        loop {
            if let Some(event) = self.protocol.events.pop_front() {
                return Ok(Some(event));
            }
            if self.started.elapsed() > Duration::from_secs(600) {
                return Err(BROKEN.into());
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            if !self.step()? {
                std::thread::sleep(Duration::from_millis(2))
            }
        }
    }
    fn cancel(&mut self) -> Result<(), String> {
        self.kill();
        Ok(())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        drop(self);
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
        let _ = self.child.wait();
    }
}

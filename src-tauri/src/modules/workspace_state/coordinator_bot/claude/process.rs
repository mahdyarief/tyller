use super::super::codex::launcher::Bridge;
use super::super::engine::{EngineEvent, Prompt, SILENCE};
use super::super::{
    instructions::{Instructions, Slot},
    ChatEngine,
};
use super::{protocol::Protocol, Stream, UNAVAILABLE};
use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const BROKEN: &str = "engine_transport";
const LIMIT: usize = 256 * 1024;
const CONTROL_LIMIT: usize = 4 * 1024 * 1024;

fn control_prefix(mut line: &[u8]) -> bool {
    for token in [
        b"{".as_slice(),
        br#""type""#,
        b":",
        br#""control_response""#,
    ] {
        let Some(rest) = line.trim_ascii_start().strip_prefix(token) else {
            return false;
        };
        line = rest;
    }
    true
}

// The isolated supervisor provides this relay and maps only the already authenticated
// pipes to it. The CLI has no host environment or authority to choose another server.
// --bare suppresses OAuth but still loads built-in plugins on 2.1.358.
// This profile requires a verified isolated home and a private relay.
const SETTINGS: &str = r#"{"disableAllHooks":true,"autoMemoryEnabled":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-flag-gate@builtin":false,"cc-plugin-flag@builtin":false,"cc-plugin-verbs@builtin":false}}"#;
const MCP: &str = r#"{"mcpServers":{"tyller":{"command":"tyller-bridge","args":[]}}}"#;

/// Added to the default system prompt. Both CLIs document it.
pub(in super::super) static SLOT: Slot = Slot::File("--append-system-prompt-file");

pub(in super::super) const FLAGS: &[&str] = &[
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
];

#[cfg(any(test, all(target_os = "linux", target_arch = "x86_64")))]
pub(in super::super) const OPEN_FLAGS: &[&str] = &[
    "-p",
    "--disable-slash-commands",
    "--provider",
    "anthropic",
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
    "--strict-mcp-config",
    "--mcp-config",
    MCP,
    "--allowedTools",
];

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
    bridge: Option<Bridge>,
    model: Option<String>,
    context: String,
    input: Prompt,
    resume: Option<String>,
) -> Result<Box<dyn Stream>, String> {
    spawn(
        program, dir, bridge, model, context, input, resume, FLAGS, false,
    )
}

#[cfg(any(test, all(target_os = "linux", target_arch = "x86_64")))]
pub(in super::super) fn launch_open(
    program: &Path,
    dir: tempfile::TempDir,
    bridge: Option<Bridge>,
    model: Option<String>,
    context: String,
    input: Prompt,
) -> Result<Box<dyn Stream>, String> {
    spawn(
        program, dir, bridge, model, context, input, None, OPEN_FLAGS, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn(
    program: &Path,
    dir: tempfile::TempDir,
    mut bridge: Option<Bridge>,
    model: Option<String>,
    context: String,
    input: Prompt,
    resume: Option<String>,
    flags: &[&str],
    open: bool,
) -> Result<Box<dyn Stream>, String> {
    let work = if program == dir.path().join("supervisor") {
        dir.path().join("work")
    } else {
        dir.path().to_owned()
    };
    if !program.is_absolute()
        || !dir.path().is_absolute()
        || work.read_dir().map_err(|_| UNAVAILABLE)?.next().is_some()
    {
        return Err(UNAVAILABLE.into());
    }
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .current_dir(work)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let chat_only = bridge.is_none();
    if let Some(b) = &mut bridge {
        b.attach(&mut cmd)?;
        cmd.args(flags)
            .args(super::super::policy::bridge_tools().map(|name| format!("mcp__tyller__{name}")));
    } else {
        // Retain --strict-mcp-config, replace the server map and omit --allowedTools.
        cmd.args(&flags[..flags.len() - 2])
            .arg(r#"{"mcpServers":{}}"#);
    }
    // Never put a session reference in argv. The supervisor has mounted exactly
    // one matching private transcript, or none for a fresh turn.
    if resume.is_some() {
        cmd.arg("--continue");
    }
    let engine = if open {
        ChatEngine::OpenClaude
    } else {
        ChatEngine::Claude
    };
    let rules = Instructions::place(engine, context, dir.path(), None, &mut cmd)?;
    run(
        cmd,
        dir,
        bridge,
        model,
        rules,
        input,
        Protocol::new(resume, chat_only).openclaude(open),
    )
    .map(|s| s as Box<dyn Stream>)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(in super::super) fn full(l: super::super::full::Launch) -> Result<Box<dyn Stream>, String> {
    let (mut cmd, dir, bridge) = (l.cmd, l.dir, l.bridge);
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-p",
            "--verbose",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--no-session-persistence",
            "--dangerously-skip-permissions",
        ]);
    if bridge.is_some() {
        cmd.arg("--mcp-config").arg(serde_json::json!({"mcpServers":{"tyller":{"command":dir.path().join("tyller-bridge"),"args":[]}}}).to_string());
    }
    let mut protocol = Protocol::new(None, bridge.is_none());
    protocol.full = true;
    let binary = Some(l.binary.as_path());
    let rules = Instructions::place(l.engine, l.context, dir.path(), binary, &mut cmd)?;
    run(cmd, dir, bridge, l.model, rules, l.input, protocol).map(|s| s as Box<dyn Stream>)
}

fn run(
    mut cmd: Command,
    dir: tempfile::TempDir,
    bridge: Option<Bridge>,
    model: Option<String>,
    rules: Instructions,
    input: Prompt,
    protocol: Protocol,
) -> Result<Box<Session>, String> {
    if let Some(model) = model {
        if model.starts_with('-') || !crate::modules::agent_adapters::valid_model(&model) {
            return Err(UNAVAILABLE.into());
        }
        cmd.args(["--model", &model]);
    }
    if let Some(value) = &input.effort {
        cmd.args(["--effort", value]);
    }
    let allowance = input.allowance();
    let text = rules.message(&input.text);
    let input = {
        cmd.args(["--input-format", "stream-json"]);
        let mut content = vec![serde_json::json!({"type":"text","text":text})];
        for image in input.images {
            content.push(serde_json::json!({"type":"image","source":{"type":"base64","media_type":image.mime,"data":image.data}}));
        }
        let mut bytes =
            serde_json::json!({"type":"user","message":{"role":"user","content":content}})
                .to_string()
                .into_bytes();
        bytes.push(b'\n');
        bytes
    };
    if input.len() > super::super::engine::PROMPT_BYTES + allowance {
        return Err(BROKEN.into());
    }
    let child = cmd.spawn().map_err(|_| "engine_spawn_failed")?;
    let session = Session {
        child,
        _dir: dir,
        _bridge: bridge,
        input,
        limit: LIMIT + allowance,
        scanned: 0,
        skipping: false,
        offset: 0,
        output: Vec::new(),
        protocol,
        deadline: Instant::now() + SILENCE,
        early: false,
        pending: None,
    };
    nonblocking(session.child.stdin.as_ref().unwrap())?;
    nonblocking(session.child.stdout.as_ref().unwrap())?;
    Ok(Box::new(session))
}

struct Session {
    child: Child,
    _dir: tempfile::TempDir,
    _bridge: Option<Bridge>,
    limit: usize,
    input: Vec<u8>,
    scanned: usize,
    skipping: bool,
    offset: usize,
    output: Vec<u8>,
    protocol: Protocol,
    deadline: Instant,
    early: bool,
    pending: Option<(&'static str, Instant)>,
}
impl Session {
    fn ask(&mut self, id: &'static str) {
        self.pending = None;
        if !self.input.is_empty() {
            return;
        }
        let Some(pipe) = self.child.stdin.as_mut() else {
            return;
        };
        let request = serde_json::json!({"type":"control_request","request_id":id,
            "request":{"subtype":"get_context_usage","detail":"summary"}});
        // One nonblocking write below PIPE_BUF is atomic.
        let line = format!("{request}\n");
        if pipe.write(line.as_bytes()).ok() == Some(line.len()) {
            self.pending = Some((id, Instant::now() + Duration::from_millis(200)));
        }
    }

    fn finishing(&self) -> bool {
        matches!(self.protocol.events.front(), Some(EngineEvent::Ended(_)))
    }

    fn frame(&mut self, frame: serde_json::Value) -> Result<(), String> {
        if frame["type"] == "control_response" {
            let r = &frame["response"];
            if self
                .pending
                .is_some_and(|(id, until)| r["request_id"] == id && Instant::now() < until)
            {
                self.pending = None;
                if r["subtype"] == "success" {
                    self.protocol.tracker.claude_usage(&r["response"]);
                }
            }
            return Ok(());
        }
        if self.finishing() {
            return Ok(());
        }
        let main = frame["parent_tool_use_id"].is_null();
        let assistant = main && frame["type"] == "assistant";
        let result = main && frame["type"] == "result";
        let boundary = main && frame["type"] == "system" && frame["subtype"] == "compact_boundary";
        self.protocol.frame(frame)?;
        if boundary {
            self.pending = None;
        }
        if assistant && !self.early {
            self.early = true;
            self.ask("early");
        }
        if result {
            self.ask("final");
        }
        Ok(())
    }

    fn step(&mut self) -> Result<bool, String> {
        if !self.input.is_empty() {
            let stdin = self.child.stdin.as_mut().ok_or(BROKEN)?;
            match stdin.write(&self.input[self.offset..]) {
                Ok(0) => return Err(BROKEN.into()),
                Ok(n) => self.offset += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(_) => return Err(BROKEN.into()),
            }
            if self.offset == self.input.len() {
                self.input = Vec::new();
            }
        }
        let newline = self.output[self.scanned..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| i + self.scanned);
        let end = newline.unwrap_or(self.output.len());
        let line = &self.output[..end];
        let control = control_prefix(line);
        if !self.skipping && !control && end > self.limit {
            return Err(BROKEN.into());
        }
        if self.skipping || (control && end > CONTROL_LIMIT) {
            // Discard up to the newline, preserving any subsequent frame in this read.
            self.skipping = newline.is_none();
            self.scanned = 0;
            self.output.drain(..end + usize::from(newline.is_some()));
        } else if newline.is_some() {
            let frame = serde_json::from_slice::<serde_json::Value>(line);
            self.output.drain(..=end);
            self.scanned = 0;
            match frame {
                Ok(v) if end > self.limit && v["type"] != "control_response" => {
                    return Err(BROKEN.into())
                }
                Ok(v) => self.frame(v)?,
                Err(_) if control => (),
                Err(_) => return Err(BROKEN.into()),
            }
            return Ok(true);
        } else {
            self.scanned = end;
        }
        if newline.is_some() {
            return Ok(true);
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
        if self.protocol.full {
            return super::super::codex::process::stop(&mut self.child);
        }
        // Keep the group leader unreaped until the group signal.
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
    }
}
impl Stream for Session {
    fn turn_context(&self) -> Option<&super::super::TurnContext> {
        self.protocol.tracker.facts()
    }
    fn stats(&self) -> Option<super::super::ReplyStats> {
        self.protocol.meter.snapshot()
    }
    fn before_prompt(&self) -> bool {
        self.offset == 0 && !self.input.is_empty()
    }
    fn silent(&self) -> bool {
        Instant::now() >= self.deadline
    }
    #[cfg(target_os = "linux")]
    fn exited(&self) -> bool {
        super::super::engine::exited(&self.child)
    }
    fn next(&mut self, timeout: Duration) -> Result<Option<EngineEvent>, String> {
        let until = Instant::now() + timeout;
        loop {
            let waiting = self.finishing()
                && self
                    .pending
                    .is_some_and(|(_, deadline)| Instant::now() < deadline);
            if !waiting && !self.protocol.events.is_empty() {
                return Ok(self.protocol.events.pop_front());
            }
            if self.silent() {
                if waiting {
                    return Ok(self.protocol.events.pop_front());
                }
                return Err("engine_timeout".into());
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            match self.step() {
                Ok(true) => self.deadline = Instant::now() + SILENCE,
                Ok(false) => std::thread::sleep(Duration::from_millis(2)),
                Err(_) if waiting => self.pending = None,
                Err(e) => return Err(e),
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

#[cfg(test)]
mod tests {
    use super::super::super::engine::Outcome;
    use super::*;
    use std::sync::LazyLock;

    fn session(open: bool, script: &str) -> Box<Session> {
        LazyLock::force(&super::super::tests::CLEAN_ENV);
        let mut cmd = Command::new("/usr/bin/python3");
        cmd.process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .args(["-I", "-c", &format!("{PRELUDE}{script}")]);
        let mut protocol = Protocol::new(None, true).openclaude(open);
        protocol.full = true;
        let dir = tempfile::tempdir().unwrap();
        let rules = Instructions::place(
            ChatEngine::Codex, // It takes no option, so the command stays as it is.
            String::new(),
            dir.path(),
            None,
            &mut cmd,
        )
        .unwrap();
        run(cmd, dir, None, None, rules, "go".into(), protocol).unwrap()
    }
    const PRELUDE: &str = r#"
import json,time
input()
def send(kind,**v): print(json.dumps(dict(type=kind,session_id='s',**v)),flush=True)
send('system',subtype='init',claude_code_version='99.0.0',permissionMode='bypassPermissions',mcp_servers=[],plugins=[],tools=[])
"#;

    #[test]
    fn a_working_turn_outlives_the_limit_and_a_silent_one_ends() {
        for open in [false, true] {
            let mut s = session(
                open,
                r#"
for _ in range(12):
 time.sleep(.1)
 send('tool_progress',tool_name='Bash')
send('result',subtype='success',is_error=False,result='done')
time.sleep(30)
"#,
            );
            let start = Instant::now();
            loop {
                // Shorten the limit to less than the whole turn.
                s.deadline = s.deadline.min(Instant::now() + Duration::from_millis(900));
                if let Some(EngineEvent::Ended(outcome)) =
                    s.next(Duration::from_millis(40)).unwrap()
                {
                    assert!(matches!(outcome, Outcome::Completed));
                    break;
                }
            }
            assert!(start.elapsed() > Duration::from_millis(900));
            assert_eq!(s.cause(), None);

            let mut s = session(open, "time.sleep(30)\n");
            assert!(matches!(
                s.next(Duration::from_secs(3)),
                Ok(Some(EngineEvent::Started { .. }))
            ));
            assert_eq!(s.cause(), None);
            s.deadline = Instant::now();
            assert!(s.next(Duration::from_millis(40)).is_err());
            assert_eq!(s.cause(), Some("engine_silent"));
        }
    }
}

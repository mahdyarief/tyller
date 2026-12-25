use std::io::Read;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use super::ringbuffer::BoundedRingBuffer;
use crate::modules::proc::group::ProcessGroup;
use crate::modules::workspace::{resolve_path, WorkspaceEnv};
use tyller_remote_protocol::client::{PtyEvent, RemoteWorkspace};
use tyller_remote_protocol::message::{PtyId, PtySpec};

const RING_CAP: usize = 4 * 1024 * 1024;
const THREAD_STACK: usize = 128 * 1024;

fn spawn_thread(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), String> {
    thread::Builder::new()
        .name(name.into())
        .stack_size(THREAD_STACK)
        .spawn(work)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn pump(mut pipe: impl Read, buffer: &Mutex<BoundedRingBuffer>) {
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => buffer.lock().unwrap().push(&buf[..n]),
        }
    }
}

enum JobEvent {
    PipeDrained,
    Stop,
}

pub struct BackgroundProc {
    pub command: String,
    pub cwd: Option<String>,
    pub started_at_ms: u64,
    group: Option<Arc<ProcessGroup>>,
    events: Option<mpsc::Sender<JobEvent>>,
    server: Option<(Arc<RemoteWorkspace>, PtyId)>,
    stop_requested: AtomicBool,
    buffer: Arc<Mutex<BoundedRingBuffer>>,
    pub exited: AtomicBool,
    pub exit_code: AtomicI32,
    pub exit_unknown: AtomicBool,
}

#[derive(Serialize, specta::Type)]
pub struct BackgroundLogResponse {
    pub bytes: String,
    pub next_offset: u64,
    pub dropped: u64,
    pub exited: bool,
    pub exit_code: Option<i32>,
}

#[derive(Serialize, specta::Type)]
pub struct BackgroundProcInfo {
    pub handle: u32,
    pub command: String,
    pub cwd: Option<String>,
    pub started_at_ms: u64,
    pub exited: bool,
    pub exit_code: Option<i32>,
}

impl BackgroundProc {
    pub fn read_logs(&self, since: u64) -> BackgroundLogResponse {
        let (bytes, next_offset, dropped) = self.buffer.lock().unwrap().read_from(since);
        let exited = self.exited.load(Ordering::Acquire);
        let exit_code = if exited && !self.exit_unknown.load(Ordering::Acquire) {
            Some(self.exit_code.load(Ordering::Acquire))
        } else {
            None
        };
        BackgroundLogResponse {
            bytes: String::from_utf8_lossy(&bytes).into_owned(),
            next_offset,
            dropped,
            exited,
            exit_code,
        }
    }

    pub fn kill(&self) {
        if let Some((ws, id)) = &self.server {
            if !self.exited.load(Ordering::Acquire) {
                let _ = ws.pty_close(*id);
            }
            return;
        }
        if !self.stop_requested.swap(true, Ordering::AcqRel) {
            if let Some(group) = &self.group {
                group.kill();
            }
            if let Some(events) = &self.events {
                let _ = events.send(JobEvent::Stop);
            }
        }
    }

    pub fn info(&self, handle: u32) -> BackgroundProcInfo {
        let exited = self.exited.load(Ordering::Acquire);
        let exit_code = if exited && !self.exit_unknown.load(Ordering::Acquire) {
            Some(self.exit_code.load(Ordering::Acquire))
        } else {
            None
        };
        BackgroundProcInfo {
            handle,
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            started_at_ms: self.started_at_ms,
            exited,
            exit_code,
        }
    }
}

impl Drop for BackgroundProc {
    fn drop(&mut self) {
        self.kill();
    }
}

pub fn spawn(
    command: String,
    cwd: Option<String>,
    workspace: WorkspaceEnv,
) -> Result<Arc<BackgroundProc>, String> {
    let trimmed = command.trim().to_string();
    if trimmed.is_empty() {
        return Err("empty command".into());
    }
    if workspace.is_ssh() {
        // Server background work goes through `spawn_background`, which
        // authorizes the cwd there and opens a PTY on the server.
        return Err("background processes on a server are not supported yet".into());
    }
    if let Some(ref dir) = cwd {
        if !resolve_path(dir, &workspace).is_dir() {
            return Err(format!("cwd is not a directory: {dir}"));
        }
    }

    let mut cmd = super::build_oneshot_command(&trimmed, &workspace, cwd.as_deref())?;
    if let (WorkspaceEnv::Local, Some(ref dir)) = (&workspace, &cwd) {
        cmd.current_dir(dir);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::modules::proc::hide_console(&mut cmd);

    let group = Arc::new(ProcessGroup::spawn(&mut cmd).map_err(|e| e.to_string())?);
    let fail = |error: String| {
        let _ = group.finish();
        error
    };
    let stdout_pipe = group
        .child
        .take_stdout()
        .ok_or_else(|| fail("no stdout pipe".into()))?;
    let stderr_pipe = group
        .child
        .take_stderr()
        .ok_or_else(|| fail("no stderr pipe".into()))?;

    let started_at_ms = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let (events, received) = mpsc::channel();
    let proc = Arc::new(BackgroundProc {
        command: trimmed,
        cwd,
        started_at_ms,
        group: Some(Arc::clone(&group)),
        events: Some(events.clone()),
        server: None,
        stop_requested: AtomicBool::new(false),
        buffer: Arc::new(Mutex::new(BoundedRingBuffer::new(RING_CAP))),
        exited: AtomicBool::new(false),
        exit_code: AtomicI32::new(0),
        exit_unknown: AtomicBool::new(false),
    });

    for (name, pipe) in [
        (
            "tyller-bg-out",
            Box::new(stdout_pipe) as Box<dyn Read + Send>,
        ),
        (
            "tyller-bg-err",
            Box::new(stderr_pipe) as Box<dyn Read + Send>,
        ),
    ] {
        let buffer = proc.buffer.clone();
        let events = events.clone();
        spawn_thread(name, move || {
            pump(pipe, &buffer);
            let _ = events.send(JobEvent::PipeDrained);
        })
        .map_err(fail)?;
    }
    drop(events);

    let weak = Arc::downgrade(&proc);
    let waiter_group = Arc::clone(&group);
    spawn_thread("tyller-bg-wait", move || {
        #[cfg(unix)]
        let root_exited = waiter_group.has_exited(true).map(|_| ());
        #[cfg(windows)]
        let root_exited = waiter_group.child.wait().map(|_| ());
        // A worker can continue to use the job's output after its shell exits.
        // Keep the group until both pumps finish, or an explicit stop ends it.
        let mut drained = 0;
        if root_exited.is_ok() {
            while drained < 2 {
                match received.recv() {
                    Ok(JobEvent::PipeDrained) => drained += 1,
                    Ok(JobEvent::Stop) | Err(_) => break,
                }
            }
        }
        let status = waiter_group.finish();
        // A detached child may still hold a pipe after a stop. Reap the root
        // before waiting for the last logs, and bound the wait in that case.
        let deadline = Instant::now() + Duration::from_millis(500);
        while drained < 2 {
            match received.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(JobEvent::PipeDrained) => drained += 1,
                Ok(JobEvent::Stop) => {}
                Err(_) => break,
            }
        }
        if let Some(proc) = weak.upgrade() {
            match status.ok().and_then(|status| status.code()) {
                Some(code) => proc.exit_code.store(code, Ordering::Release),
                None => proc.exit_unknown.store(true, Ordering::Release),
            }
            proc.exited.store(true, Ordering::Release);
        }
    })
    .map_err(fail)?;

    Ok(proc)
}

/// A background process on a server: `sh -c` in a terminal of its own,
/// started in `cwd` (already authorized). Its output is the terminal's,
/// with line ends turned back to `\n`; a dropped connection ends it.
pub fn spawn_on_server(
    command: String,
    cwd: String,
    ws: Arc<RemoteWorkspace>,
) -> Result<Arc<BackgroundProc>, String> {
    let trimmed = command.trim().to_string();
    if trimmed.is_empty() {
        return Err("empty command".into());
    }
    let (id, _program, events) = ws
        .pty_open(PtySpec {
            cwd: Some(cwd.clone()),
            cols: 200,
            rows: 50,
            command: Some(vec!["sh".into(), "-c".into(), trimmed.clone()]),
            env: vec![
                ("TERM".into(), "dumb".into()),
                ("NO_COLOR".into(), "1".into()),
            ],
            blocks: false,
        })
        .map_err(|e| e.to_string())?;
    let started_at_ms = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let proc = Arc::new(BackgroundProc {
        command: trimmed,
        cwd: Some(cwd),
        started_at_ms,
        group: None,
        events: None,
        server: Some((ws.clone(), id)),
        stop_requested: AtomicBool::new(false),
        buffer: Arc::new(Mutex::new(BoundedRingBuffer::new(RING_CAP))),
        exited: AtomicBool::new(false),
        exit_code: AtomicI32::new(0),
        exit_unknown: AtomicBool::new(false),
    });
    let proc_ref = proc.clone();
    let pumped = spawn_thread("tyller-bg-server", move || {
        let mut lines = LineEnds::default();
        for event in events {
            match event {
                PtyEvent::Data(bytes) => {
                    let _ = ws.pty_credit(id, bytes.len() as u64);
                    if contains(&bytes, CURSOR_QUERY) {
                        let _ = ws.pty_write(id, b"\x1b[1;1R");
                    }
                    let text = lines.feed(&bytes);
                    proc_ref.buffer.lock().unwrap().push(&text);
                }
                PtyEvent::Exit { code, reason } => {
                    match code {
                        Some(code) => proc_ref.exit_code.store(code as i32, Ordering::Release),
                        None => {
                            if let Some(reason) = reason {
                                let note = format!("\n[{reason}]\n");
                                proc_ref.buffer.lock().unwrap().push(note.as_bytes());
                            }
                            proc_ref.exit_unknown.store(true, Ordering::Release);
                        }
                    }
                    break;
                }
            }
        }
        proc_ref.exited.store(true, Ordering::Release);
    });
    if let Err(error) = pumped {
        proc.kill();
        return Err(error);
    }
    Ok(proc)
}

const CURSOR_QUERY: &[u8] = b"\x1b[6n";

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// A terminal's `\r\n` as `\n`, across chunk boundaries; the cursor query
/// is dropped.
#[derive(Default)]
struct LineEnds {
    pending_cr: bool,
}

impl LineEnds {
    fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if std::mem::take(&mut self.pending_cr) && bytes.first() != Some(&b'\n') {
            out.push(b'\r');
        }
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i..].starts_with(CURSOR_QUERY) {
                i += CURSOR_QUERY.len();
                continue;
            }
            match bytes[i] {
                b'\r' if i + 1 == bytes.len() => self.pending_cr = true,
                b'\r' if bytes[i + 1] == b'\n' => {}
                byte => out.push(byte),
            }
            i += 1;
        }
        out
    }
}

#[cfg(all(test, unix))]
#[path = "tests/line_ends.rs"]
mod line_ends_tests;

#[cfg(all(test, unix))]
#[path = "tests/background.rs"]
mod background_tests;

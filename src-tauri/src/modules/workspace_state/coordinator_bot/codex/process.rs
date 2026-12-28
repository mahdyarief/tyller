use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, Command, Stdio},
};

const LIMIT: usize = 256 * 1024;
const BROKEN: &str = "engine_transport";

pub(in super::super) struct Transport {
    pub(in super::super) child: Child,
    pub(in super::super) full: bool,
    pub(in super::super) bridge: Option<(Option<super::launcher::Bridge>, tempfile::TempDir)>,
    pub(in super::super) image_bytes: usize,
    sent: usize,
    scanned: usize,
    input: Vec<u8>,
    output: Vec<u8>,
}

fn nonblocking(pipe: &impl AsRawFd) -> Result<(), String> {
    let fd = pipe.as_raw_fd();
    // The owned descriptor remains live for both calls.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(BROKEN.into());
        }
    }
    Ok(())
}

impl Transport {
    pub(super) fn spawn(mut command: Command) -> Result<Self, String> {
        command.args(["app-server", "--stdio"]);
        Self::open(command)
    }

    pub(in super::super) fn open(mut command: Command) -> Result<Self, String> {
        command.env_clear();
        Self::launch(command, false)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(in super::super) fn owned(command: Command) -> Result<Self, String> {
        Self::launch(command, true)
    }

    fn launch(mut command: Command, full: bool) -> Result<Self, String> {
        let child = command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "engine_spawn_failed")?;
        let this = Self {
            child,
            full,
            bridge: None,
            image_bytes: 0,
            sent: 0,
            scanned: 0,
            input: Vec::new(),
            output: Vec::new(),
        };
        nonblocking(this.child.stdin.as_ref().unwrap())?;
        nonblocking(this.child.stdout.as_ref().unwrap())?;
        nonblocking(this.child.stderr.as_ref().unwrap())?;
        Ok(this)
    }

    pub(in super::super) fn send(&mut self, message: serde_json::Value) -> Result<(), String> {
        if self.sent != 0 {
            self.input.drain(..self.sent);
            self.sent = 0;
        }
        serde_json::to_writer(&mut self.input, &message).map_err(|_| BROKEN)?;
        self.input.push(b'\n');
        if self.input.len() > super::super::engine::PROMPT_BYTES + self.image_bytes {
            return Err(BROKEN.into());
        }
        self.flush()
    }

    fn flush(&mut self) -> Result<(), String> {
        if !self.input.is_empty() {
            match self
                .child
                .stdin
                .as_mut()
                .unwrap()
                .write(&self.input[self.sent..])
            {
                Ok(0) => return Err(BROKEN.into()),
                Ok(n) => {
                    self.sent += n;
                    if self.sent == self.input.len() {
                        self.sent = 0;
                        if self.image_bytes > 0 {
                            self.input = Vec::new();
                        } else {
                            self.input.clear();
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(_) => return Err(BROKEN.into()),
            }
        }
        Ok(())
    }

    pub(in super::super) fn frame(&mut self) -> Result<Option<serde_json::Value>, String> {
        self.flush()?;
        let mut buf = [0; 16384];
        let _ = self.child.stderr.as_mut().unwrap().read(&mut buf);
        if !self.output[self.scanned..].contains(&b'\n') {
            self.scanned = self.output.len();
            match self.child.stdout.as_mut().unwrap().read(&mut buf) {
                Ok(0) => return Err(BROKEN.into()),
                Ok(n) => self.output.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(_) => return Err(BROKEN.into()),
            }
        }
        let end = self.output[self.scanned..]
            .iter()
            .position(|b| *b == b'\n')
            .map(|n| self.scanned + n);
        if end.unwrap_or(self.output.len()) > LIMIT + self.image_bytes {
            return Err("frame_too_large".into());
        }
        let Some(end) = end else { return Ok(None) };
        let value = serde_json::from_slice(&self.output[..end]).map_err(|_| "invalid_frame")?;
        self.output.drain(..=end);
        self.scanned = 0;
        Ok(Some(value))
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        if self.full {
            return stop(&mut self.child);
        }
        // Keep the leader unreaped until signalling the group so its PID cannot be reused.
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// The subreaper handles SIGTERM before its own process group is torn down.
pub(in super::super) fn stop(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    for _ in 0..100 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.wait();
}

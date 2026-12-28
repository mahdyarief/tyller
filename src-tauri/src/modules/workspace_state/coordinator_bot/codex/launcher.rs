use super::super::engine::Prompt;
use super::{process::Transport, protocol::Session, Stream, UNAVAILABLE};
use std::{
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::{Child, Command},
};

pub(in super::super) struct Bridge(pub Child);
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn duplicate(pipe: &impl AsRawFd) -> Result<OwnedFd, String> {
    // Keep both sources outside the fixed descriptor pair, closed on exec by default.
    let fd = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
    if fd < 0 {
        return Err(UNAVAILABLE.into());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Only a verified supervisor can consume these two MCP pipes. The proof was
/// already exchanged with the host and is never present on either pipe.
pub(in super::super) fn launch(
    executable: &Path,
    directory: tempfile::TempDir,
    mut bridge: Option<Bridge>,
    model: Option<String>,
    context: String,
    input: Prompt,
) -> Result<Box<dyn Stream>, String> {
    let work = if executable == directory.path().join("supervisor") {
        directory.path().join("work")
    } else {
        directory.path().to_owned()
    };
    if !executable.is_absolute()
        || !directory.path().is_absolute()
        || work.read_dir().map_err(|_| UNAVAILABLE)?.next().is_some()
    {
        return Err(UNAVAILABLE.into());
    }
    let mut cmd = Command::new(executable);
    cmd.current_dir(work);
    if let Some(b) = &mut bridge {
        b.attach(&mut cmd)?;
    }
    let chat_only = bridge.is_none();
    let mut transport = Transport::spawn(cmd)?;
    transport.bridge = Some((bridge, directory));
    Ok(Box::new(Session::open(
        transport, chat_only, model, context, input,
    )?))
}

impl Bridge {
    pub(in super::super) fn attach(&mut self, cmd: &mut Command) -> Result<(), String> {
        let read = duplicate(&self.0.stdout.take().ok_or(UNAVAILABLE)?)?;
        let write = duplicate(&self.0.stdin.take().ok_or(UNAVAILABLE)?)?;
        // Only async-signal-safe operations between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(read.as_raw_fd(), 3) < 0 || libc::dup2(write.as_raw_fd(), 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }
}

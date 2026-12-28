use super::pipeline::{run_filtered, ChildKillGuard, OutputRedaction};
use super::*;
use portable_pty::{native_pty_system, CommandBuilder};
use std::io::{Read, Write};

/// A terminal's pieces: this machine's PTY (`spawn_with`) or a shell held
/// by the terminal host (`hosted_session.rs`), run by the same pipeline.
pub(in crate::modules::pty) struct Parts {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    /// Initial history bytes. Hosted reads never mix history and live output.
    pub replay_bytes: usize,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub shell_program: String,
    #[cfg(unix)]
    pub reader_control: Option<Arc<tyller_pty_core::unix_reader::ReaderControl>>,
    pub hosted: bool,
}

pub(in crate::modules::pty) fn spawn_with(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
) -> Result<Arc<Session>, String> {
    super::spawn_with_resume(host, size, build_command, None)
}

/// A resumed CLI may print its own identity, including at shutdown.
pub(in crate::modules::pty) fn spawn_with_redaction(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    identity: &[u8],
) -> Result<Arc<Session>, String> {
    spawn_local(
        host,
        size,
        build_command,
        None,
        Some(OutputRedaction::new(identity)),
    )
}

pub(in crate::modules::pty) fn spawn_with_resume(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    resume: Option<ResumeLine>,
) -> Result<Arc<Session>, String> {
    spawn_local(host, size, build_command, resume, None)
}

fn spawn_local(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    resume: Option<ResumeLine>,
    redaction: Option<OutputRedaction>,
) -> Result<Arc<Session>, String> {
    #[cfg(windows)]
    let _spawn_guard = lock_lifecycle(&CONPTY_LIFECYCLE_LOCK);

    let pty_system = native_pty_system();
    let pair = pty_system.openpty(size).map_err(|e| e.to_string())?;

    let mut cmd = build_command()?;
    let shell_program = super::super::shell_init::launched_shell(&mut cmd);
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);

    // Kill the child if any of the pipe setup below fails so the spawned shell
    // can't outlive an aborted pty_open.
    let mut guard = ChildKillGuard::new(child.clone_killer());
    #[cfg(windows)]
    let reader: Box<dyn Read + Send> = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let (reader, reader_control) =
        tyller_pty_core::unix_reader::UnixPtyReader::new(pair.master.as_ref())
            .map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    guard.disarm();
    run_filtered(
        host,
        Parts {
            master: pair.master,
            child,
            #[cfg(windows)]
            reader,
            #[cfg(unix)]
            reader: Box::new(reader),
            writer,
            shell_program,
            #[cfg(unix)]
            reader_control: Some(reader_control),
            replay_bytes: 0,
            hosted: false,
        },
        resume,
        redaction,
    )
}

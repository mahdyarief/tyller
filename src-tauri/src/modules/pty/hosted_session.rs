//! A shell held by the terminal host (`tyller-agent host`) behind
//! portable-pty's traits, so the app's session pipeline (`session::run`:
//! output queue, native model, hub) is the one a local terminal has.
//! Ported from React `remote::parts` (abdf861b).
//!
//! The reader credits the host for each chunk as it hands it on, so the
//! app's own backpressure reaches the host. There is no local process: no
//! pid, no foreground check. Dropping the child before the shell exited
//! detaches (`PtyDetach`); only the killer (`reap`, an explicit stop)
//! closes the shell.

use std::fmt;
use std::io::{self, Read, Write};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};

use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};
use tyller_remote_protocol::client::{PtyEvent, RemoteWorkspace};
use tyller_remote_protocol::message::PtyId;

use super::session::Parts;

/// What the host says when the app closed the shell itself.
const CLOSED: &str = "the terminal was closed";

/// Exit code of a shell whose host connection ended (no process exits with
/// it), as React's `CONNECTION_ENDED_EXIT`.
pub const CONNECTION_ENDED_EXIT: i32 = -1001;

/// The pieces of a hosted shell: `first` is replayed before the live stream.
pub(super) fn parts(
    ws: Arc<RemoteWorkspace>,
    id: PtyId,
    events: Receiver<PtyEvent>,
    first: Vec<u8>,
    size: PtySize,
    program: String,
) -> Parts {
    let exit = Arc::new(Exit::default());
    let terminal = Terminal { ws, id };
    Parts {
        master: Box::new(Master {
            terminal: terminal.clone(),
            size: Mutex::new(size),
        }),
        child: Box::new(RemoteChild {
            terminal: terminal.clone(),
            exit: exit.clone(),
        }),
        replay_bytes: first.len(),
        reader: Box::new(Reader {
            terminal: terminal.clone(),
            events,
            pending: first,
            at: 0,
            exit,
        }),
        writer: Box::new(Writer(terminal)),
        shell_program: program,
        #[cfg(unix)]
        reader_control: None,
        hosted: true,
    }
}

#[derive(Clone)]
struct Terminal {
    ws: Arc<RemoteWorkspace>,
    id: PtyId,
}

impl fmt::Debug for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "hosted terminal {}", self.id)
    }
}

/// The exit code, once the reader has seen the shell end.
#[derive(Default)]
struct Exit {
    code: Mutex<Option<u32>>,
    set: Condvar,
}

impl Exit {
    fn set(&self, code: u32) {
        self.code.lock().unwrap().get_or_insert(code);
        self.set.notify_all();
    }

    fn get(&self) -> Option<u32> {
        *self.code.lock().unwrap()
    }

    fn wait(&self) -> u32 {
        let mut code = self.code.lock().unwrap();
        loop {
            if let Some(code) = *code {
                return code;
            }
            code = self.set.wait(code).unwrap();
        }
    }
}

struct Reader {
    terminal: Terminal,
    events: Receiver<PtyEvent>,
    pending: Vec<u8>,
    at: usize,
    exit: Arc<Exit>,
}

impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.at < self.pending.len() {
                let n = buffer.len().min(self.pending.len() - self.at);
                buffer[..n].copy_from_slice(&self.pending[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            if self.exit.get().is_some() {
                return Ok(0);
            }
            match self.events.recv() {
                Ok(PtyEvent::Data(bytes)) => {
                    let _ = self
                        .terminal
                        .ws
                        .pty_credit(self.terminal.id, bytes.len() as u64);
                    self.pending = bytes;
                    self.at = 0;
                }
                Ok(PtyEvent::Exit { code, reason }) => {
                    let (pending, code) = match reason.as_deref() {
                        None | Some(CLOSED) => (Vec::new(), code.unwrap_or(1)),
                        Some(_) => (ENDED.as_bytes().to_vec(), CONNECTION_ENDED_EXIT as u32),
                    };
                    self.pending = pending;
                    self.at = 0;
                    self.exit.set(code);
                }
                // The client always sends an exit before it lets go.
                Err(_) => {
                    self.exit.set(CONNECTION_ENDED_EXIT as u32);
                    return Ok(0);
                }
            }
        }
    }
}

/// The line a shell ends with when the host connection did.
const ENDED: &str = "\r\n\x1b[2m[the connection to the terminal host ended]\x1b[0m\r\n";

struct Writer(Terminal);

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.ws.pty_write(self.0.id, bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Master {
    terminal: Terminal,
    size: Mutex<PtySize>,
}

impl MasterPty for Master {
    fn resize(&self, size: PtySize) -> Result<(), anyhow::Error> {
        self.terminal
            .ws
            .pty_resize(self.terminal.id, size.cols, size.rows)?;
        *self.size.lock().unwrap() = size;
        Ok(())
    }

    fn get_size(&self) -> Result<PtySize, anyhow::Error> {
        Ok(*self.size.lock().unwrap())
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>, anyhow::Error> {
        Err(anyhow::anyhow!("a hosted terminal has one reader"))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>, anyhow::Error> {
        Err(anyhow::anyhow!("a hosted terminal has one writer"))
    }

    #[cfg(unix)]
    fn process_group_leader(&self) -> Option<libc::pid_t> {
        None
    }

    #[cfg(unix)]
    fn as_raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        None
    }

    #[cfg(unix)]
    fn tty_name(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// The session's killer: closing is an explicit stop of the shell.
#[derive(Debug)]
struct Killer(Terminal);

impl ChildKiller for Killer {
    fn kill(&mut self) -> io::Result<()> {
        self.0.ws.pty_close(self.0.id)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Killer(self.0.clone()))
    }
}

struct RemoteChild {
    terminal: Terminal,
    exit: Arc<Exit>,
}

impl fmt::Debug for RemoteChild {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.terminal.fmt(f)
    }
}

impl ChildKiller for RemoteChild {
    fn kill(&mut self) -> io::Result<()> {
        self.terminal.ws.pty_close(self.terminal.id)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Killer(self.terminal.clone()))
    }
}

impl Child for RemoteChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self.exit.get().map(ExitStatus::with_exit_code))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(ExitStatus::with_exit_code(self.exit.wait()))
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    #[cfg(windows)]
    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        None
    }
}

impl Drop for RemoteChild {
    /// A session that never started its waiter lets go of the shell without
    /// ending it: the shell belongs to the host.
    fn drop(&mut self) {
        if self.exit.get().is_none() {
            let _ = self.terminal.ws.pty_detach(self.terminal.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::hosted::tests::{connect_agent, HOST_CAPS};
    use super::*;
    use tyller_remote_protocol::message::Envelope;

    fn size() -> PtySize {
        PtySize {
            cols: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    #[test]
    fn replay_first_then_live_credited_then_exit() {
        let (ws, mut agent) = connect_agent(&HOST_CAPS, &[]);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut parts = parts(ws, 7, rx, b"hi".to_vec(), size(), "sh".into());
        assert!(parts.hosted);
        let mut buffer = [0u8; 16];
        let n = parts.reader.read(&mut buffer).unwrap();
        assert_eq!(&buffer[..n], b"hi");
        tx.send(PtyEvent::Data(b"live".to_vec())).unwrap();
        let n = parts.reader.read(&mut buffer).unwrap();
        assert_eq!(&buffer[..n], b"live");
        match agent.recv() {
            Envelope::PtyCredit { id, bytes } => assert_eq!((id, bytes), (7, 4)),
            other => panic!("expected a credit, got {other:?}"),
        }
        tx.send(PtyEvent::Exit {
            code: Some(3),
            reason: None,
        })
        .unwrap();
        assert_eq!(parts.reader.read(&mut buffer).unwrap(), 0);
        assert_eq!(parts.child.wait().unwrap().exit_code(), 3);
        // An exited shell is not detached again when the child goes.
        drop(parts);
    }

    #[test]
    fn dropping_a_live_child_detaches_and_never_closes() {
        let (ws, mut agent) = connect_agent(&HOST_CAPS, &[]);
        let (_tx, rx) = std::sync::mpsc::channel();
        let parts = parts(ws, 9, rx, Vec::new(), size(), "sh".into());
        drop(parts);
        match agent.recv() {
            Envelope::PtyDetach { id } => assert_eq!(id, 9),
            other => panic!("expected a detach, got {other:?}"),
        }
    }

    #[test]
    fn the_killer_closes_the_shell() {
        let (ws, mut agent) = connect_agent(&HOST_CAPS, &[]);
        let (_tx, rx) = std::sync::mpsc::channel();
        let parts = parts(ws, 5, rx, Vec::new(), size(), "sh".into());
        let mut killer = parts.child.clone_killer();
        let closer = std::thread::spawn(move || killer.kill());
        match agent.recv() {
            Envelope::PtyClose { id } => assert_eq!(id, 5),
            other => panic!("expected a close, got {other:?}"),
        }
        closer.join().unwrap().unwrap();
        drop(parts);
    }
}

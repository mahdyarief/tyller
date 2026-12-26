//! Terminals on the server.

use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc;

use super::{unexpected, PtyEvent, RemoteWorkspace};
use crate::handshake::{CAP_HOST, CAP_PTY};
use crate::message::{Call, Envelope, PtyId, PtySpec, Reply, PTY_CHUNK};

impl RemoteWorkspace {
    /// Starts a terminal on the server; returns its id, the program it runs
    /// and its events, including any that arrived before the reply.
    pub fn pty_open(&self, spec: PtySpec) -> io::Result<(PtyId, String, mpsc::Receiver<PtyEvent>)> {
        if !self.session.has(CAP_PTY) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the agent on this server does not run terminals",
            ));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.register(|shared| shared.ptys.lock().unwrap().opening += 1)?;
        match self.op(Call::PtyOpen { id, spec }) {
            Ok(Reply::PtyOpened { program, id: given }) => {
                // A host mints the id; a connection-scoped agent keeps the
                // one the client chose.
                let id = given.unwrap_or(id);
                self.shared.finish_open(Some((id, tx)));
                Ok((id, program, rx))
            }
            Ok(other) => {
                self.shared.finish_open(None);
                let _ = self.send(&Envelope::PtyClose { id });
                Err(unexpected(&other))
            }
            Err(error) => {
                self.shared.finish_open(None);
                Err(error)
            }
        }
    }

    /// Keystrokes (or a paste, sent in frames of at most `PTY_CHUNK`).
    pub fn pty_write(&self, id: PtyId, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(PTY_CHUNK) {
            self.send(&Envelope::PtyWrite {
                id,
                bytes: chunk.to_vec(),
            })?;
        }
        Ok(())
    }

    pub fn pty_resize(&self, id: PtyId, cols: u16, rows: u16) -> io::Result<()> {
        self.send(&Envelope::PtyResize { id, cols, rows })
    }

    /// Gives back `bytes` of the terminal's window once they are consumed.
    pub fn pty_credit(&self, id: PtyId, bytes: u64) -> io::Result<()> {
        self.send(&Envelope::PtyCredit { id, bytes })
    }

    /// Kills the terminal's process; its `Exit` still arrives. Works in
    /// both modes: a stdio agent serves `PtyClose` too (closing a terminal
    /// it opened for this connection); host-mode list/attach/detach are
    /// the operations gated on `host.v1`.
    pub fn pty_close(&self, id: PtyId) -> io::Result<()> {
        self.send(&Envelope::PtyClose { id })
    }

    /// Conditional detached close; unsupported hosts fail closed through the
    /// normal protocol error path, with no ordinary-close fallback.
    pub fn pty_close_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: String,
    ) -> io::Result<()> {
        match self.op(Call::PtyCloseDetached {
            id,
            started_ms,
            instance,
        })? {
            Reply::Unit => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    fn require_host(&self) -> io::Result<()> {
        if self.session.has(CAP_HOST) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the agent on this server does not run the host protocol (host.v1)",
            ))
        }
    }

    /// The host's terminals (protocol 5, `host.v1`).
    pub fn host_list(&self) -> io::Result<Vec<crate::message::PtyInfo>> {
        self.require_host()?;
        match self.op(Call::HostList)? {
            Reply::HostPtys(ptys) => Ok(ptys),
            other => Err(unexpected(&other)),
        }
    }

    /// Attaches to a host terminal from `after_seq` (0: everything retained);
    /// returns the snapshot, and live events keep arriving on the channel
    /// registered by `pty_attach_events`.
    pub fn pty_attach(&self, id: PtyId, after_seq: u64) -> io::Result<crate::message::PtySnapshot> {
        self.require_host()?;
        match self.op(Call::PtyAttach { id, after_seq })? {
            Reply::PtySnapshot(snapshot) => Ok(snapshot),
            other => Err(unexpected(&other)),
        }
    }

    /// Claims a detached session exclusively using its stable identity.
    pub fn pty_attach_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: String,
        after_seq: u64,
    ) -> io::Result<crate::message::PtySnapshot> {
        self.require_host()?;
        match self.op(Call::PtyAttachDetached {
            id,
            started_ms,
            instance,
            after_seq,
        })? {
            Reply::PtySnapshot(snapshot) => Ok(snapshot),
            other => Err(unexpected(&other)),
        }
    }

    /// Claims the size for this client (protocol 5).
    pub fn pty_claim_size(
        &self,
        id: PtyId,
        cols: u16,
        rows: u16,
    ) -> io::Result<crate::message::PtySizeReply> {
        match self.op(Call::PtyClaimSize { id, cols, rows })? {
            Reply::PtySize(reply) => Ok(reply),
            other => Err(unexpected(&other)),
        }
    }

    /// Stops expecting frames for a terminal; the shell keeps running.
    pub fn pty_detach(&self, id: PtyId) -> io::Result<()> {
        self.require_host()?;
        self.send(&Envelope::PtyDetach { id })?;
        self.shared.ptys.lock().unwrap().open.remove(&id);
        Ok(())
    }

    /// The channel live events for `id` arrive on; call before `pty_attach`
    /// so no `PtyData` is missed between the snapshot and registration.
    /// (The protocol client registers channels in `pty_open`; an attach to
    /// an existing terminal registers here.)
    pub fn pty_attach_events(&self, id: PtyId) -> io::Result<mpsc::Receiver<PtyEvent>> {
        self.require_host()?;
        let (tx, rx) = mpsc::channel();
        self.register(|shared| shared.ptys.lock().unwrap().open.insert(id, tx))?;
        Ok(rx)
    }
}

//! Clients that attach to a terminal and leave it.

use std::io;

use tyller_remote_protocol::message::{PtyId, PtySizeReply, PtySnapshot};

use super::terminal::apply_size;
use super::{ClientId, Emit, Ptys};

impl Ptys {
    /// A resize from the controller (or from anyone while nobody controls
    /// it); another client's is refused with the size in effect.
    pub fn resize(
        &self,
        id: PtyId,
        client: ClientId,
        cols: u16,
        rows: u16,
    ) -> Option<PtySizeReply> {
        let pty = self.get(id)?;
        let mut info = pty.info.lock().unwrap();
        let allowed = info.controller.is_none() || info.controller == Some(client);
        if allowed {
            info.controller = Some(client);
            info.cols = cols.max(1);
            info.rows = rows.max(1);
        }
        let reply = PtySizeReply {
            cols: info.cols,
            rows: info.rows,
            applied: allowed,
        };
        drop(info);
        if allowed {
            apply_size(&pty, reply.cols, reply.rows);
        }
        Some(reply)
    }

    /// Takes the size explicitly: the client showing this terminal claims it.
    pub fn claim_size(
        &self,
        id: PtyId,
        client: ClientId,
        cols: u16,
        rows: u16,
    ) -> Option<PtySizeReply> {
        let pty = self.get(id)?;
        {
            let mut info = pty.info.lock().unwrap();
            info.controller = Some(client);
            info.cols = cols.max(1);
            info.rows = rows.max(1);
        }
        apply_size(&pty, cols.max(1), rows.max(1));
        Some(PtySizeReply {
            cols: cols.max(1),
            rows: rows.max(1),
            applied: true,
        })
    }

    /// Starts streaming a terminal to `client`: the snapshot first, then the
    /// live stream. The client is registered under the replay lock, so the
    /// boundary has no gap and no repeat.
    pub fn attach(&self, id: PtyId, client: ClientId, emit: Emit) -> Option<PtySnapshot> {
        self.attach_at(id, client, emit, 0)
    }

    /// `attach` from `after_seq` (0: everything still retained).
    pub fn attach_at(
        &self,
        id: PtyId,
        client: ClientId,
        emit: Emit,
        after_seq: u64,
    ) -> Option<PtySnapshot> {
        // Serialize client registration against close/remove. Holding the
        // inventory lock prevents an attach racing after conditional close.
        let inventory = self.inner.lock().unwrap();
        let pty = inventory.get(&id)?.clone();
        let log = pty.replay.lock().unwrap();
        let snapshot = pty.snapshot_locked(&log, after_seq);
        pty.clients.lock().unwrap().insert(client, emit);
        drop(inventory);
        Some(snapshot)
    }

    /// Exclusive attach of the exact detached session. It shares the
    /// inventory lock with conditional close and every other attach.
    pub fn attach_detached(
        &self,
        id: PtyId,
        started_ms: u64,
        instance: &str,
        client: ClientId,
        emit: Emit,
        after_seq: u64,
    ) -> io::Result<PtySnapshot> {
        if instance != self.instance_id() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "terminal host identity changed",
            ));
        }
        let inventory = self.inner.lock().unwrap();
        let pty = inventory
            .get(&id)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "terminal no longer exists"))?;
        let matches_live_session = {
            let info = pty.info.lock().unwrap();
            info.started_ms == started_ms && info.exit.is_none()
        };
        if !matches_live_session || !pty.clients.lock().unwrap().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "terminal identity changed or terminal is already in use",
            ));
        }
        let log = pty.replay.lock().unwrap();
        let snapshot = pty.snapshot_locked(&log, after_seq);
        pty.clients.lock().unwrap().insert(client, emit);
        drop(inventory);
        Ok(snapshot)
    }

    /// Stops sending a terminal to `client`. The shell keeps running.
    pub fn detach(&self, id: PtyId, client: ClientId) {
        let Some(pty) = self.get(id) else { return };
        pty.clients.lock().unwrap().remove(&client);
        let mut info = pty.info.lock().unwrap();
        if info.controller == Some(client) {
            info.controller = None;
        }
    }

    /// Detaches `client` from every terminal it is attached to (a
    /// connection ended in host mode); the shells keep running.
    pub fn detach_all(&self, client: ClientId) {
        for pty in self
            .inner
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>()
        {
            pty.clients.lock().unwrap().remove(&client);
            let mut info = pty.info.lock().unwrap();
            if info.controller == Some(client) {
                info.controller = None;
            }
        }
    }
}

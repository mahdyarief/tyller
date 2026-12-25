//! What the reader thread hands to the waiting calls.

use std::io;
use std::sync::mpsc;

use super::{Early, PtyEvent, Ptys, Shared, MAX_STRAY_PTYS};
use crate::message::{PtyId, PTY_CHUNK, PTY_WINDOW};

impl Ptys {
    pub(super) fn data(&mut self, id: PtyId, bytes: Vec<u8>) {
        if let Some(pty) = self.open.get(&id) {
            let _ = pty.send(PtyEvent::Data(bytes));
        } else if let Some(early) = self.early(id) {
            // Nothing is credited yet, so a new terminal never sends more.
            if early.bytes.len() + bytes.len() <= PTY_WINDOW as usize {
                early.bytes.extend(bytes);
            }
        }
    }

    pub(super) fn exit(&mut self, id: PtyId, exit: PtyEvent) {
        if let Some(pty) = self.open.remove(&id) {
            let _ = pty.send(exit);
        } else if let Some(early) = self.early(id) {
            early.exit = Some(exit);
        }
    }

    pub(super) fn early(&mut self, id: PtyId) -> Option<&mut Early> {
        let room = self.early.len() < self.opening + MAX_STRAY_PTYS;
        if self.opening == 0 || !(room || self.early.contains_key(&id)) {
            return None;
        }
        Some(self.early.entry(id).or_default())
    }
}

impl Shared {
    pub(super) fn close(&self, why: String) {
        self.closed.lock().unwrap().get_or_insert(why);
        // Dropping the senders wakes every waiter with `Disconnected`.
        self.calls.lock().unwrap().clear();
        self.pings.lock().unwrap().clear();
        let reason = self.aborted().to_string();
        for (_, pty) in self.ptys.lock().unwrap().open.drain() {
            let _ = pty.send(PtyEvent::Exit {
                code: None,
                reason: Some(reason.clone()),
            });
        }
    }

    /// Ends one waiting `pty_open`. A terminal that `opened` gets what came
    /// before its reply, then its live frames.
    pub(super) fn finish_open(&self, opened: Option<(PtyId, mpsc::Sender<PtyEvent>)>) {
        // Held to the end, so `close` cannot miss a channel added here.
        let closed = self.closed.lock().unwrap();
        let mut ptys = self.ptys.lock().unwrap();
        ptys.opening -= 1;
        if let Some((id, events)) = opened {
            let early = ptys.early.remove(&id).unwrap_or_default();
            for chunk in early.bytes.chunks(PTY_CHUNK) {
                let _ = events.send(PtyEvent::Data(chunk.to_vec()));
            }
            let exit = early.exit.or_else(|| {
                closed.is_some().then(|| PtyEvent::Exit {
                    code: None,
                    reason: Some(aborted(closed.clone()).to_string()),
                })
            });
            match exit {
                Some(exit) => {
                    let _ = events.send(exit);
                }
                None => {
                    ptys.open.insert(id, events);
                }
            }
        }
        if ptys.opening == 0 {
            ptys.early.clear();
        }
    }

    pub(super) fn aborted(&self) -> io::Error {
        aborted(self.closed.lock().unwrap().clone())
    }
}

fn aborted(why: Option<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionAborted,
        format!(
            "the connection to the agent ended: {}",
            why.unwrap_or_else(|| "closed".into())
        ),
    )
}

//! One terminal: its output, its window and its size.

use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;

use portable_pty::PtySize;
use tyller_pty_core::replay::{ReplayEvent as CoreEvent, ReplayLog};
use tyller_remote_protocol::message::{
    Envelope, PtyEvent, PtyFacts, PtyInfo, PtySnapshot, PTY_CHUNK, PTY_WINDOW,
};

use super::{Emit, Pty, PtyState, Window, DRAIN};

impl Window {
    fn sent(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }

    /// The reader waits only for the client's credit.
    fn is_full(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.0 >= PTY_WINDOW && !state.1
    }

    /// Waits for room in the window and returns how much there is (a
    /// read may take no more, so the window is never exceeded); `None` once
    /// the terminal has ended. A credit that lands later only adds room.
    fn wait_for_room(&self) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        while state.0 >= PTY_WINDOW && !state.1 {
            state = self.changed.wait(state).unwrap();
        }
        (!state.1).then(|| PTY_WINDOW - state.0)
    }

    pub(super) fn credit(&self, bytes: u64) {
        let mut state = self.state.lock().unwrap();
        state.0 = state.0.saturating_sub(bytes);
        self.changed.notify_all();
    }

    pub(super) fn end(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

impl Pty {
    pub(super) fn kill(&self, reason: &str) {
        self.reason
            .lock()
            .unwrap()
            .get_or_insert_with(|| reason.to_string());
        let _ = self.killer.lock().unwrap().kill();
    }

    /// One envelope to every client attached right now.
    pub(super) fn send(&self, envelope: &Envelope) {
        self.send_locked(envelope);
    }

    /// Records the output and streams it. The replay lock is held across
    /// both, so an attach either sees the chunk in its snapshot or receives
    /// it live, never neither and never both.
    fn push_output(&self, bytes: &[u8]) -> u64 {
        let mut log = self.replay.lock().unwrap();
        let seq = log.push_output(bytes).unwrap_or_else(|_| log.sequence());
        self.send_locked(&Envelope::PtyData {
            id: self.id,
            seq,
            bytes: bytes.to_vec(),
        });
        seq
    }

    /// Sends without taking any pty lock except the client map (caller may
    /// already hold the replay lock).
    fn send_locked(&self, envelope: &Envelope) {
        let clients: Vec<Emit> = self.clients.lock().unwrap().values().cloned().collect();
        for emit in clients {
            emit(envelope.clone());
        }
    }

    pub(super) fn facts(&self) -> PtyFacts {
        let info = self.info.lock().unwrap();
        PtyFacts {
            cwd: info.cwd.clone(),
            title: info.title.clone(),
            agent: info.agent.clone(),
        }
    }

    pub(super) fn listable(&self) -> PtyInfo {
        let info = self.info.lock().unwrap();
        PtyInfo {
            id: self.id,
            cols: info.cols,
            rows: info.rows,
            cwd: info.cwd.clone(),
            title: info.title.clone(),
            agent: info.agent.clone(),
            exit: info.exit.clone(),
            clients: self.clients.lock().unwrap().len() as u32,
            started_ms: info.started_ms,
        }
    }

    /// The events after `after_seq` (0: everything still retained), with the
    /// sequence live data continues at. Caller must hold `replay`.
    pub(super) fn snapshot_locked(&self, log: &ReplayLog, after_seq: u64) -> PtySnapshot {
        let events = if after_seq == 0 {
            log.replay_all().unwrap_or_default()
        } else {
            log.replay_after(after_seq).unwrap_or_default()
        };
        let mut events: Vec<PtyEvent> = events
            .into_iter()
            .map(|event| match event {
                CoreEvent::Output { bytes } => PtyEvent::Output { bytes },
                CoreEvent::Resize { cols, rows } => PtyEvent::Resize { cols, rows },
            })
            .collect();
        let mut truncated = after_seq == 0 && !log.is_complete();
        if after_seq > 0 && events.is_empty() && log.sequence() > after_seq {
            truncated = true;
            events = log
                .replay_all()
                .unwrap_or_default()
                .into_iter()
                .map(|event| match event {
                    CoreEvent::Output { bytes } => PtyEvent::Output { bytes },
                    CoreEvent::Resize { cols, rows } => PtyEvent::Resize { cols, rows },
                })
                .collect();
        }
        let (cols, rows) = self.info.lock().unwrap().cols_rows();
        PtySnapshot {
            id: self.id,
            sequence: log.sequence(),
            cols,
            rows,
            truncated,
            events,
            facts: self.facts(),
            exit: self.info.lock().unwrap().exit.clone(),
        }
    }
}

impl PtyState {
    fn cols_rows(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }
}

pub(super) fn apply_size(pty: &Pty, cols: u16, rows: u16) {
    let master = pty.master.lock().unwrap();
    // Record the resize so a replay starts at the right size.
    let is_live = {
        let info = pty.info.lock().unwrap();
        info.exit.is_none()
    };
    if is_live {
        let _ = pty.replay.lock().unwrap().push_resize(cols, rows);
    }
    if let Some(master) = master.as_ref() {
        let _ = master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }
}

/// Waits for the reader to finish after the process ended: as long as output
/// still comes, or waits only for the client's credit (a slow client must not
/// lose the end of a long output); `DRAIN` of quiet gives up on it (a
/// background process holding the terminal). Ending the window (a close, or
/// the session ending) ends the reader, so this ends too.
pub(super) fn wait_for_the_last_output(reader_done: &mpsc::Receiver<()>, window: &Window) {
    let mut seen = window.sent();
    while let Err(RecvTimeoutError::Timeout) = reader_done.recv_timeout(DRAIN) {
        let now = window.sent();
        if now == seen && !window.is_full() {
            return;
        }
        seen = now;
    }
}

/// Reads output in chunks while the window has room, until the terminal
/// ends or the reader does. Each chunk is recorded in the replay log and
/// streamed to whoever is attached (nobody watches; it is still recorded).
pub(super) fn pump(mut reader: impl Read, pty: &Pty) {
    let mut buffer = vec![0u8; PTY_CHUNK];
    while let Some(room) = pty.window.wait_for_room() {
        let room = (room as usize).min(PTY_CHUNK);
        let read = match reader.read(&mut buffer[..room]) {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        let ended = pty.ended.lock().unwrap();
        if *ended {
            return;
        }
        pty.window.state.lock().unwrap().0 += read as u64;
        pty.window.sent.fetch_add(read as u64, Ordering::SeqCst);
        let chunk = buffer[..read].to_vec();
        drop(ended);
        pty.push_output(&chunk);
    }
}

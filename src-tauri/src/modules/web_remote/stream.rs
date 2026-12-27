//! One terminal's output, streamed to a browser viewer.
//!
//! The viewer reads the session's replay log, never the desktop's credit
//! stream: watching costs the desktop nothing. On connect it gets the size,
//! the theme and a snapshot; afterwards only what the log appended. A
//! reconnect resumes from its last event id, and a viewer that fell past the
//! retained log gets a fresh snapshot instead of a gap.

use crate::modules::pty::control::{Client, SharedControl};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};

/// Mirror of Solid `pty::terminal_colors::TerminalColors` (that module is
/// private in this checkpoint). I converts when wiring the real stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalColors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
    pub palette: [[u8; 3]; 16],
}

/// Local replay DTOs: Solid `pty` exposes no replay log yet. I wires these
/// to the real PtyState stream API; shapes match the React wire (`run`/`drain`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayEvent {
    Output {
        bytes: Vec<u8>,
    },
    #[cfg(test)]
    Resize {
        cols: u16,
        rows: u16,
    },
}
impl ReplayEvent {
    pub fn sequence_len(&self) -> u64 {
        match self {
            Self::Output { bytes } => bytes.len() as u64,
            #[cfg(test)]
            Self::Resize { .. } => 1,
        }
    }
}
#[derive(Clone, Debug)]
pub struct ReplaySnapshot {
    pub cols: u16,
    pub rows: u16,
    pub truncated: bool,
    pub sequence: u64,
    pub events: Vec<ReplayEvent>,
    /// The grids the output was written for: byte offset, columns, rows.
    pub sizes: Vec<(usize, u16, u16)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayError {
    InvalidCheckpoint,
    Truncated,
}

use super::devices::DeviceStore;
use super::sse::{self, Item};
#[cfg(test)]
use super::tabs::TabRegistry;

/// Streams one device may hold at once.
pub const MAX_STREAMS_PER_DEVICE: usize = 16;
/// Bytes a viewer may fall behind before it is rebuilt from a snapshot.
pub const LAG_BYTES: usize = 2 * 1024 * 1024;
/// Most events one pass sends: control, meta, snapshot, resize, data and exit.
const PASS_EVENTS: usize = 6;
/// How often a quiet terminal is re-checked, so an exit is never missed.
const IDLE_POLL: Duration = Duration::from_secs(1);

/// A terminal as a viewer needs it. Implemented over a live [`Session`], and
/// over a fake in tests.
pub(crate) trait Terminal: Send + Sync {
    fn control(&self) -> Option<&SharedControl> {
        None
    }
    fn notify_desktop(&self) {}
    fn subscribe(&self) -> watch::Receiver<u64>;
    fn snapshot(&self) -> ReplaySnapshot;
    fn replay_after(&self, checkpoint: u64) -> Result<Vec<ReplayEvent>, ReplayError>;
    fn exit_code(&self) -> Option<i32>;
    fn theme(&self) -> Option<TerminalColors>;
    /// Spawn generation of the underlying session; `None` for fakes that
    /// cannot distinguish a recycled numeric id. Callers pin this at open
    /// and revalidate before every write/resize/stream chunk.
    fn generation(&self) -> Option<u64> {
        None
    }
    /// Typing shares the session's ordered writer queue with the desktop; it
    /// never takes the attachment lease.
    fn write_remote<'a>(
        &'a self,
        bytes: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>>;
    /// The caller holds the control lock during resize.
    fn resize_remote(&self, cols: u16, rows: u16) -> Result<(), String>;
    /// Nobody uses it, so a pane that is not shown may resize it.
    fn unused(&self) -> bool {
        false
    }
    /// The live grid, for terminals whose log carries no resize events.
    fn size(&self) -> Option<(u16, u16)> {
        None
    }
}

/// Production terminal resolution is I's wiring: Solid `PtyState` has no
/// `session(id)`/replay API in this checkpoint, so `AppSessions` (below)
/// fails closed (returns `None`) instead of substituting a mock.
/// Finds live terminals by PTY id.
pub(crate) trait PtySessions: Send + Sync {
    fn terminal(&self, id: u32) -> Option<Arc<dyn Terminal>>;
}

pub(crate) struct AppSessions(pub tauri::AppHandle);

struct SolidTerminal {
    app: tauri::AppHandle,
    id: u32,
    control: SharedControl,
    session: Arc<crate::modules::pty::session::Session>,
}
impl Terminal for SolidTerminal {
    fn control(&self) -> Option<&SharedControl> {
        Some(&self.control)
    }
    fn notify_desktop(&self) {
        use tauri::Emitter;
        if let Some((cols, rows)) = self.size() {
            let _ = self
                .app
                .emit_to("main", "tyller:pty-taken", (self.id, cols, rows));
        }
    }
    fn subscribe(&self) -> watch::Receiver<u64> {
        self.session.replay_subscribe()
    }
    fn snapshot(&self) -> ReplaySnapshot {
        let crate::modules::pty::queue::ReplayLog {
            seq,
            bytes,
            sizes,
            cut,
        } = self.session.replay_view();
        let (cols, rows) = self.session.size_now().unwrap_or((80, 24));
        ReplaySnapshot {
            cols,
            rows,
            truncated: cut,
            sequence: seq,
            events: if bytes.is_empty() {
                vec![]
            } else {
                vec![ReplayEvent::Output { bytes }]
            },
            sizes,
        }
    }
    fn replay_after(&self, checkpoint: u64) -> Result<Vec<ReplayEvent>, ReplayError> {
        use crate::modules::pty::queue::ReplaySince;
        match self.session.replay_since(checkpoint) {
            ReplaySince::Cut => Err(ReplayError::Truncated),
            ReplaySince::Ahead => Err(ReplayError::InvalidCheckpoint),
            ReplaySince::Bytes(bytes) if bytes.is_empty() => Ok(vec![]),
            ReplaySince::Bytes(bytes) => Ok(vec![ReplayEvent::Output { bytes }]),
        }
    }
    fn exit_code(&self) -> Option<i32> {
        self.session.exit_code_now()
    }
    fn generation(&self) -> Option<u64> {
        Some(self.session.generation)
    }
    fn theme(&self) -> Option<TerminalColors> {
        self.session.colors_now().map(|c| TerminalColors {
            foreground: rgb3(c.foreground),
            background: rgb3(c.background),
            cursor: rgb3(c.cursor),
            palette: c.palette.map(rgb3),
        })
    }
    fn write_remote<'a>(
        &'a self,
        bytes: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        let s = self.session.clone();
        Box::pin(async move { s.write(bytes).await })
    }
    fn resize_remote(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.session.resize(portable_pty::PtySize {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        })
    }
    fn size(&self) -> Option<(u16, u16)> {
        self.session.size_now()
    }
    fn unused(&self) -> bool {
        self.session.unused()
    }
}
fn rgb3(rgb: crate::modules::pty::terminal_colors::Rgb) -> [u8; 3] {
    rgb
}

impl PtySessions for AppSessions {
    fn terminal(&self, id: u32) -> Option<Arc<dyn Terminal>> {
        use tauri::Manager as _;
        let state = self.0.try_state::<crate::modules::pty::PtyState>()?;
        let session = state.session_handle(id)?;
        Some(Arc::new(SolidTerminal {
            app: self.0.clone(),
            id,
            control: state.control(id, &session),
            session,
        }))
    }
}

/// Per-device stream accounting, so one browser tab cannot exhaust the host.
#[derive(Default)]
pub struct StreamLimits {
    counts: Mutex<HashMap<String, usize>>,
}

impl StreamLimits {
    pub fn acquire(self: &Arc<Self>, device: &str) -> Option<StreamSlot> {
        let mut counts = self.counts.lock().unwrap();
        let count = counts.entry(device.to_string()).or_default();
        if *count >= MAX_STREAMS_PER_DEVICE {
            return None;
        }
        *count += 1;
        Some(StreamSlot {
            viewer: None,
            limits: self.clone(),
            device: device.to_string(),
        })
    }

    fn release(&self, device: &str) {
        let mut counts = self.counts.lock().unwrap();
        if let Some(count) = counts.get_mut(device) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(device);
            }
        }
    }
}

pub struct StreamSlot {
    pub(crate) viewer: Option<Client>,
    limits: Arc<StreamLimits>,
    device: String,
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        self.limits.release(&self.device);
    }
}

/// Whether a PTY belongs to a tab a viewer can see. Ids that are not listed
/// are not even told apart from ids that do not exist.
#[cfg(test)]
pub fn listed(tabs: &TabRegistry, id: u32) -> bool {
    tabs.pty_ids().contains(&id)
}

struct Cursor {
    /// Sequence the next event starts after.
    sequence: u64,
    /// Output bytes sent since the last snapshot, for the lag check.
    since_snapshot: usize,
    /// Grid the viewer last heard about.
    size: Option<(u16, u16)>,
}

/// Serves one viewer until it disconnects, its terminal exits or its device
/// is revoked.
#[cfg(test)]
pub(crate) async fn run(
    terminal: Arc<dyn Terminal>,
    resume: Option<u64>,
    tx: mpsc::Sender<Item>,
    devices: Arc<DeviceStore>,
    device_id: String,
    _slot: StreamSlot,
) {
    run_scoped(terminal, resume, tx, devices, device_id, _slot, None).await
}

/// Scoped variant: `revalidate` is checked immediately before every
/// snapshot/drain chunk; `None` keeps the legacy device-revocation check.
pub(crate) async fn run_scoped(
    terminal: Arc<dyn Terminal>,
    resume: Option<u64>,
    tx: mpsc::Sender<Item>,
    devices: Arc<DeviceStore>,
    device_id: String,
    _slot: StreamSlot,
    revalidate: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
) {
    let mut last_control = None;
    let mut notices = terminal.subscribe();
    let mut device_updates = devices.subscribe();
    let mut ticker = tokio::time::interval(IDLE_POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut cursor = Cursor {
        sequence: 0,
        since_snapshot: 0,
        size: None,
    };
    // The first pass opens the stream: resume by id, or send a snapshot.
    let mut resume_from = resume;
    let mut started = false;
    let mut failed_at: Option<u64> = None;
    loop {
        // Room first, then read the log: output a slow page has no room for
        // stays in the log instead of being dropped. The permits only prove
        // the room; this task is the queue's one sender, so it stays free.
        match tx.reserve_many(PASS_EVENTS).await {
            Ok(room) => drop(room),
            Err(_) => break,
        }
        // Waiting may have outlived the device.
        if !devices.contains(&device_id) {
            break;
        }
        // Revalidate immediately before every chunk (removal during replay).
        if let Some(check) = &revalidate {
            if !check() {
                break;
            }
        }
        if let (Some(control), Some(viewer)) = (terminal.control(), &_slot.viewer) {
            let status = control.lock().await.status(viewer);
            if last_control != Some(status) {
                sse::send(&tx, sse::event(None, "control", status));
                last_control = Some(status);
            }
        }
        if !started {
            started = true;
            match resume_from.take() {
                Some(sequence) => cursor.sequence = sequence,
                None => send_snapshot(&terminal, &tx, &mut cursor),
            }
        }
        // Another view resized the shell: the log has no event for it. Sent
        // before the output, since the shell redraws its prompt after SIGWINCH.
        if let Some(now) = terminal.size() {
            if cursor.size != Some(now) {
                cursor.size = Some(now);
                let data = serde_json::json!({ "cols": now.0, "rows": now.1 }).to_string();
                sse::send(&tx, sse::event(Some(cursor.sequence), "resize", &data));
            }
        }
        let before = cursor.sequence;
        let more = match drain(&terminal, &tx, &mut cursor) {
            Ok(more) => {
                failed_at = None;
                more
            }
            Err(()) => {
                // A log that cannot serve even the snapshot's own sequence is
                // broken: rebuild once, then end instead of spinning.
                if failed_at == Some(before) {
                    break;
                }
                failed_at = Some(before);
                send_snapshot(&terminal, &tx, &mut cursor);
                continue;
            }
        };
        if cursor.since_snapshot > LAG_BYTES {
            send_snapshot(&terminal, &tx, &mut cursor);
            continue;
        }
        if more {
            continue;
        }
        if let Some(code) = terminal.exit_code() {
            let data = serde_json::json!({ "code": code }).to_string();
            sse::send(&tx, sse::event(Some(cursor.sequence), "exit", &data));
            break;
        }
        tokio::select! {
            _ = tx.closed() => break,
            _ = ticker.tick() => {}
            _ = notices.changed() => {}
            _ = device_updates.changed() => {}
        }
    }
}

fn send_snapshot(terminal: &Arc<dyn Terminal>, tx: &mpsc::Sender<Item>, cursor: &mut Cursor) {
    let snapshot = terminal.snapshot();
    let meta = serde_json::json!({
        "cols": snapshot.cols,
        "rows": snapshot.rows,
        "truncated": snapshot.truncated,
        "theme": terminal.theme(),
        "sizes": snapshot.sizes,
    })
    .to_string();
    sse::send(tx, sse::event(None, "meta", &meta));
    let mut bytes = Vec::new();
    for event in &snapshot.events {
        match event {
            ReplayEvent::Output { bytes: chunk } => bytes.extend_from_slice(chunk),
            #[cfg(test)]
            ReplayEvent::Resize { .. } => {}
        }
    }
    let data = super::server::base64(&bytes);
    sse::send(tx, sse::event(Some(snapshot.sequence), "snapshot", &data));
    cursor.sequence = snapshot.sequence;
    cursor.since_snapshot = 0;
    cursor.size = Some((snapshot.cols, snapshot.rows));
}

/// Sends the next event the log holds after the cursor; true while there may
/// be more. `Err` means the log no longer reaches back that far: only a
/// snapshot can repair it.
fn drain(
    terminal: &Arc<dyn Terminal>,
    tx: &mpsc::Sender<Item>,
    cursor: &mut Cursor,
) -> Result<bool, ()> {
    let events = terminal.replay_after(cursor.sequence).map_err(|_| ())?;
    let Some(event) = events.into_iter().next() else {
        return Ok(false);
    };
    cursor.sequence += event.sequence_len();
    match event {
        ReplayEvent::Output { bytes } => {
            cursor.since_snapshot += bytes.len();
            // The caller sends a snapshot instead.
            if cursor.since_snapshot <= LAG_BYTES {
                let data = super::server::base64(&bytes);
                sse::send(tx, sse::event(Some(cursor.sequence), "data", &data));
            }
        }
        #[cfg(test)]
        ReplayEvent::Resize { cols, rows } => {
            cursor.size = Some((cols, rows));
            let data = serde_json::json!({ "cols": cols, "rows": rows }).to_string();
            sse::send(tx, sse::event(Some(cursor.sequence), "resize", &data));
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests;

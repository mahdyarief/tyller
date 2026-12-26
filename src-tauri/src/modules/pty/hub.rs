//! The PTY transport hub: one thread for the whole process, serving every
//! webview's multiplexed output stream.
//!
//! The frontend keeps exactly one `poll` request outstanding per webview. The
//! hub holds that request's responder until at least one attached PTY is due
//! according to its presentation class, then answers with framed data for every
//! PTY whose deadline is within one interactive tick (aligned wakeups).
//! Acknowledgements ride on the next poll; an ack-only request is the exception.
//!
//! All scheduling state is owned by [`HubCore`], which is plain data driven by
//! explicit time, so it is tested without threads or a webview. [`Hub`] is the
//! thin shell: an inbox, a wake-up, and the thread that runs the core.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tyller_pty_core::output::MAX_IN_FLIGHT_BYTES;
#[cfg(test)]
use tyller_pty_core::presentation::IMMEDIATE_BYTES;
use tyller_pty_core::presentation::{coalesce_delay, ALIGN_WINDOW};
use tyller_pty_core::wake::Wake;

use super::gate::StreamTokens;
use super::presentation::PresentationClass;
use super::queue::{Deadline, NativeControl, OutputQueue, Summary};
use super::wire::{Ack, ResponseBuilder, StreamRequest, MAX_FRAME_PAYLOAD};
use crate::modules::stream_admission::os_token;
#[cfg(test)]
use crate::modules::stream_admission::{random_token, TOKEN_UNAVAILABLE};

/// A held poll is answered with an empty response this often, so a webview
/// that silently dropped the request recovers and an idle stream proves life.
pub(super) const KEEPALIVE: Duration = Duration::from_secs(30);
/// At most this much of one terminal goes into one response. Half the credit
/// window leaves room to send the next batch while the frontend is still
/// parsing this one, so a flood pipelines instead of ping-ponging, and several
/// floods share a response.
const PER_PTY_RESPONSE_BYTES: usize = MAX_IN_FLIGHT_BYTES / 2;
/// Guard against a zero-length sleep when the next deadline is already due
/// but could not be served (for example, the queue closed concurrently).
const MIN_SLEEP: Duration = Duration::from_millis(1);

pub(super) const STATUS_OK: u16 = 200;
pub(super) const STATUS_FORBIDDEN: u16 = 403;
pub(super) const STATUS_SUPERSEDED: u16 = 409;
pub(super) const STATUS_GONE: u16 = 410;

pub(super) trait Reply: Send {
    fn send(self: Box<Self>, status: u16, body: Vec<u8>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Endpoint {
    Poll,
    Ack,
}

pub(super) enum Command {
    /// A page (re)attaches: new token, previous held poll released, and every
    /// PTY of the webview detached until the new page acknowledges it. When no
    /// unguessable token can be made the stream stays closed and the reply
    /// carries why.
    OpenStream {
        label: Arc<str>,
        reply: Box<dyn FnOnce(Result<u64, &'static str>) + Send>,
    },
    /// The page navigated away. Its token dies with it.
    ResetWebview {
        label: Arc<str>,
    },
    RemoveWebview {
        label: Arc<str>,
    },
    MoveView {
        id: u32,
        label: Arc<str>,
    },
    Register {
        id: u32,
        label: Arc<str>,
        queue: Arc<OutputQueue>,
        class: PresentationClass,
    },
    Unregister {
        id: u32,
    },
    /// `seq` is the frontend's counter for presentation reports. Commands run
    /// on a multi-threaded runtime and can arrive out of order, so each
    /// terminal keeps the class of the newest report that named it.
    SetPresentation {
        label: Arc<str>,
        ids: Vec<u32>,
        class: PresentationClass,
        seq: u64,
    },
    WindowHidden {
        label: Arc<str>,
        hidden: bool,
    },
    Request {
        label: Arc<str>,
        endpoint: Endpoint,
        request: StreamRequest,
        reply: Box<dyn Reply>,
    },
}

#[derive(Default)]
pub(super) struct HubStats {
    wakeups: AtomicU64,
    polls: AtomicU64,
    ack_requests: AtomicU64,
    rejected_requests: AtomicU64,
    responses: AtomicU64,
    keepalives: AtomicU64,
    data_frames: AtomicU64,
    data_bytes: AtomicU64,
    sync_frames: AtomicU64,
    exit_frames: AtomicU64,
    failed_frames: AtomicU64,
    unknown_acks: AtomicU64,
}

impl HubStats {
    fn bump(counter: &AtomicU64, by: u64) {
        counter.fetch_add(by, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> HubDiagnostics {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        HubDiagnostics {
            wakeups: load(&self.wakeups),
            polls: load(&self.polls),
            ack_requests: load(&self.ack_requests),
            rejected_requests: load(&self.rejected_requests),
            responses: load(&self.responses),
            keepalives: load(&self.keepalives),
            data_frames: load(&self.data_frames),
            data_bytes: load(&self.data_bytes),
            sync_frames: load(&self.sync_frames),
            exit_frames: load(&self.exit_frames),
            failed_frames: load(&self.failed_frames),
            unknown_acks: load(&self.unknown_acks),
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(super) struct HubDiagnostics {
    pub(super) wakeups: u64,
    pub(super) polls: u64,
    pub(super) ack_requests: u64,
    pub(super) rejected_requests: u64,
    pub(super) responses: u64,
    pub(super) keepalives: u64,
    pub(super) data_frames: u64,
    pub(super) data_bytes: u64,
    pub(super) sync_frames: u64,
    pub(super) exit_frames: u64,
    pub(super) failed_frames: u64,
    pub(super) unknown_acks: u64,
}

pub(super) type TokenSource = Box<dyn FnMut() -> Result<u64, &'static str> + Send>;

mod scheduler;
pub(super) use scheduler::HubCore;

struct Shared {
    inbox: Mutex<Vec<Command>>,
    wake: Arc<Wake>,
    started: Once,
    stats: Arc<HubStats>,
    tokens: Arc<StreamTokens>,
}

/// Cheap, cloneable handle to the process-wide hub thread. The thread starts
/// on first use, so an app that never opens a terminal pays nothing.
#[derive(Clone)]
pub struct Hub {
    shared: Arc<Shared>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                inbox: Mutex::new(Vec::new()),
                wake: Arc::new(Wake::default()),
                started: Once::new(),
                stats: Arc::new(HubStats::default()),
                tokens: Arc::new(StreamTokens::default()),
            }),
        }
    }

    pub(super) fn tokens(&self) -> &StreamTokens {
        &self.shared.tokens
    }

    #[cfg(test)]
    pub(super) fn started(&self) -> bool {
        self.shared.started.is_completed()
    }

    pub(super) fn wake(&self) -> Arc<Wake> {
        self.shared.wake.clone()
    }

    pub(super) fn diagnostics(&self) -> HubDiagnostics {
        self.shared.stats.snapshot()
    }

    pub(super) fn submit(&self, command: Command) {
        self.shared.started.call_once(|| {
            let shared = self.shared.clone();
            std::thread::Builder::new()
                .name("tyller-pty-hub".into())
                .stack_size(256 * 1024)
                .spawn(move || run(shared))
                .expect("spawn pty hub thread");
        });
        self.shared
            .inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(command);
        self.shared.wake.poke();
    }
}

fn run(shared: Arc<Shared>) {
    let mut core = HubCore::new(
        Box::new(os_token),
        shared.tokens.clone(),
        shared.stats.clone(),
    );
    loop {
        let commands =
            std::mem::take(&mut *shared.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        let now = Instant::now();
        for command in commands {
            core.apply(command, now);
        }
        let next = core.step(Instant::now());
        HubStats::bump(&shared.stats.wakeups, 1);
        shared
            .wake
            .wait(next.map(|deadline| deadline.saturating_duration_since(Instant::now())));
    }
}

#[cfg(test)]
#[path = "tests/hub.rs"]
mod tests;

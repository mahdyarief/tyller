//! One PTY's output queue: the reader appends, the hub takes frames out, and
//! cumulative acknowledgements release credit. A single mutex covers the
//! bytes, the credit and the exit state so reader completion, acknowledgements
//! and wakeups can never miss each other.
//!
//! Locking: a queue's mutex is a leaf. The hub thread owns its scheduling state
//! outright (no hub mutex exists) and only ever locks one queue at a time, and
//! a queue never takes another lock while holding its own; it pokes the hub's
//! [`Wake`] only after releasing it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::output::{InvalidBoundary, OutputCredit, MAX_BUFFERED_BYTES};
use super::presentation::{coalesce_delay, PresentationClass, IMMEDIATE_BYTES};
use super::wake::Wake;

/// Capacity above which an emptied pending buffer is released instead of kept.
const RETAINED_CAPACITY: usize = 64 * 1024;

struct QueueState {
    native: Option<NativeOutput>,
    pending: VecDeque<u8>,
    pending_since: Option<Instant>,
    credit: OutputCredit,
    last_sent_at: Option<Instant>,
    reader_done: bool,
    failure: Option<&'static str>,
    exit_ack_deadline: Option<(Instant, Duration)>,
    exit_code: Option<i32>,
    drain_timed_out: bool,
    /// The exit frame was handed to the transport (or nobody can take it).
    finished: bool,
    /// Extra bytes the reader may retain beyond `MAX_BUFFERED_BYTES`.
    overdraft: usize,
}

#[derive(Default)]
struct NativeOutput {
    visible: bool,
    dirty_at: Option<Instant>,
    coalesce_bytes: usize,
    signaled: bool,
    reset: Option<u64>,
    #[cfg(feature = "native-vt")]
    full: bool,
    generation: u64,
    actual_ack: u64,
}

pub(super) enum NativeControl {
    Reset(u64),
    Dirty,
}

#[cfg(feature = "native-vt")]
pub(super) struct NativeCapture {
    generation: u64,
    pub full: bool,
}

impl QueueState {
    /// Something still has to cross the transport. The exit deadline bounds
    /// this so a stalled frontend can never pin a finished shell forever.
    fn undelivered(&self) -> bool {
        !self.pending.is_empty()
            || self.credit.in_flight_chunks() > 0
            || self.native_needs_frame()
            || (self.exit_code.is_some() && !self.finished)
    }

    fn native_needs_frame(&self) -> bool {
        self.native
            .as_ref()
            .is_some_and(|state| state.visible && state.dirty_at.is_some())
    }

    fn reset_native(&mut self, visible: bool, now: Instant) {
        self.clear_pending();
        if !visible {
            self.pending = VecDeque::new();
        }
        self.credit.discard_in_flight();
        let native = self.native.as_mut().expect("native output");
        *native = NativeOutput {
            visible,
            dirty_at: visible.then_some(now),
            reset: visible.then(|| self.credit.sent_bytes()),
            #[cfg(feature = "native-vt")]
            full: true,
            generation: native.generation.wrapping_add(1),
            actual_ack: native.actual_ack,
            ..NativeOutput::default()
        };
    }

    fn renew_deadline(&mut self) {
        if let Some((deadline, timeout)) = &mut self.exit_ack_deadline {
            *deadline = Instant::now() + *timeout;
        }
    }

    fn clear_pending(&mut self) {
        self.pending.clear();
        self.pending_since = None;
        if self.pending.capacity() > RETAINED_CAPACITY {
            self.pending = VecDeque::new();
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Summary {
    pub native: bool,
    pub native_needs_frame: bool,
    pub pending_len: usize,
    pub pending_since: Option<Instant>,
    pub last_sent_at: Option<Instant>,
    pub room: usize,
    pub in_flight_bytes: usize,
    pub in_flight_chunks: usize,
    pub sent: u64,
    pub acknowledged: u64,
    pub reader_done: bool,
    pub failure: Option<&'static str>,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
    pub finished: bool,
}

impl Summary {
    /// Every data frame is delivered and acknowledged and the reader reached
    /// EOF, so the exit frame can follow the data without reordering it.
    pub fn exit_ready(&self) -> bool {
        self.exit_code.is_some()
            && !self.finished
            && (self.timed_out
                || (self.reader_done
                    && !self.native_needs_frame
                    && self.pending_len == 0
                    && self.in_flight_chunks == 0))
    }

    /// Native is idle only because it waits on this PTY's acknowledgement.
    pub fn waits_for_ack(&self) -> bool {
        self.in_flight_bytes > 0
            && ((self.pending_len > 0 && self.room == 0)
                || (self.pending_len == 0
                    && ((self.native && self.room == 0)
                        || self.reader_done
                        || self.exit_code.is_some())))
    }

    /// Exit status to report: delivery failures override the child's status.
    pub fn final_exit_code(&self) -> Option<i32> {
        self.exit_code.map(|code| {
            if self.timed_out || self.failure.is_some() {
                -1
            } else {
                code
            }
        })
    }
}

pub(super) enum Deadline {
    /// No exit drain is pending.
    None,
    Armed(Instant),
    Expired,
}

pub(super) struct OutputQueue {
    /// Bounded replay tap for web-remote viewers (integrator wiring).
    pub(super) replay: Mutex<ReplayTap>,
    pub(super) replay_watch: tokio::sync::watch::Sender<u64>,
    /// A window reports this terminal on screen, even if the window is hidden.
    shown: AtomicBool,
    /// A window holds this terminal, also in a tab it does not show.
    attached: AtomicBool,
    state: Mutex<QueueState>,
    changed: Condvar,
    /// Reader-visible fast path: set when output is discarded for any reason.
    closed: AtomicBool,
    /// Explicit close (user, window destroyed, session dropped); unlike a
    /// delivery timeout, nobody is left to receive an exit frame.
    abandoned: AtomicBool,
    wake: Option<Arc<Wake>>,
}

#[derive(Default)]
pub(super) struct ReplayTap {
    pub seq: u64,
    pub base_seq: u64,
    pub bytes: VecDeque<u8>,
    /// Each grid (columns, rows) and the sequence its output starts after.
    pub sizes: VecDeque<(u64, u16, u16)>,
    /// A grid was forgotten although its output is still here.
    sizes_cut: bool,
}

/// Raw output kept for viewers that open or come back.
const REPLAY_BYTES: usize = 2 * 1024 * 1024;

impl ReplayTap {
    fn append(&mut self, bytes: &[u8]) {
        self.seq += bytes.len() as u64;
        let kept = &bytes[bytes.len().saturating_sub(REPLAY_BYTES)..];
        let over = (self.bytes.len() + kept.len()).saturating_sub(REPLAY_BYTES);
        self.bytes.drain(..over);
        self.bytes.extend(kept);
        self.base_seq = self.seq - self.bytes.len() as u64;
    }

    fn after(&self, at: usize) -> Vec<u8> {
        let (first, second) = self.bytes.as_slices();
        let second_at = at.saturating_sub(first.len());
        [first.get(at..).unwrap_or(&[]), &second[second_at..]].concat()
    }
}

/// The replay log as a viewer gets it.
pub(crate) struct ReplayLog {
    pub seq: u64,
    pub bytes: Vec<u8>,
    /// The grids its bytes were written for, by offset.
    pub sizes: Vec<(usize, u16, u16)>,
    /// The log no longer holds the whole terminal.
    pub cut: bool,
}

pub(crate) enum ReplaySince {
    Bytes(Vec<u8>),
    /// Older than the log.
    Cut,
    /// Not written yet.
    Ahead,
}

/// Where a log that lost its front can start: a line or a sequence of its
/// own, never the rest of a sequence or a character.
pub(super) fn safe_start(bytes: &[u8]) -> usize {
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'\n' => return at + 1,
            // `ESC \` ends the sequence that was cut.
            0x1b if bytes.get(at + 1) != Some(&b'\\') => return at,
            _ => {}
        }
    }
    bytes.len()
}

/// The shell waits at a prompt its log shows whole: the last prompt mark is no
/// command, and no program entered its own screen before the log starts.
#[cfg(any(feature = "native-vt", test))]
pub(super) fn idle_shell(bytes: &[u8]) -> bool {
    let mut prompt = false;
    let mut inside = false;
    for at in memchr::memchr_iter(0x1b, bytes) {
        let rest = &bytes[at + 1..];
        if let Some(mark) = rest.strip_prefix(b"]133;") {
            match mark.first() {
                Some(b'A') => prompt = true,
                Some(b'C') => prompt = false,
                _ => {}
            }
        } else if let Some(modes) = rest.strip_prefix(b"[?") {
            let end = modes
                .iter()
                .position(|b| !b.is_ascii_digit() && *b != b';')
                .unwrap_or(modes.len());
            let screen = modes[..end]
                .split(|b| *b == b';')
                .any(|mode| matches!(mode, b"47" | b"1047" | b"1049"));
            match modes.get(end) {
                Some(b'h') if screen => inside = true,
                Some(b'l') if screen && !inside => return false,
                Some(b'l') if screen => inside = false,
                _ => {}
            }
        }
    }
    prompt && !inside
}

/// shortcut: output older than this many size changes replays at the oldest
/// one kept; raise it when a long log is seen to wrap wrongly.
const MAX_REPLAY_SIZES: usize = 64;

impl OutputQueue {
    pub fn new(wake: Option<Arc<Wake>>) -> Self {
        Self {
            replay: Mutex::new(ReplayTap::default()),
            replay_watch: tokio::sync::watch::channel(0u64).0,
            shown: AtomicBool::new(false),
            attached: AtomicBool::new(false),
            state: Mutex::new(QueueState {
                native: None,
                pending: VecDeque::new(),
                pending_since: None,
                credit: OutputCredit::default(),
                last_sent_at: None,
                reader_done: false,
                failure: None,
                exit_ack_deadline: None,
                exit_code: None,
                drain_timed_out: false,
                finished: false,
                overdraft: 0,
            }),
            changed: Condvar::new(),
            closed: AtomicBool::new(false),
            abandoned: AtomicBool::new(false),
            wake,
        }
    }

    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn poke(&self) {
        if let Some(wake) = &self.wake {
            wake.poke();
        }
    }

    /// Lock-free check for the reader's hot loop.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn is_abandoned(&self) -> bool {
        self.abandoned.load(Ordering::Acquire)
    }

    pub fn summary(&self) -> Summary {
        let state = self.lock();
        Summary {
            native: state.native.is_some(),
            native_needs_frame: state.native_needs_frame(),
            pending_len: state.pending.len(),
            pending_since: state.pending_since,
            last_sent_at: state.last_sent_at,
            room: state.credit.room(),
            in_flight_bytes: state.credit.in_flight_bytes(),
            in_flight_chunks: state.credit.in_flight_chunks(),
            sent: state.credit.sent_bytes(),
            acknowledged: state.credit.acknowledged_bytes(),
            reader_done: state.reader_done,
            failure: state.failure,
            timed_out: state.drain_timed_out,
            exit_code: state.exit_code,
            finished: state.finished,
        }
    }

    #[cfg(feature = "native-vt")]
    pub fn enable_native(&self) {
        self.lock().native = Some(NativeOutput::default());
    }

    pub fn set_native_visible(&self, visible: bool, now: Instant) {
        let mut state = self.lock();
        if !self.is_closed() && state.native.as_ref().is_some_and(|n| n.visible != visible) {
            state.reset_native(visible, now);
            self.changed.notify_all();
        }
    }

    pub fn restart_native(&self, now: Instant) {
        let mut state = self.lock();
        if self.is_closed() {
            return;
        }
        if let Some(visible) = state.native.as_ref().map(|native| native.visible) {
            state.reset_native(visible, now);
        }
    }

    #[cfg(feature = "native-vt")]
    pub fn native_acknowledged(&self) -> u64 {
        self.lock()
            .native
            .as_ref()
            .expect("native output")
            .actual_ack
    }

    #[cfg(feature = "native-vt")]
    pub fn dirty_native(&self, at: Instant) {
        self.schedule_native(at, 0);
    }

    #[cfg(feature = "native-vt")]
    pub fn dirty_native_output(&self, at: Instant, bytes: usize) {
        self.schedule_native(at, bytes);
    }

    #[cfg(feature = "native-vt")]
    fn schedule_native(&self, at: Instant, bytes: usize) {
        let mut state = self.lock();
        let native = state.native.as_mut().expect("native output");
        if !native.visible {
            return;
        }
        if native.dirty_at.is_none_or(|old| at < old) || (native.coalesce_bytes != 0 && bytes == 0)
        {
            native.dirty_at = Some(at);
            native.coalesce_bytes = bytes;
        } else if native.coalesce_bytes != 0 {
            let was_due = native.coalesce_bytes >= IMMEDIATE_BYTES;
            native.coalesce_bytes = native.coalesce_bytes.saturating_add(bytes);
            if was_due || native.coalesce_bytes < IMMEDIATE_BYTES {
                return;
            }
        } else {
            return;
        }
        drop(state);
        self.poke();
    }

    #[cfg(feature = "native-vt")]
    pub fn defer_native(&self, at: Instant) {
        let mut state = self.lock();
        let native = state.native.as_mut().expect("native output");
        if native.visible {
            native.dirty_at = Some(at);
            native.coalesce_bytes = 0;
            native.signaled = false;
        }
        drop(state);
        self.poke();
    }

    #[cfg(feature = "native-vt")]
    pub fn fail_native(&self) {
        let mut state = self.lock();
        state.reset_native(false, Instant::now());
        state.failure = Some("Native terminal failed");
        self.closed.store(true, Ordering::Release);
        drop(state);
        self.changed.notify_all();
        self.poke();
    }

    pub fn native_control(
        &self,
        now: Instant,
        class: PresentationClass,
        mut push: impl FnMut(NativeControl) -> bool,
    ) -> Option<Instant> {
        let mut state = self.lock();
        let pending = state.pending.len();
        let last_sent_at = state.last_sent_at;
        let native = state.native.as_mut()?;
        if self.is_closed() || !native.visible {
            return None;
        }
        if let Some(offset) = native.reset {
            if !push(NativeControl::Reset(offset)) {
                return Some(now);
            }
            native.reset = None;
        }
        let mut due = native.dirty_at?;
        if native.coalesce_bytes != 0 {
            let gap = last_sent_at.map(|sent| due.saturating_duration_since(sent));
            due += coalesce_delay(class, gap, native.coalesce_bytes);
        }
        if native.signaled || pending != 0 {
            return None;
        }
        if due <= now && push(NativeControl::Dirty) {
            native.signaled = true;
            None
        } else {
            Some(due)
        }
    }

    #[cfg(feature = "native-vt")]
    pub fn begin_native_capture(&self, refresh: bool, now: Instant) -> Option<NativeCapture> {
        let mut state = self.lock();
        if self.is_closed() || !state.native.as_ref()?.visible {
            return None;
        }
        if refresh {
            state.reset_native(true, now);
        }
        let pending = state.pending.len();
        let native = state.native.as_mut()?;
        if pending != 0 || native.dirty_at.is_none_or(|due| due > now) {
            native.signaled = false;
            drop(state);
            self.poke();
            return None;
        }
        // A concurrent poll can deliver the reset while this frame is being
        // encoded. The capture already services its dirty notification.
        native.signaled = true;
        Some(NativeCapture {
            generation: native.generation,
            full: native.full,
        })
    }

    #[cfg(feature = "native-vt")]
    pub fn take_native_buffer(&self, capture: &NativeCapture) -> Vec<u8> {
        let mut state = self.lock();
        if state.pending.is_empty()
            && state
                .native
                .as_ref()
                .is_some_and(|native| native.generation == capture.generation)
        {
            return std::mem::take(&mut state.pending).into();
        }
        Vec::new()
    }

    #[cfg(feature = "native-vt")]
    pub fn commit_native(
        &self,
        capture: NativeCapture,
        bytes: Vec<u8>,
        now: Instant,
    ) -> Option<u64> {
        let mut state = self.lock();
        let native = state.native.as_mut().expect("native output");
        if self.is_closed() || native.generation != capture.generation {
            return None;
        }
        native.dirty_at = None;
        native.coalesce_bytes = 0;
        native.signaled = false;
        native.full = false;
        let end = state.credit.sent_bytes() + bytes.len() as u64;
        // Presentation frames are delivery payloads, never replay content: web
        // viewers consume the replay log as raw PTY output.
        if !bytes.is_empty() {
            state.pending = bytes.into();
            state.pending_since = Some(now);
        }
        drop(state);
        self.poke();
        Some(end)
    }

    /// Raw PTY bytes for replay. Kept separate from `state.pending`, which in
    /// native mode carries TVT presentation frames.
    pub fn record_raw(&self, bytes: &[u8]) {
        if self.is_closed() || bytes.is_empty() {
            return;
        }
        let mut r = self.replay.lock().unwrap_or_else(|e| e.into_inner());
        r.append(bytes);
        let _ = self.replay_watch.send(r.seq);
    }

    #[cfg(test)]
    pub fn replay_snapshot(&self) -> (u64, u64, Vec<u8>) {
        let r = self.replay.lock().unwrap_or_else(|e| e.into_inner());
        (r.base_seq, r.seq, r.after(0))
    }
    #[cfg(any(feature = "native-vt", test))]
    pub fn replay_seq(&self) -> u64 {
        self.replay.lock().unwrap_or_else(|e| e.into_inner()).seq
    }
    pub fn replay_since(&self, seq: u64) -> ReplaySince {
        let r = self.replay.lock().unwrap_or_else(|e| e.into_inner());
        if seq < r.base_seq {
            ReplaySince::Cut
        } else if seq > r.seq {
            ReplaySince::Ahead
        } else {
            ReplaySince::Bytes(r.after((seq - r.base_seq) as usize))
        }
    }
    /// The log, from a safe start once its front was dropped.
    pub fn replay_log(&self) -> ReplayLog {
        let (seq, base, mut bytes, sizes, sizes_cut) = {
            let r = self.replay.lock().unwrap_or_else(|e| e.into_inner());
            (r.seq, r.base_seq, r.after(0), r.sizes.clone(), r.sizes_cut)
        };
        let skipped = if base == 0 { 0 } else { safe_start(&bytes) };
        bytes.drain(..skipped);
        let base_now = base + skipped as u64;
        let first = sizes.iter().rposition(|size| size.0 <= base_now).unwrap_or(0);
        let sizes = sizes
            .iter()
            .skip(first)
            .map(|&(at, cols, rows)| (at.saturating_sub(base_now) as usize, cols, rows))
            .collect();
        ReplayLog { seq, bytes, sizes, cut: base > 0 || sizes_cut }
    }
    /// The output from here on is written for this grid; `before` is the one
    /// it replaces, for the first change.
    pub fn record_size(&self, before: (u16, u16), now: (u16, u16)) {
        let mut r = self.replay.lock().unwrap_or_else(|e| e.into_inner());
        let (seq, base) = (r.seq, r.base_seq);
        if r.sizes.is_empty() {
            r.sizes.push_back((base, before.0, before.1));
        }
        // No output came for the last one.
        if r.sizes.back().is_some_and(|last| last.0 == seq) {
            r.sizes.pop_back();
        }
        r.sizes.push_back((seq, now.0, now.1));
        while r.sizes.get(1).is_some_and(|next| next.0 <= base) {
            r.sizes.pop_front();
        }
        while r.sizes.len() > MAX_REPLAY_SIZES {
            r.sizes.pop_front();
            r.sizes_cut = true;
        }
    }
    pub fn set_shown(&self, shown: bool) {
        self.shown.store(shown, Ordering::Release);
    }
    pub fn set_attached(&self, attached: bool) {
        self.attached.store(attached, Ordering::Release);
    }
    pub fn attached(&self) -> bool {
        self.attached.load(Ordering::Acquire)
    }
    /// No window has it on screen and no browser streams it.
    pub fn unwatched(&self) -> bool {
        !self.shown.load(Ordering::Acquire) && self.replay_watch.receiver_count() == 0
    }
    pub fn replay_subscribe(&self) -> tokio::sync::watch::Receiver<u64> { self.replay_watch.subscribe() }

    /// Reader side. Blocks while the 2 MiB pending plus in-flight bound (and
    /// any overdraft) is full; returns `false` once the queue is closed.
    pub fn push(&self, bytes: &[u8]) -> bool {
        self.push_with(bytes, Instant::now)
    }

    /// `now` is only consulted when the queue was empty, to stamp the start of
    /// the coalescing window.
    pub fn push_with(&self, bytes: &[u8], now: impl FnOnce() -> Instant) -> bool {
        let mut state = self.lock();
        while !self.is_closed()
            && state.pending.len() + state.credit.in_flight_bytes() + bytes.len()
                > MAX_BUFFERED_BYTES + state.overdraft
        {
            state = self.wait_change(state);
        }
        if self.is_closed() {
            return false;
        }
        let before = state.pending.len();
        if before == 0 {
            state.clear_pending();
            state.pending_since = Some(now());
        }
        state.pending.extend(bytes);
        self.record_raw(bytes);
        let crossed = before < IMMEDIATE_BYTES && state.pending.len() >= IMMEDIATE_BYTES;
        drop(state);
        // The hub already knows about a non-empty queue; it only needs to
        // hear about the first bytes and about the immediate threshold.
        if before == 0 || crossed {
            self.poke();
        }
        true
    }

    /// Lets the reader retain `bytes` beyond the usual bound, and wakes it if
    /// it is waiting for room. For the last moments of a PTY whose backlog the
    /// frontend has not caught up on: the reader must be able to take what the
    /// pseudoconsole still holds so that closing it cannot wait on the
    /// frontend. Memory stays bounded by `bytes` on top of the usual bound.
    #[cfg(any(windows, test))]
    pub fn allow_overdraft(&self, bytes: usize) {
        self.lock().overdraft = bytes;
        self.changed.notify_all();
    }

    /// Hub side: appends up to `max` bytes to `out`, registering them as one
    /// in-flight chunk. Returns the stream offset of the first byte and the
    /// count, or `None` when nothing may be sent (empty, closed, or no credit).
    pub fn take_into(&self, out: &mut Vec<u8>, max: usize, now: Instant) -> Option<(u64, usize)> {
        let mut state = self.lock();
        if self.is_closed() {
            return None;
        }
        if state.native.as_ref().is_some_and(|n| n.reset.is_some()) {
            return None;
        }
        let n = state.pending.len().min(max).min(state.credit.room());
        if n == 0 {
            return None;
        }
        if state.credit.in_flight_chunks() == 0 {
            state.renew_deadline();
        }
        let offset = state.credit.sent_bytes();
        let (first, second) = state.pending.as_slices();
        let split = n.min(first.len());
        out.extend_from_slice(&first[..split]);
        if split < n {
            out.extend_from_slice(&second[..n - split]);
        }
        state.pending.drain(..n);
        if state.pending.is_empty() {
            state.clear_pending();
        } else {
            // The remainder starts a fresh coalescing window.
            state.pending_since = Some(now);
        }
        state.credit.sent(n);
        state.last_sent_at = Some(now);
        Some((offset, n))
    }

    pub fn acknowledge(&self, bytes: u64) -> Result<bool, InvalidBoundary> {
        let mut state = self.lock();
        let progressed = state.credit.acknowledge(bytes)?;
        if progressed {
            if let Some(native) = &mut state.native {
                native.actual_ack = bytes;
            }
            state.renew_deadline();
            drop(state);
            self.changed.notify_all();
        }
        Ok(progressed)
    }

    /// Discards output and releases every blocked worker. Idempotent.
    pub fn close(&self) {
        self.abandoned.store(true, Ordering::Release);
        self.closed.store(true, Ordering::Release);
        let mut state = self.lock();
        state.clear_pending();
        drop(state);
        self.changed.notify_all();
        self.poke();
    }

    pub fn finish_reading(&self) {
        self.lock().reader_done = true;
        self.changed.notify_all();
        self.poke();
    }

    pub fn fail_reading(&self) {
        self.lock().failure.get_or_insert("PTY reader failed");
        self.poke();
    }

    pub fn begin_exit(&self, timeout: Duration) {
        self.lock().exit_ack_deadline = Some((Instant::now() + timeout, timeout));
        self.changed.notify_all();
        self.poke();
    }

    pub fn set_exit_code(&self, code: i32) {
        self.lock().exit_code = Some(code);
        self.poke();
    }

    /// The exit frame was delivered (or can never be). Releases the waiter.
    pub fn mark_finished(&self) {
        self.lock().finished = true;
        self.changed.notify_all();
    }

    /// Waiter side: blocks until the hub delivered the exit frame or the PTY
    /// was explicitly closed.
    pub fn wait_finished(&self) {
        let mut state = self.lock();
        while !state.finished && !self.is_abandoned() {
            state = self.wait_change(state);
        }
    }

    /// Applies the exit-drain deadline: when armed and the frontend made no
    /// progress for the whole window, discard output and fail delivery.
    pub fn check_deadline(&self, now: Instant) -> Deadline {
        let mut state = self.lock();
        let Some((deadline, _)) = state.exit_ack_deadline else {
            return Deadline::None;
        };
        if state.drain_timed_out || !state.undelivered() {
            return Deadline::None;
        }
        if now >= deadline {
            self.expire(&mut state);
            drop(state);
            self.changed.notify_all();
            self.poke();
            return Deadline::Expired;
        }
        Deadline::Armed(deadline)
    }

    fn expire(&self, state: &mut QueueState) {
        if !state.drain_timed_out {
            log::error!(
                "PTY output drain timed out after shell exit: {} bytes unacknowledged, {} bytes pending",
                state.credit.in_flight_bytes(),
                state.pending.len()
            );
        }
        state.drain_timed_out = true;
        self.closed.store(true, Ordering::Release);
        state.clear_pending();
    }

    fn wait_change<'a>(
        &'a self,
        mut state: MutexGuard<'a, QueueState>,
    ) -> MutexGuard<'a, QueueState> {
        if let Some((deadline, _)) = state.exit_ack_deadline {
            if state.undelivered() && !state.drain_timed_out {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    self.expire(&mut state);
                    self.changed.notify_all();
                    return state;
                }
                return self
                    .changed
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn diagnostics(&self) -> QueueDiagnostics {
        let state = self.lock();
        QueueDiagnostics {
            sent_bytes: state.credit.sent_bytes(),
            acknowledged_bytes: state.credit.acknowledged_bytes(),
            pending_bytes: state.pending.len(),
            pending_capacity: state.pending.capacity(),
            in_flight_bytes: state.credit.in_flight_bytes(),
            in_flight_chunks: state.credit.in_flight_chunks(),
            reader_done: state.reader_done,
            closed: self.is_closed(),
            drain_timed_out: state.drain_timed_out,
            reader_failed: state.failure.is_some(),
        }
    }

    #[cfg(test)]
    pub(super) fn arm_exit_deadline_at(&self, deadline: Instant, timeout: Duration) {
        self.lock().exit_ack_deadline = Some((deadline, timeout));
    }

    #[cfg(test)]
    pub(super) fn exit_deadline(&self) -> Option<Instant> {
        self.lock().exit_ack_deadline.map(|(deadline, _)| deadline)
    }
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(super) struct QueueDiagnostics {
    pub sent_bytes: u64,
    pub acknowledged_bytes: u64,
    pub pending_bytes: usize,
    pub pending_capacity: usize,
    pub in_flight_bytes: usize,
    pub in_flight_chunks: usize,
    pub reader_done: bool,
    pub closed: bool,
    pub drain_timed_out: bool,
    pub reader_failed: bool,
}

#[cfg(test)]
#[path = "tests/queue.rs"]
mod tests;

use super::*;

#[derive(Default)]
pub(in crate::modules::pty) struct ReplayTap {
    pub seq: u64,
    pub base_seq: u64,
    pub bytes: VecDeque<u8>,
    /// Each grid (columns, rows) and the sequence its output starts after.
    pub sizes: VecDeque<(u64, u16, u16)>,
    /// A grid was forgotten although its output is still here.
    sizes_cut: bool,
}

/// Raw output kept for viewers that open or come back.
pub(super) const REPLAY_BYTES: usize = 2 * 1024 * 1024;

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
pub(in crate::modules::pty) fn safe_start(bytes: &[u8]) -> usize {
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
pub(in crate::modules::pty) fn idle_shell(bytes: &[u8]) -> bool {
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
    /// No window has it on screen and no browser streams it.
    pub fn unwatched(&self) -> bool {
        !self.shown.load(Ordering::Acquire) && self.replay_watch.receiver_count() == 0
    }
    /// Reader side. Blocks while the 2 MiB pending plus in-flight bound (and
    /// any overdraft) is full; returns `false` once the queue is closed.
    pub fn push(&self, bytes: &[u8]) -> bool {
        self.push_with(bytes, Instant::now)
    }
    pub fn replay_subscribe(&self) -> tokio::sync::watch::Receiver<u64> { self.replay_watch.subscribe() }
}

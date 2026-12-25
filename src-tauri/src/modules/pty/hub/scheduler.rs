use super::*;

struct Held {
    reply: Box<dyn Reply>,
    since: Instant,
}

#[derive(Default)]
pub(super) struct Stream {
    token: Option<u64>,
    held: Option<Held>,
    /// Native window occlusion or sleep (and any frontend-reported equivalent
    /// for the whole window) overrides every per-PTY class.
    window_hidden: bool,
}

pub(super) struct Entry {
    label: Arc<str>,
    pub(super) queue: Arc<OutputQueue>,
    reported: PresentationClass,
    /// Sequence number of the report behind `reported`; 0 until one arrives.
    reported_seq: u64,
    /// The frontend registered a receiver for this PTY on the current stream.
    pub(super) attached: bool,
    /// A protocol violation to report once as a `failed` frame.
    failure: Option<&'static str>,
    /// A `failed` frame went out; no further output is delivered.
    failed: bool,
    /// `(sent, acknowledged)` when a `sync` frame was last requested, so the
    /// same wait is never nudged twice.
    nudged: Option<(u64, u64)>,
}

pub(in crate::modules::pty) type TokenSource = Box<dyn FnMut() -> Result<u64, &'static str> + Send>;

pub(in crate::modules::pty) struct HubCore {
    pub(super) streams: HashMap<Arc<str>, Stream>,
    pub(super) entries: HashMap<u32, Entry>,
    next_token: TokenSource,
    /// Mirror of every stream's token for the request handler, which rejects
    /// bad tokens without waking this thread. Updated before the page learns
    /// a token and as soon as one dies.
    tokens: Arc<StreamTokens>,
    pub(super) stats: Arc<HubStats>,
}

impl HubCore {
    pub fn new(next_token: TokenSource, tokens: Arc<StreamTokens>, stats: Arc<HubStats>) -> Self {
        Self {
            streams: HashMap::new(),
            entries: HashMap::new(),
            next_token,
            tokens,
            stats,
        }
    }

    pub fn apply(&mut self, command: Command, now: Instant) {
        match command {
            Command::OpenStream { label, reply } => {
                let token = match (self.next_token)() {
                    Ok(token) => token,
                    Err(reason) => {
                        reply(Err(reason));
                        return;
                    }
                };
                let stream = self.streams.entry(label.clone()).or_default();
                release(stream.held.take(), STATUS_SUPERSEDED);
                stream.token = Some(token);
                self.tokens.publish(&label, token);
                self.detach(&label, now);
                reply(Ok(token));
            }
            Command::ResetWebview { label } => self.reset(&label, now),
            Command::RemoveWebview { label } => {
                self.reset(&label, now);
                self.streams.remove(&label);
                if label.starts_with("space-") {
                    for entry in self.entries.values_mut().filter(|e| e.label == label) {
                        entry.label = Arc::from("main");
                        entry.reported_seq = 0;
                    }
                } else {
                    self.entries.retain(|_, entry| entry.label != label);
                }
            }
            Command::MoveView { id, label } => {
                if let Some(entry) = self.entries.get_mut(&id).filter(|e| e.label != label) {
                    entry.label = label;
                    entry.reported_seq = 0;
                    entry.attached = false;
                    entry.queue.set_attached(false);
                    entry.nudged = None;
                    entry.queue.restart_native(now);
                }
            }
            Command::Register {
                id,
                label,
                queue,
                class,
            } => {
                let window_hidden = self.streams.get(&label).is_some_and(|s| s.window_hidden);
                queue.set_native_visible(!window_hidden && class.is_visible(), now);
                queue.set_shown(class.is_visible());
                queue.set_attached(false);
                self.entries.insert(
                    id,
                    Entry {
                        label,
                        queue,
                        reported: class,
                        reported_seq: 0,
                        attached: false,
                        failure: None,
                        failed: false,
                        nudged: None,
                    },
                );
            }
            Command::Unregister { id } => {
                let Some(entry) = self.entries.remove(&id) else {
                    return;
                };
                let empty = !self
                    .entries
                    .values()
                    .any(|other| other.label == entry.label);
                if let (true, Some(stream)) = (empty, self.streams.get_mut(&entry.label)) {
                    release(stream.held.take(), STATUS_OK);
                }
            }
            Command::SetPresentation {
                label,
                ids,
                class,
                seq,
            } => {
                let window_hidden = self.streams.get(&label).is_some_and(|s| s.window_hidden);
                for id in ids {
                    if let Some(entry) = self.entries.get_mut(&id).filter(|e| e.label == label) {
                        if seq > entry.reported_seq {
                            entry.reported = class;
                            entry.reported_seq = seq;
                            entry.queue.set_shown(class.is_visible());
                            entry
                                .queue
                                .set_native_visible(!window_hidden && class.is_visible(), now);
                        }
                    }
                }
            }
            Command::WindowHidden { label, hidden } => {
                self.streams.entry(label.clone()).or_default().window_hidden = hidden;
                for entry in self.entries.values().filter(|e| e.label == label) {
                    entry
                        .queue
                        .set_native_visible(!hidden && entry.reported.is_visible(), now);
                }
            }
            Command::Request {
                label,
                endpoint,
                request,
                reply,
            } => self.request(&label, endpoint, request, reply, now),
        }
    }

    fn reset(&mut self, label: &Arc<str>, now: Instant) {
        self.tokens.revoke(label);
        if let Some(stream) = self.streams.get_mut(label) {
            stream.token = None;
            release(stream.held.take(), STATUS_GONE);
        }
        self.detach(label, now);
    }

    fn detach(&mut self, label: &Arc<str>, now: Instant) {
        for entry in self.entries.values_mut().filter(|e| &e.label == label) {
            entry.attached = false;
            entry.queue.set_attached(false);
            entry.nudged = None;
            entry.queue.restart_native(now);
        }
    }

    fn request(
        &mut self,
        label: &Arc<str>,
        endpoint: Endpoint,
        request: StreamRequest,
        reply: Box<dyn Reply>,
        now: Instant,
    ) {
        let authorized = self
            .streams
            .get(label)
            .is_some_and(|stream| stream.token == Some(request.token));
        if !authorized {
            HubStats::bump(&self.stats.rejected_requests, 1);
            reply.send(STATUS_FORBIDDEN, b"stale or missing stream token".to_vec());
            return;
        }
        self.apply_acks(label, &request.acks);
        match endpoint {
            Endpoint::Ack => {
                HubStats::bump(&self.stats.ack_requests, 1);
                reply.send(STATUS_OK, Vec::new());
            }
            Endpoint::Poll => {
                HubStats::bump(&self.stats.polls, 1);
                let stream = self.streams.get_mut(label).expect("authorized stream");
                release(stream.held.take(), STATUS_SUPERSEDED);
                stream.held = Some(Held { reply, since: now });
            }
        }
    }

    /// Cumulative acknowledgements. An entry also attaches its PTY, which is
    /// how a new receiver announces itself (a zero acknowledgement is valid).
    /// Unknown or foreign ids are ignored: they are ordinary races with close.
    fn apply_acks(&mut self, label: &Arc<str>, acks: &[Ack]) {
        for ack in acks {
            let Some(entry) = self.entries.get_mut(&ack.id).filter(|e| &e.label == label) else {
                HubStats::bump(&self.stats.unknown_acks, 1);
                continue;
            };
            entry.attached = true;
            entry.queue.set_attached(true);
            if ack.bytes == 0 {
                continue;
            }
            if entry.queue.acknowledge(ack.bytes).is_err() {
                log::warn!(
                    "pty {}: invalid output acknowledgement {}",
                    ack.id,
                    ack.bytes
                );
                entry.failure = Some("invalid output acknowledgement boundary");
            }
        }
    }

    /// Runs the scheduler at `now` and returns when it next needs to run.
    pub fn step(&mut self, now: Instant) -> Option<Instant> {
        self.entries.retain(|_, entry| !entry.queue.is_abandoned());
        let mut next: Option<Instant> = None;
        for entry in self.entries.values() {
            if let Deadline::Armed(deadline) = entry.queue.check_deadline(now) {
                earliest(&mut next, deadline);
            }
        }
        let labels: Vec<Arc<str>> = self
            .streams
            .iter()
            .filter(|(_, stream)| stream.token.is_some() && stream.held.is_some())
            .map(|(label, _)| label.clone())
            .collect();
        for label in labels {
            self.serve(&label, now, &mut next);
        }
        next.map(|deadline| deadline.max(now + MIN_SLEEP))
    }

    fn serve(&mut self, label: &Arc<str>, now: Instant, next: &mut Option<Instant>) {
        let window_hidden = self.streams[label].window_hidden;
        let mut ids: Vec<u32> = self
            .entries
            .iter()
            .filter(|(_, entry)| &entry.label == label && entry.attached)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        let summaries: Vec<(u32, Summary)> = ids
            .iter()
            .map(|id| (*id, self.entries[id].queue.summary()))
            .collect();

        let mut body = ResponseBuilder::new();
        let mut stats = FrameStats::default();

        for (id, summary) in &summaries {
            let entry = self.entries.get_mut(id).expect("listed entry");
            if entry.failed {
                continue;
            }
            let reason = entry.failure.take().or(summary.failure);
            if let Some(reason) = reason {
                if body.push_failed(*id, reason) {
                    entry.failed = true;
                    stats.failed += 1;
                } else {
                    entry.failure = Some(reason);
                }
            }
            if summary.native && !entry.failed {
                if let Some(due) =
                    entry
                        .queue
                        .native_control(now, entry.reported, |control| match control {
                            NativeControl::Reset(offset) => body.push_native_reset(*id, offset),
                            NativeControl::Dirty => body.push_native_dirty(*id),
                        })
                {
                    earliest(next, due);
                }
            }
        }

        let mut candidates: Vec<Candidate> = summaries
            .iter()
            .filter(|(id, summary)| !self.entries[id].failed && summary.pending_len > 0)
            .filter_map(|(id, summary)| {
                let entry = &self.entries[id];
                let class = if window_hidden {
                    PresentationClass::Occluded
                } else {
                    entry.reported
                };
                Some(Candidate {
                    id: *id,
                    native: summary.native,
                    class,
                    due: due_at(class, summary, now)?,
                })
            })
            .collect();
        let horizon = now + ALIGN_WINDOW;
        if candidates.iter().any(|candidate| candidate.due <= now) {
            candidates.sort_by_key(|c| (c.due, c.class.priority(), c.id));
            let chosen: Vec<&Candidate> = candidates.iter().filter(|c| c.due <= horizon).collect();
            // Round-robin one frame per PTY so a flood cannot starve the rest
            // of the response budget.
            let mut served = vec![0usize; chosen.len()];
            loop {
                let mut progressed = false;
                for (candidate, served) in chosen.iter().zip(&mut served) {
                    if *served >= PER_PTY_RESPONSE_BYTES {
                        continue;
                    }
                    let entry = &self.entries[&candidate.id];
                    let max = MAX_FRAME_PAYLOAD.min(PER_PTY_RESPONSE_BYTES - *served);
                    let take = |out: &mut Vec<u8>, max| entry.queue.take_into(out, max, now);
                    let taken = if candidate.native {
                        body.push_native_with(candidate.id, max, take)
                    } else {
                        body.push_data_with(candidate.id, max, take)
                    };
                    if let Some(bytes) = taken {
                        *served += bytes;
                        stats.data_frames += 1;
                        stats.data_bytes += bytes as u64;
                        progressed = true;
                    }
                }
                if !progressed {
                    break;
                }
            }
        }

        let mut finished = Vec::new();
        for (id, summary) in &summaries {
            let entry = self.entries.get_mut(id).expect("listed entry");
            if entry.failure.is_some() {
                // A failed notification that did not fit must precede exit.
                continue;
            }
            if summary.exit_ready() {
                let code = summary.final_exit_code().unwrap_or(-1);
                if body.push_exit(*id, code) {
                    stats.exit += 1;
                    finished.push(*id);
                }
                continue;
            }
            if entry.failed || !summary.waits_for_ack() {
                continue;
            }
            let key = (summary.sent, summary.acknowledged);
            if entry.nudged != Some(key) && body.push_sync(*id) {
                entry.nudged = Some(key);
                stats.sync += 1;
            }
        }
        for id in finished {
            if let Some(entry) = self.entries.remove(&id) {
                entry.queue.mark_finished();
            }
        }

        let stream = self.streams.get_mut(label).expect("stream");
        let since = stream.held.as_ref().expect("held poll").since;
        if !body.is_empty() {
            self.stats.record(&stats);
            let held = stream.held.take().expect("held poll");
            held.reply.send(STATUS_OK, body.into_body());
            return;
        }
        let keepalive = since + KEEPALIVE;
        if now >= keepalive {
            HubStats::bump(&self.stats.keepalives, 1);
            HubStats::bump(&self.stats.responses, 1);
            let held = stream.held.take().expect("held poll");
            held.reply.send(STATUS_OK, Vec::new());
            return;
        }
        earliest(next, keepalive);
        for candidate in &candidates {
            earliest(next, candidate.due);
        }
    }
}

#[derive(Default)]
struct FrameStats {
    data_frames: u64,
    data_bytes: u64,
    sync: u64,
    exit: u64,
    failed: u64,
}

impl HubStats {
    fn record(&self, frames: &FrameStats) {
        Self::bump(&self.responses, 1);
        Self::bump(&self.data_frames, frames.data_frames);
        Self::bump(&self.data_bytes, frames.data_bytes);
        Self::bump(&self.sync_frames, frames.sync);
        Self::bump(&self.exit_frames, frames.exit);
        Self::bump(&self.failed_frames, frames.failed);
    }
}

struct Candidate {
    id: u32,
    native: bool,
    class: PresentationClass,
    due: Instant,
}

/// When this PTY's pending output must be delivered; `None` when there is
/// nothing to send or no credit to send it with.
fn due_at(class: PresentationClass, summary: &Summary, now: Instant) -> Option<Instant> {
    if summary.pending_len == 0 || summary.room == 0 {
        return None;
    }
    let since = summary.pending_since.unwrap_or(now);
    if summary.native {
        return Some(since);
    }
    let gap = summary
        .last_sent_at
        .map(|sent| since.saturating_duration_since(sent));
    Some(since + coalesce_delay(class, gap, summary.pending_len))
}

fn earliest(slot: &mut Option<Instant>, candidate: Instant) {
    *slot = Some(slot.map_or(candidate, |current| current.min(candidate)));
}

fn release(held: Option<Held>, status: u16) {
    if let Some(held) = held {
        held.reply.send(status, Vec::new());
    }
}

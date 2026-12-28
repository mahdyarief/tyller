use super::*;

const CHECK: &str = concat!(
    "Your reply stopped. First use read tools to inspect the latest action and any running work. ",
    "Skip completed actions. Continue the remaining task. ",
    "Ask before proceeding if the result or permission is unclear."
);
const BACKOFF: [u64; 3] = [15, 60, 180];

impl Writer {
    pub(super) fn mark_stopping(&mut self, turn: &str) -> Result<(), String> {
        self.append(
            Some(turn),
            ChatItem::Turn {
                state: TurnState::Running,
                reason: Some("stopping".into()),
            },
            Durability::Sync,
        )
    }

    pub(super) fn awaiting_continue(&self) -> bool {
        self.queue.front().is_some_and(|job| !job.continuing)
            && !matches!(self.journal.interruption(), Ok(None))
    }

    fn rebuild(
        &self,
        host: &dyn Host,
        turn: &str,
        manual: Option<Context>,
        continuing: bool,
    ) -> Result<Job, String> {
        let saved = self.journal.saved(turn)?.ok_or(STALE)?;
        let r = saved.record;
        if self.selection.engine != r.engine || self.selection.pending.is_some() {
            return Err(STALE.into());
        }
        let c = match manual {
            Some(c) => c,
            None => Context {
                workspace: self.workspace.clone(),
                space: self.space.clone(),
                activation: self.change.activation_epoch,
                caller: saved
                    .origin
                    .and_then(|o| o.caller(&self.change, &self.space, continuing))
                    .ok_or(STALE)?,
            },
        };
        let review = self.restore_review(&r, r.source == "automatic")?;
        let ChatItem::User { text, images, .. } = r.item else {
            return Err(STALE.into());
        };
        let mut policy = host.policy(&c, r.engine)?;
        policy.model = r.model;
        let mut input = text;
        if continuing {
            input = CHECK.into();
            for effect in saved.effects {
                input.push_str("\nCheck unfinished operation: ");
                input.push_str(&format!("{effect:?}"));
            }
            if input.len() > INPUT_BYTES {
                return Err(BLOCKED.into());
            }
        }
        let job = Job {
            restored: true,
            continuing,
            review,
            include_memory: true,
            automatic: r.source == "automatic",
            engine: r.engine,
            seq: r.seq,
            policy,
            extra: String::new(),
            resume: None,
            key: TurnKey {
                space: self.space.clone(),
                activation: c.activation,
                generation: self.change.generation,
                turn: turn.into(),
            },
            context: c,
            input,
            images,
        };
        if !job.authorized(host) {
            return Err(STALE.into());
        }
        Ok(job)
    }

    pub(super) fn continue_reply(
        &mut self,
        host: &dyn Host,
        manual: Option<(Context, &str)>,
    ) -> Result<(), String> {
        let Some(cut) = self.journal.interruption()? else {
            return Err(STALE.into());
        };
        if self.active.is_some()
            || self.draining
            || self.queue.iter().any(|j| j.continuing)
            || manual
                .as_ref()
                .map_or(!cut.automatic, |(_, t)| *t != cut.turn)
        {
            return Err(STALE.into());
        }
        let job = self.rebuild(host, &cut.turn, manual.map(|(c, _)| c), true)?;
        self.selection.invalidate_checkpoint();
        self.queue.push_front(job);
        Ok(())
    }

    pub(super) fn restore_jobs(&mut self, host: &dyn Host) -> Result<(), String> {
        if self.blocked {
            return Ok(());
        }
        for turn in self.journal.recover()?.queued {
            if self.restoring_answer(&turn) {
                continue;
            }
            match self.rebuild(host, &turn, None, false) {
                Ok(job) => self.queue.push_back(job),
                Err(_) => self.state(&turn, TurnState::Cancelled, Some("not_delivered".into()))?,
            }
        }
        self.resume_answers(host)?;
        self.queue.make_contiguous().sort_by_key(|job| job.seq);
        if self.journal.interruption()?.is_some() {
            let _ = self.continue_reply(host, None);
        }
        self.refresh()?;
        Ok(())
    }
}

pub(super) fn retry_delay(attempt: usize, reason: &str) -> Option<Duration> {
    matches!(
        reason,
        "engine_unavailable" | "quota_exhausted" | "login_required" | "network_unavailable"
    )
    .then(|| BACKOFF.get(attempt).copied().map(Duration::from_secs))
    .flatten()
}

static LAST: Mutex<Option<Instant>> = Mutex::new(None);
pub(super) fn launch(
    slot: &Slot,
    job: &Job,
    host: &dyn Host,
) -> Result<Option<Box<dyn Stream>>, String> {
    let guard = if job.restored {
        Some(LAST.lock().map_err(|_| BLOCKED)?)
    } else {
        None
    };
    if let Some(Some(last)) = guard.as_deref() {
        std::thread::sleep(Duration::from_millis(300).saturating_sub(last.elapsed()));
    }
    if !current(slot, job, host)? {
        return Ok(None);
    }
    let result = host.start(job);
    if let Some(mut time) = guard {
        *time = Some(Instant::now());
    }
    result.map(Some)
}

fn current(slot: &Slot, job: &Job, host: &dyn Host) -> Result<bool, String> {
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    drive::live(guard.as_mut().ok_or(STALE)?, job, host)
}

pub(super) fn wait(slot: &Slot, job: &Job, host: &dyn Host, delay: Duration) -> bool {
    let until = Instant::now() + delay;
    while Instant::now() < until {
        if current(slot, job, host) != Ok(true) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

#[test]
fn bounded_preflight() {
    for reason in ["quota_exhausted", "login_required", "network_unavailable"] {
        let delays: Vec<_> = (0..5)
            .filter_map(|n| retry_delay(n, reason))
            .map(|d| d.as_secs())
            .collect();
        assert_eq!(delays, [15, 60, 180]);
    }
    assert_eq!(retry_delay(0, "stale_context"), None);
}

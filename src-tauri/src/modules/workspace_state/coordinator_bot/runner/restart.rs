use super::*;

const CHECK: &str = concat!(
    "Your reply stopped. Commands may already have run. First use read tools to inspect the latest action and any running work. ",
    "Skip completed actions. Read request_status before replacing an assignment. Never restart an uncertain write. Continue the remaining task. ",
    "Ask before proceeding if the result or permission is unclear."
);
const BACKOFF: [u64; 3] = [15, 60, 180];

impl Writer {
    pub(super) fn open(c: &Context, mut journal: Box<dyn Journal>) -> Result<Self, String> {
        let recovery = journal.recover()?;
        let snapshot = journal.snapshot(c.activation)?;
        if recovery.generation != snapshot.change.generation {
            return Err(STALE.into());
        }
        let mut writer = Self {
            address: None,
            context_chat: journal::chats::BASE.into(),
            context_floor: 0,
            windows: delta::Windows::default(),
            memory: knowledge::State::load(c)?,
            wake: wake::State::load(c)?,
            selection: selection::Selection::recover(&*journal, &snapshot)?,
            workspace: c.workspace.clone(),
            space: c.space.clone(),
            journal,
            change: snapshot.change,
            queue: VecDeque::new(),
            active: None,
            scheduled: false,
            host: None,
            blocked: recovery.read_only,
            draining: false,
            #[cfg(target_os = "linux")]
            reviews: Vec::new(),
        };
        if !writer.blocked {
            writer.index_answers(&recovery.queued)?;
        }
        if !writer.blocked && !recovery.queued.is_empty() {
            for turn in recovery.queued {
                if recovery.uncertain.binary_search(&turn).is_ok() {
                    writer.blocked = true;
                    break;
                }
                if writer.restoring_answer(&turn)
                    || writer
                        .journal
                        .saved(&turn)?
                        .is_some_and(|s| s.origin.is_some())
                {
                    continue;
                }
                writer.state(&turn, TurnState::Cancelled, Some("not_delivered".into()))?;
            }
            writer.refresh()?;
        }
        Ok(writer)
    }

    pub(super) fn mark_stopping(&mut self, turn: &str) -> Result<(), String> {
        self.append(
            Some(turn),
            ChatItem::Turn {
                context: None,
                stats: None,
                state: TurnState::Running,
                reason: Some("stopping".into()),
            },
            Durability::Sync,
        )
    }

    /// An interrupted reply that only the owner continues. A turn that Tyller started
    /// itself leaves an open task instead, and that gets its check again.
    pub(super) fn cut_for_owner(&self) -> Result<Option<journal::restart::Break>, String> {
        let Some(cut) = self.journal.interruption()? else {
            return Ok(None);
        };
        let saved = self.journal.saved(&cut.turn)?;
        let own = saved.is_some_and(|s| s.record.source == "automatic");
        Ok((!own).then_some(cut))
    }

    pub(super) fn awaiting_continue(&self) -> bool {
        self.queue.front().is_some_and(|job| !job.continuing)
            && match self.cut_for_owner() {
                Ok(Some(cut)) => !self.selection.before_clear(&cut.turn),
                Ok(None) => false,
                Err(_) => true,
            }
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
        if self.selection.engine != r.engine {
            return Err(STALE.into());
        }
        let explicit = manual.is_some();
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
        let ChatItem::User {
            text, mut images, ..
        } = r.item
        else {
            return Err(STALE.into());
        };
        let about = tracking::about(r.request.as_deref().unwrap_or_default(), &text);
        let mut policy = host.policy(&c, r.engine)?;
        policy.model = r.model;
        let mut input = text;
        if continuing {
            input = CHECK.into();
            if !images.is_empty() && self.journal.images(turn, &images).is_err() {
                if !explicit {
                    return Err("image_unavailable".into());
                }
                images.clear();
                input.push_str(" The original images are unavailable. Ask for them if needed.");
            }
            let uncertain = tracking::unconfirmed(&saved.effects);
            for effect in saved.effects {
                input.push_str("\nCheck unfinished operation: ");
                input.push_str(&format!("{effect:?}"));
            }
            let answer = r.request.as_deref().is_some_and(wake::bound);
            if policy.mcp && review.is_none() && r.source != "automatic" && !answer {
                if uncertain {
                    input.push_str("\nUse request_status to verify the interrupted operation. Do not create a replacement task or start another worker.");
                } else {
                    input.push_str(&self.continued_task(turn, r.seq, about));
                }
            }
            if let Some((id, _)) = &review {
                input.push('\n');
                input.push_str(&self.check_again(host, &c, turn, *id)?);
            }
            if input.len() > INPUT_BYTES {
                return Err(BLOCKED.into());
            }
        } else if let Some((id, _)) = &review {
            input = self.review_input(host, &c, *id)?;
        } else if r.source == "automatic" {
            // Its cursors were not saved, so the next pass builds the whole turn again.
            return Err(STALE.into());
        }
        let job = Job {
            effort: saved.effort,
            choice_revision: saved.choice_revision,
            restored: true,
            continuing,
            review,
            about,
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
        if (manual.is_none() && self.selection.before_clear(&cut.turn))
            || self.active.is_some()
            || self.draining
            || self.queue.iter().any(|j| j.continuing)
            || manual
                .as_ref()
                .map_or(!cut.automatic, |(_, t)| *t != cut.turn)
        {
            return Err(STALE.into());
        }
        let rebuilt = self.rebuild(host, &cut.turn, manual.map(|(c, _)| c), true);
        if matches!(&rebuilt, Err(e) if e == "image_unavailable") {
            self.state(
                &cut.turn,
                TurnState::Uncertain,
                Some("image_unavailable".into()),
            )?;
        }
        let job = rebuilt?;
        self.selection.invalidate_checkpoint();
        self.queue.push_front(job);
        Ok(())
    }

    pub(super) fn restore_jobs(&mut self, host: &dyn Host) -> Result<(), String> {
        if self.blocked {
            return Ok(());
        }
        for turn in self.journal.recover()?.queued {
            if self.queue.iter().any(|j| j.key.turn == turn)
                || (self.restoring_answer(&turn)
                    && self
                        .journal
                        .saved(&turn)?
                        .is_none_or(|s| s.origin.is_none()))
            {
                continue;
            }
            match self.rebuild(host, &turn, None, false) {
                Ok(job) => self.queue.push_back(job),
                Err(_) => self.state(&turn, TurnState::Cancelled, Some("not_delivered".into()))?,
            }
        }
        self.resume_answers(host)?;
        self.queue.make_contiguous().sort_by_key(|job| job.seq);
        if let Some(cut) = self.journal.interruption()? {
            #[cfg(any(unix, test))]
            journal::status::reconcile(
                &self.workspace,
                &TurnKey {
                    space: self.space.clone(),
                    activation: self.change.activation_epoch,
                    generation: self.change.generation,
                    turn: cut.turn.clone(),
                },
            )?;
            let claimed = self.journal.saved(&cut.turn)?.is_some_and(|s| s.tracking);
            if claimed {
                self.track_waiting(host, &cut.turn)?;
            }
            if self.continue_reply(host, None).is_err() && !claimed {
                self.track_waiting(host, &cut.turn)?;
            }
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

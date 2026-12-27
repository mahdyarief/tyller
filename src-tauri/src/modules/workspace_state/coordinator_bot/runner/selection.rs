use super::*;
use context::Policy;

pub(super) struct Job {
    pub(super) include_memory: bool,
    pub(super) automatic: bool,
    pub(super) resume: Option<String>,
    pub(super) engine: ChatEngine,
    pub(super) seq: u64,
    pub(super) policy: context::Policy,
    pub(super) extra: String,
    pub(super) key: TurnKey,
    pub(super) context: Context,
    pub(super) input: String,
}
impl Job {
    pub(super) fn authorized(&self, host: &dyn Host) -> bool {
        if self.automatic && !host.current(&self.context, &wake::manage(true)) {
            return false;
        }
        host.current(
            &self.context,
            &ChatAction::SendMessage {
                generation: self.key.generation,
                request: String::new(),
                text: String::new(),
            },
        )
    }
}

struct Checkpoint {
    engine: ChatEngine,
    key: TurnKey,
    caller: String,
    policy: Policy,
    boundary: u64,
    thread: String,
}

impl Checkpoint {
    fn matches(&self, job: &Job) -> bool {
        job.engine.entry().is_some_and(|e| e.resume)
            && self.engine == job.engine
            && self.key.space == job.key.space
            && self.key.activation == job.key.activation
            && self.key.generation == job.key.generation
            && self.policy == job.policy
            && self.boundary.checked_add(1) == Some(job.seq)
            && context::principal(&job.context).is_ok_and(|id| id == self.caller)
    }
}

struct Review {
    id: String,
    caller: String,
    engine: ChatEngine,
    cursor: u64,
    policy: Policy,
    full: String,
    without_notes: String,
    empty: String,
    empty_without_memory: String,
    digest: String,
}

pub(super) struct Selection {
    pub engine: ChatEngine,
    pub model: Option<String>,
    pub pending: Option<ChatChoice>,
    pub remembered: HashMap<ChatEngine, Option<String>>,
    pub revision: u64,
    checkpoint: Option<Checkpoint>,
    floor: u64,
    delivered: u64,
    review: Option<Review>,
    frozen: Option<(Policy, String, String, bool)>,
}

impl Selection {
    pub fn recover(journal: &dyn Journal, snapshot: &ChatSnapshot) -> Result<Self, String> {
        let saved = journal.choices()?;
        let mut selection = Self {
            engine: snapshot.engine,
            model: saved.remembered.get(&snapshot.engine).cloned().flatten(),
            pending: saved
                .pending
                .filter(|(a, _)| *a == snapshot.change.activation_epoch)
                .map(|(_, p)| p),
            remembered: saved.remembered,
            revision: saved.revision,
            checkpoint: None,
            floor: saved.floor,
            delivered: 0,
            review: None,
            frozen: None,
        };
        selection.delivered = snapshot
            .page
            .records
            .iter()
            .rev()
            .find(|r| r.source != "tool" && matches!(r.item, ChatItem::EffectStarted { .. }))
            .map_or(0, |r| r.seq);
        Ok(selection)
    }

    pub fn completed(&mut self, job: &Job, boundary: u64, thread: Option<String>) {
        if !job.engine.entry().is_some_and(|e| e.resume) {
            return;
        }
        if let (Some(thread), Ok(caller)) = (thread, context::principal(&job.context)) {
            self.checkpoint = Some(Checkpoint {
                engine: job.engine,
                key: job.key.clone(),
                caller,
                policy: job.policy.clone(),
                boundary,
                thread,
            });
        }
    }
    pub(super) fn invalidate_checkpoint(&mut self) {
        self.checkpoint = None;
    }
    pub fn clear(&mut self) {
        self.checkpoint = None;
        self.review = None;
        self.frozen = None;
    }
}

impl Writer {
    fn idle_snapshot(&self, c: &Context) -> Result<ChatSnapshot, String> {
        let s = self.journal.snapshot(c.activation)?;
        if self.active.is_some()
            || !self.queue.is_empty()
            || s.active_turn.is_some()
            || s.state == Some(TurnState::AwaitingApproval)
        {
            return Err("turn_busy".into());
        }
        Ok(s)
    }

    fn goal(&self, floor: u64) -> Result<String, String> {
        Ok(self
            .journal
            .read(floor + 1)?
            .and_then(|r| match r.item {
                ChatItem::User { text, .. } => Some(text),
                _ => None,
            })
            .unwrap_or_default())
    }

    pub(super) fn preview(
        &mut self,
        host: &dyn Host,
        c: &Context,
        engine: ChatEngine,
        model: Option<String>,
    ) -> Result<ChatReply, String> {
        let mut snapshot = self.idle_snapshot(c)?;
        let policy = policy(host, c, engine, model)?;
        let work = host.work(c)?;
        let (digest, notes) = self.memory.snapshot(c, host)?;
        let floor = if self.memory.external(&digest) {
            snapshot.change.revision
        } else {
            self.memory.floor().max(self.selection.floor)
        };
        self.memory.filter(&mut snapshot.page);
        let goal = self.goal(floor)?;
        let empty = context::empty(&policy, &notes);
        let empty_without_memory = context::empty(&policy, "");
        let make = |n| {
            context::build(
                &policy,
                n,
                &goal,
                &snapshot.page,
                &work,
                floor,
                self.selection.delivered,
            )
        };
        let full = make(&notes);
        let without_notes = make("");
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
        let review = format!("{:032x}", u128::from_be_bytes(bytes));
        let cursor = snapshot.change.revision;
        self.selection.review = Some(Review {
            id: review.clone(),
            caller: context::principal(c)?,
            engine,
            cursor,
            policy: policy.clone(),
            full: full.clone(),
            without_notes: without_notes.clone(),
            empty: empty.clone(),
            empty_without_memory: empty_without_memory.clone(),
            digest,
        });
        Ok(ChatReply::Preview {
            review,
            cursor,
            full,
            without_notes,
            empty: Some(empty),
            empty_without_memory: Some(empty_without_memory),
            model: policy.model,
        })
    }

    pub(super) fn confirm(
        &mut self,
        host: &dyn Host,
        c: &Context,
        engine: ChatEngine,
        id: &str,
        sharing: Sharing,
    ) -> Result<(), String> {
        let snapshot = self.idle_snapshot(c)?;
        let review = self.selection.review.as_ref().ok_or(STALE)?;
        if review.digest != self.memory.snapshot(c, host)?.0
            || review.id != id
            || review.engine != engine
            || review.caller != context::principal(c)?
            || snapshot.change.revision < review.cursor
            || policy(host, c, engine, review.policy.model.clone())? != review.policy
        {
            return Err(STALE.into());
        }
        // Only turnless reports may cross the frozen boundary. No preview changes in place.
        if snapshot.change.revision > review.cursor
            && (snapshot
                .page
                .next_before
                .is_some_and(|n| n > review.cursor + 1)
                || snapshot
                    .page
                    .records
                    .iter()
                    .filter(|r| r.seq > review.cursor)
                    .any(|r| r.turn.is_some() || !matches!(r.item, ChatItem::Worker { .. })))
        {
            return Err(STALE.into());
        }
        let generation = self.change.generation.checked_add(1).ok_or(BLOCKED)?;
        let review = self.selection.review.take().ok_or(STALE)?;
        let text = match sharing {
            Sharing::Full => review.full,
            Sharing::WithoutNotes => review.without_notes,
            Sharing::Empty => review.empty,
            Sharing::EmptyWithoutMemory => review.empty_without_memory,
        };
        // drive only releases active after revoke and process teardown.
        self.selection.clear();
        self.selection.engine = engine;
        self.selection.model = review.policy.model.clone();
        self.selection.delivered = review.cursor;
        self.selection.frozen = Some((
            review.policy,
            text,
            review.digest,
            matches!(sharing, Sharing::Full | Sharing::Empty),
        ));
        self.append(
            None,
            ChatItem::EngineChanged { generation },
            Durability::Sync,
        )?;
        self.selection.floor = self.journal.page(None)?.records.last().ok_or(BLOCKED)?.seq;
        self.selection.revision = self.selection.floor;
        if matches!(sharing, Sharing::WithoutNotes | Sharing::EmptyWithoutMemory) {
            self.memory.omit_once(c, self.selection.floor)?;
        }
        self.selection
            .accepted(engine, self.selection.model.clone());
        Ok(())
    }

    pub(super) fn prepare(&mut self, host: &dyn Host, job: &mut Job) -> Result<(), String> {
        if job.key.generation != self.change.generation
            || job.engine != self.selection.engine
            || job.policy != policy(host, &job.context, job.engine, job.policy.model.clone())?
        {
            return Err(STALE.into());
        }
        self.selection.model = job.policy.model.clone();
        let (digest, notes) = self.memory.snapshot(&job.context, host)?;
        let external = self.memory.external(&digest);
        if external {
            self.selection.checkpoint = None;
            self.memory
                .cut(&memory::dir(&job.context)?, job.seq.saturating_sub(1), None)?;
        }
        if let Some((policy, text, expected, include)) = &self.selection.frozen {
            if expected != &digest || policy != &job.policy {
                // Discard the obsolete handoff. A subsequent manual send starts
                // fresh at the marker and cannot include old notes or history.
                self.selection.clear();
                return Err(STALE.into());
            }
            job.extra = text.clone();
            job.include_memory = *include;
        } else {
            job.include_memory = self.memory.included(self.selection.floor);
            job.resume = self
                .selection
                .checkpoint
                .take()
                .filter(|cp| cp.matches(job))
                .map(|cp| cp.thread);
            let floor = self.selection.floor.max(self.memory.floor());
            let mut page = self.journal.page(None)?;
            self.memory.filter(&mut page);
            let cursor = page.records.last().map_or(0, |r| r.seq);
            page.records
                .retain(|r| r.seq < job.seq || !matches!(r.item, ChatItem::User { .. }));
            let work = host.work(&job.context)?;
            let goal = if job.seq > floor + 1 {
                self.goal(floor)?
            } else {
                String::new()
            };
            job.extra = context::build(
                &job.policy,
                if job.include_memory { &notes } else { "" },
                &goal,
                &page,
                &work,
                floor,
                self.selection.delivered,
            );
            self.selection.delivered = cursor;
        }
        self.memory.begin(job, host, digest, job.include_memory);
        Ok(())
    }
}

pub(super) fn policy(
    host: &dyn Host,
    c: &Context,
    engine: ChatEngine,
    model: Option<String>,
) -> Result<Policy, String> {
    if !host.catalog().contains(&engine) || !host.ready(c, engine) {
        return Err("engine_unavailable".into());
    }
    registry::models::validate(c, engine, model.as_deref())?;
    let mut policy = host.policy(c, engine)?;
    policy.model = model;
    Ok(policy)
}

impl Selection {
    pub(super) fn accepted(&mut self, engine: ChatEngine, model: Option<String>) {
        self.remembered.insert(engine, model);
        self.pending = None;
    }
}

impl Writer {
    pub(super) fn probe_for(&self, action: &ChatAction) -> Option<ChatEngine> {
        let s = &self.selection;
        match action {
            ChatAction::ListModels { engine, .. }
            | ChatAction::SetChoice {
                engine,
                model: Some(_),
                ..
            } => Some(*engine),
            ChatAction::SendMessage { .. } => {
                if let Some(p) = &s.pending {
                    return (p.agent_id == s.engine && p.model_id.is_some()).then_some(s.engine);
                }
                s.remembered.get(&s.engine)?.as_ref().map(|_| s.engine)
            }
            ChatAction::SelectEngine { engine, .. } => {
                s.remembered.get(engine)?.as_ref().map(|_| *engine)
            }
            ChatAction::ConfirmEngine { engine, .. } => {
                s.review.as_ref()?.policy.model.as_ref().map(|_| *engine)
            }
            _ => None,
        }
    }

    pub(super) fn models(
        &self,
        host: &dyn Host,
        c: &Context,
        engine: ChatEngine,
    ) -> Result<(ChatReply, bool), String> {
        if !host.catalog().contains(&engine) || !host.available(engine) {
            return Err("engine_unavailable".into());
        }
        let models = registry::models::allowed(c, engine).unwrap_or_default();
        if !host.current(
            c,
            &ChatAction::ListModels {
                engine,
                generation: self.change.generation,
            },
        ) {
            return Err(STALE.into());
        }
        Ok((
            ChatReply::Models {
                engine,
                remembered: self.selection.remembered.get(&engine).cloned().flatten(),
                reason: models
                    .is_empty()
                    .then(|| "Models unavailable. Use CLI default.".into()),
                models,
            },
            false,
        ))
    }

    pub(super) fn next_policy(
        &self,
        host: &dyn Host,
        c: &Context,
        automatic: bool,
    ) -> Result<Policy, String> {
        let s = &self.selection;
        let model = if let Some(p) = &s.pending {
            if p.agent_id != s.engine || automatic {
                return Err("review_required".into());
            }
            p.model_id.clone()
        } else {
            s.remembered
                .get(&s.engine)
                .cloned()
                .unwrap_or_else(|| s.model.clone())
        };
        policy(host, c, s.engine, model)
    }

    pub(super) fn choose(
        &mut self,
        host: &dyn Host,
        c: &Context,
        engine: ChatEngine,
        model: Option<String>,
        revision: u64,
    ) -> Result<(ChatReply, bool), String> {
        let snapshot = self.journal.snapshot(c.activation)?;
        if revision != snapshot.change.revision || snapshot.read_only {
            return Err(STALE.into());
        }
        let pending = self.active.is_some()
            || !self.queue.is_empty()
            || snapshot.active_turn.is_some()
            || snapshot.state == Some(TurnState::AwaitingApproval);
        let entry = engine.entry().ok_or(STALE)?;
        let handover = self
            .selection
            .engine
            .entry()
            .is_none_or(|e| e.destination != entry.destination)
            || self.selection.engine != engine;
        if handover && !pending {
            return Ok((self.preview(host, c, engine, model)?, false));
        }
        let selected = policy(host, c, engine, model.clone())?;
        let action = ChatAction::SetChoice {
            engine,
            model: model.clone(),
            generation: self.change.generation,
            revision,
        };
        if !host.current(c, &action)
            || self.journal.snapshot(c.activation)?.change.revision != revision
        {
            return Err(STALE.into());
        }
        let seq = self.journal.append(
            ChatRecord {
                version: 1,
                seq: 0,
                timestamp_ms: 0,
                revision: 0,
                source: "host".into(),
                request: None,
                turn: None,
                engine,
                model: model.clone(),
                item: ChatItem::Choice {
                    pending,
                    activation: c.activation,
                },
            },
            Durability::Sync,
        )?;
        let s = &mut self.selection;
        s.review = None;
        s.checkpoint = None;
        s.revision = seq;
        if pending {
            s.pending = Some(ChatChoice {
                agent_id: engine,
                model_id: model,
            });
        } else {
            if let Some((frozen, ..)) = &mut s.frozen {
                // Preserve the confirmed context, without relaxing the policy checks.
                frozen.model = selected.model;
            }
            s.model = model.clone();
            s.accepted(engine, model);
        }
        Ok((
            ChatReply::Changed {
                change: self.refresh()?,
            },
            true,
        ))
    }
}

use super::*;
use context::Policy;

mod conversation;
mod handover;
mod prepare;
pub(super) use conversation::is_clear;
use handover::Frozen;

pub(super) struct Job {
    pub(super) continuing: bool,
    pub(super) restored: bool,
    pub(super) effort: Option<String>,
    pub(super) choice_revision: u64,
    pub(super) review: Option<(u32, String)>,
    /// The task that the owner's message names.
    pub(super) about: Option<u32>,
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
    pub(super) images: Vec<String>,
}
impl Job {
    pub(super) fn authorized(&self, host: &dyn Host) -> bool {
        if self.policy.full && !host.terminal(&self.context) {
            return false;
        }
        if self.automatic && !host.current(&self.context, &wake::manage(true)) {
            return false;
        }
        can_send(host, &self.context, self.key.generation)
    }
}

fn can_send(host: &dyn Host, c: &Context, generation: u64) -> bool {
    host.current(
        c,
        &ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation,
            request: String::new(),
            text: String::new(),
        },
    )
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
        job.review.is_none()
            && job.engine.entry().is_some_and(|e| e.resume)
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
    chat: String,
    effort: Option<String>,
    id: String,
    caller: String,
    engine: ChatEngine,
    cursor: u64,
    floor: u64,
    delivered: u64,
    policy: Policy,
    full: String,
    without_notes: String,
    empty: String,
    empty_without_memory: String,
    digest: String,
}

pub(super) struct Selection {
    pub effort: Option<String>,
    pub next_effort: Option<String>,
    pub engine: ChatEngine,
    pub model: Option<String>,
    pub pending: Option<ChatChoice>,
    pub remembered: HashMap<ChatEngine, Option<String>>,
    pub revision: u64,
    checkpoint: Option<Checkpoint>,
    pub(super) floor: u64,
    #[cfg(unix)]
    pub(super) history: history::Window,
    conversation: journal::Conversation,
    delivered: u64,
    review: Option<Review>,
    frozen: Option<Frozen>,
}

impl Selection {
    pub fn recover(journal: &dyn Journal, snapshot: &ChatSnapshot) -> Result<Self, String> {
        let saved = journal.choices()?;
        let mut selection = Self {
            effort: saved.effort.clone(),
            next_effort: saved.effort,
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
            #[cfg(unix)]
            history: Default::default(),
            conversation: saved.conversation,
            delivered: 0,
            review: None,
            frozen: Frozen::recover(saved.handover, &*journal.routes()?, saved.floor)?,
        };
        selection.delivered = snapshot
            .page
            .records
            .iter()
            .rev()
            .find(|r| r.source != "tool" && matches!(r.item, ChatItem::EffectStarted { .. }))
            .map_or(0, |r| r.seq);
        selection.delivered = selection.delivered.max(selection.conversation.start);
        Ok(selection)
    }

    pub fn completed(&mut self, job: &Job, boundary: u64, thread: Option<String>) {
        if job.seq <= self.conversation.start || !job.engine.entry().is_some_and(|e| e.resume) {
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
        self.discard_review();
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

    fn goal(&self, floor: u64, chat: &str) -> Result<String, String> {
        let routes = self.journal.routes()?;
        Ok(self
            .journal
            .read(floor + 1)?
            .filter(|r| routes.destination(r) == chat)
            .and_then(|r| match r.item {
                ChatItem::User { text, .. } => Some(text),
                _ => None,
            })
            .unwrap_or_default())
    }

    fn review_access(&self, host: &dyn Host, c: &Context, policy: &Policy) -> Result<(), String> {
        if self.selection.needs_review(c, self.address())? {
            if !can_send(host, c, self.change.generation) {
                return Err(STALE.into());
            }
            if policy.full && !host.terminal(c) {
                return Err("terminal_input_required".into());
            }
        }
        Ok(())
    }

    pub(super) fn preview(
        &mut self,
        host: &dyn Host,
        c: &Context,
        engine: ChatEngine,
        model: Option<String>,
    ) -> Result<ChatReply, String> {
        let snapshot = self.idle_snapshot(c)?;
        if self.cut_for_owner()?.is_some() {
            return Err("continue_required".into());
        }
        let policy = policy(host, c, engine, model)?;
        self.review_access(host, c, &policy)?;
        let routes = self.journal.routes()?;
        let chat = self.address().to_owned();
        let (digest, notes) = self.memory.snapshot(c, host)?;
        let floor = if self.memory.external(&digest) {
            snapshot.change.revision
        } else {
            self.memory
                .floor()
                .max(self.selection.floor)
                .max(routes.floor(&chat))
        };
        let cursor = snapshot.change.revision;
        let delivered = routes.delivered(&chat, self.selection.delivered);
        let (page, work, goal) = self.review_window(host, c, &chat, cursor, floor)?;
        let empty = context::empty(&policy, &notes);
        let empty_without_memory = context::empty(&policy, "");
        let make = |n| context::build(&policy, n, &goal, &page, &work, floor, delivered);
        let full = make(&notes);
        let without_notes = make("");
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
        let review = format!("{:032x}", u128::from_be_bytes(bytes));
        self.selection.review = Some(Review {
            chat,
            floor,
            delivered,
            effort: None,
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
        if self.cut_for_owner()?.is_some() {
            return Err("continue_required".into());
        }
        let review = self.selection.review.as_ref().ok_or(STALE)?;
        if review.chat != self.address()
            || review.digest != self.memory.snapshot(c, host)?.0
            || review.id != id
            || review.engine != engine
            || review.caller != context::principal(c)?
            || snapshot.change.revision < review.cursor
            || policy(host, c, engine, review.policy.model.clone())? != review.policy
        {
            return Err(STALE.into());
        }
        self.review_access(host, c, &review.policy)?;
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
        let mut review = self.selection.review.take().ok_or(STALE)?;
        let text = match sharing {
            Sharing::Full => std::mem::take(&mut review.full),
            Sharing::WithoutNotes => std::mem::take(&mut review.without_notes),
            Sharing::Empty => std::mem::take(&mut review.empty),
            Sharing::EmptyWithoutMemory => std::mem::take(&mut review.empty_without_memory),
        };
        let handover = Some(context::handover(
            &text,
            self.selection.engine,
            self.selection.model.clone(),
        ));
        // drive only releases active after revoke and process teardown.
        self.selection.clear();
        self.selection.engine = engine;
        self.selection.effort = review.effort.clone();
        self.selection.next_effort = review.effort.clone();
        self.selection.model = review.policy.model.clone();
        self.selection.delivered = review.cursor;
        self.selection.frozen = Some(Frozen::new(c, &review, text, sharing)?);
        self.append(
            None,
            ChatItem::EngineChanged {
                effort: review.effort,
                generation,
                handover,
            },
            Durability::Sync,
        )?;
        self.selection.floor = self.journal.page(None)?.records.last().ok_or(BLOCKED)?.seq;
        self.selection.revision = self.selection.floor;
        if !self.journal.routes()?.many()
            && matches!(sharing, Sharing::WithoutNotes | Sharing::EmptyWithoutMemory)
        {
            self.memory.omit_once(c, self.selection.floor)?;
        }
        self.selection
            .accepted(engine, self.selection.model.clone());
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
    /// The owner is looking at, or approved, what the next agent gets.
    pub(super) fn handing_over(&self) -> bool {
        self.review.is_some() || self.frozen.is_some()
    }
}

impl Writer {
    pub(super) fn probe_for(&self, action: &ChatAction) -> Option<ChatEngine> {
        let s = &self.selection;
        match action {
            ChatAction::ListModels { engine, .. }
            | ChatAction::SetChoice {
                engine,
                effort: Some(_),
                ..
            }
            | ChatAction::SetChoice {
                engine,
                model: Some(_),
                ..
            } => Some(*engine),
            ChatAction::SendMessage { text, .. } if is_clear(text) => None,
            ChatAction::SendMessage { images, .. } if !images.is_empty() => Some(s.engine),
            ChatAction::AnswerTask(TaskAnswer { images, .. })
            | ChatAction::CommentTask(TaskComment { images, .. })
                if !images.is_empty() =>
            {
                Some(s.engine)
            }
            ChatAction::SendMessage { .. }
            | ChatAction::CommentTask(_)
            | ChatAction::AnswerTask(TaskAnswer { close: false, .. }) => {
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
        if !host.catalog().contains(&engine) || !host.installed(c, engine) {
            return Err("engine_unavailable".into());
        }
        let models = registry::models::allowed(c, engine).unwrap_or_default();
        if !host.current(
            c,
            &ChatAction::ListModels {
                model: None,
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
}

mod choose;

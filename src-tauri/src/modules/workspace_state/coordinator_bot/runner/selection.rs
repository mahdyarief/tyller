use super::*;
use context::Policy;

impl ChatEngine {
    pub(in super::super) fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

pub(super) struct Job {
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
    key: TurnKey,
    caller: String,
    policy: Policy,
    boundary: u64,
    thread: String,
}

impl Checkpoint {
    fn matches(&self, job: &Job) -> bool {
        job.engine == ChatEngine::Claude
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
}

pub(super) struct Selection {
    pub engine: ChatEngine,
    pub model: Option<String>,
    checkpoint: Option<Checkpoint>,
    floor: u64,
    delivered: u64,
    review: Option<Review>,
    frozen: Option<(Policy, String)>,
}

impl Selection {
    pub fn recover(journal: &dyn Journal, snapshot: &ChatSnapshot) -> Result<Self, String> {
        let mut selection = Self {
            engine: snapshot.engine,
            model: None,
            checkpoint: None,
            floor: 0,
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
        if snapshot.change.generation <= 1 {
            return Ok(selection);
        }
        let mut before = None;
        loop {
            let page = journal.page(before)?;
            if let Some(r) = page
                .records
                .iter()
                .rev()
                .find(|r| matches!(r.item, ChatItem::EngineChanged { .. }))
            {
                selection.engine = r.engine;
                selection.model = r.model.clone();
                selection.floor = r.seq;
                break;
            }
            let Some(next) = page.next_before else { break };
            before = Some(next);
        }
        Ok(selection)
    }

    pub fn completed(&mut self, job: &Job, boundary: u64, thread: Option<String>) {
        if job.engine != ChatEngine::Claude {
            return;
        }
        if let (Some(thread), Ok(caller)) = (thread, context::principal(&job.context)) {
            self.checkpoint = Some(Checkpoint {
                key: job.key.clone(),
                caller,
                policy: job.policy.clone(),
                boundary,
                thread,
            });
        }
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
    ) -> Result<ChatReply, String> {
        let snapshot = self.idle_snapshot(c)?;
        let policy = host.policy(c, engine)?;
        let work = host.work(c)?;
        let notes = host.notes(c)?;
        let goal = self.goal(0)?;
        let make = |n| {
            context::build(
                &policy,
                n,
                &goal,
                &snapshot.page,
                &work,
                0,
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
        });
        Ok(ChatReply::Preview {
            review,
            cursor,
            full,
            without_notes,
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
        if review.id != id
            || review.engine != engine
            || review.caller != context::principal(c)?
            || snapshot.change.revision < review.cursor
            || host.policy(c, engine)? != review.policy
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
            Sharing::Empty => String::new(),
        };
        // drive only releases active after revoke and process teardown.
        self.selection.clear();
        self.selection.engine = engine;
        self.selection.model = review.policy.model.clone();
        self.selection.delivered = review.cursor;
        self.selection.frozen = Some((review.policy, text));
        self.append(
            None,
            ChatItem::EngineChanged { generation },
            Durability::Sync,
        )?;
        self.selection.floor = self.journal.page(None)?.records.last().ok_or(BLOCKED)?.seq;
        Ok(())
    }

    pub(super) fn prepare(&mut self, host: &dyn Host, job: &mut Job) -> Result<(), String> {
        if job.key.generation != self.change.generation
            || job.engine != self.selection.engine
            || job.policy != host.policy(&job.context, job.engine)?
        {
            return Err(STALE.into());
        }
        self.selection.model = job.policy.model.clone();
        if let Some((policy, text)) = &self.selection.frozen {
            if policy != &job.policy {
                // Discard the obsolete handoff. A subsequent manual send starts
                // fresh at the marker and cannot include old notes or history.
                self.selection.clear();
                return Err(STALE.into());
            }
            job.extra = text.clone();
        } else {
            job.resume = self
                .selection
                .checkpoint
                .take()
                .filter(|cp| cp.matches(job))
                .map(|cp| cp.thread);
            let floor = self.selection.floor;
            let mut page = self.journal.page(None)?;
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
                "",
                &goal,
                &page,
                &work,
                floor,
                self.selection.delivered,
            );
            self.selection.delivered = cursor;
        }
        Ok(())
    }
}

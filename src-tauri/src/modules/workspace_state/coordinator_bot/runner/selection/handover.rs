//! The approved text lives in RAM. A restart reconstructs it from the original
//! journal window only if the context and policy still match the review.
use super::*;
use crate::modules::workspace_state::worker_request::fingerprint;

#[derive(serde::Serialize, serde::Deserialize)]
pub(in super::super) struct Frozen {
    #[serde(default)]
    caller: String,
    chat: String,
    activation: u64,
    cursor: u64,
    floor: u64,
    delivered: u64,
    include: bool,
    empty: bool,
    stamp: String,
    #[serde(skip)]
    cached: Option<String>,
    #[serde(skip)]
    prepared: Option<String>,
}

fn stamp(text: &str, policy: &Policy, digest: &str) -> Result<String, String> {
    // A new model within this engine is allowed. Its access must be unchanged.
    fingerprint((
        text,
        digest,
        policy.full,
        &policy.space_name,
        &policy.space_root,
        policy.mcp,
        &policy.instructions,
        policy.revision,
        policy.permissions,
    ))
}

impl Frozen {
    pub(super) fn new(
        c: &Context,
        review: &Review,
        text: String,
        sharing: Sharing,
    ) -> Result<Self, String> {
        Ok(Self {
            caller: review.caller.clone(),
            chat: review.chat.clone(),
            activation: c.activation,
            cursor: review.cursor,
            floor: review.floor,
            delivered: review.delivered,
            include: matches!(sharing, Sharing::Full | Sharing::Empty),
            empty: matches!(sharing, Sharing::Empty | Sharing::EmptyWithoutMemory),
            stamp: stamp(&text, &review.policy, &review.digest)?,
            cached: Some(text),
            prepared: None,
        })
    }

    pub(super) fn recover(
        saved: Option<String>,
        routes: &journal::chats::Routes,
        seq: u64,
    ) -> Result<Option<Self>, String> {
        let Some(json) = saved else { return Ok(None) };
        let frozen: Self = serde_json::from_str(&json).map_err(|_| BLOCKED)?;
        Ok(frozen.valid(routes, seq).then_some(frozen))
    }

    fn valid(&self, routes: &journal::chats::Routes, seq: u64) -> bool {
        routes.active(&self.chat) && routes.floor(&self.chat) < seq && self.cursor < seq
    }
}

impl Selection {
    pub(in super::super) fn needs_review(&self, c: &Context, chat: &str) -> Result<bool, String> {
        let Some(frozen) = self.frozen.as_ref().filter(|f| f.chat == chat) else {
            return Ok(false);
        };
        Ok(frozen.caller != context::principal(c)?)
    }

    pub(in super::super) fn engine_source(&self) -> Result<String, String> {
        let frozen = self.frozen.as_ref().ok_or(BLOCKED)?;
        Ok(format!(
            "handover/{}",
            serde_json::to_string(frozen).map_err(|_| BLOCKED)?
        ))
    }
    // Preparing a request alone must not spend the preview. Its Running
    // record commits the decision in the same journal as the engine switch.
    pub(in super::super) fn starts_handover(&self, turn: &str) -> bool {
        self.frozen.as_ref().and_then(|f| f.prepared.as_deref()) == Some(turn)
    }

    // Running spends the approval durably. Keep only its coordinates on
    // that driver so another chat cannot consume or return it.
    pub(in super::super) fn claim_preview(&mut self, turn: &str) -> Option<Frozen> {
        if !self.starts_handover(turn) {
            return None;
        }
        let mut frozen = self.frozen.take()?;
        frozen.cached = None;
        Some(frozen)
    }

    pub(in super::super) fn return_preview(&mut self, frozen: Frozen) {
        self.frozen = Some(frozen);
    }

    pub(in super::super) fn discard_review(&mut self) {
        self.invalidate_checkpoint();
        self.review = None;
    }

    pub(in super::super) fn discard_archived(&mut self, routes: &journal::chats::Routes) {
        if self
            .frozen
            .as_ref()
            .is_some_and(|f| !f.valid(routes, self.floor))
        {
            self.frozen = None;
        }
    }
}

impl Writer {
    pub(in super::super) fn takes_handover(&self, job: &Job) -> bool {
        !job.automatic
            && !job.continuing
            && job.review.is_none()
            && !self.wake.is_answer(&job.key.turn)
            && self
                .selection
                .frozen
                .as_ref()
                .is_some_and(|f| f.chat == journal::chats::origin(&job.key.turn))
    }

    pub(super) fn prepare_handover(
        &mut self,
        host: &dyn Host,
        job: &mut Job,
        notes: &str,
        digest: &str,
    ) -> Result<(), String> {
        let f = self.selection.frozen.as_ref().ok_or(STALE)?;
        if !f.caller.is_empty() && f.caller != context::principal(&job.context)? {
            return Err(STALE.into());
        }
        let notes = if f.include { notes } else { "" };
        let text = if let Some(text) = &f.cached {
            text.clone()
        } else if f.empty {
            context::empty(&job.policy, notes)
        } else {
            let (page, work, goal) =
                self.review_window(host, &job.context, &f.chat, f.cursor, f.floor)?;
            context::build(
                &job.policy,
                notes,
                &goal,
                &page,
                &work,
                f.floor,
                f.delivered,
            )
        };
        if f.caller.is_empty()
            || f.activation != job.context.activation
            || f.stamp != stamp(&text, &job.policy, digest)?
        {
            self.selection.clear();
            return Err(STALE.into());
        }
        job.extra = text;
        job.include_memory = f.include;
        self.selection.frozen.as_mut().ok_or(STALE)?.prepared = Some(job.key.turn.clone());
        Ok(())
    }

    pub(super) fn review_window(
        &self,
        host: &dyn Host,
        c: &Context,
        chat: &str,
        cursor: u64,
        floor: u64,
    ) -> Result<(ChatPage, context::Work, String), String> {
        let routes = self.journal.routes()?;
        let mut page = self.journal.page_in(cursor.checked_add(1), chat)?;
        page.records
            .retain(|r| r.turn.as_ref().is_none_or(|t| !routes.cleared.contains(t)));
        self.memory.filter(&mut page);
        self.selection.filter_conversation(&mut page);
        let mut work = host.work(c)?;
        work.follow = self.wake.open_ends();
        Self::task_work(&routes, chat, &mut work);
        work.models = host.worker_models(c);
        self.memory.sanitize_work(&mut work);
        let goal = if floor < cursor {
            self.goal(floor, chat)?
        } else {
            String::new()
        };
        Ok((page, work, self.memory.redact(&goal)))
    }
}

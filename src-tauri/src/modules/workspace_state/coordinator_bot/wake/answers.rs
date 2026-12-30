use super::*;
use crate::modules::workspace_state::task_list::{Ended, Status};
use destinations::Destination;

/// Only the model reads this. The chat keeps the owner's own words.
const RESUME: &str = "\n\nFollow this answer as written, even if it was not one of the choices. It settles only this question. Check the current state of the task and its workers before resuming: do not repeat finished or running work, and leave a newer question open. If it asks for changes, give them to the worker of this task, a finished one through agent_assign. If it picks a next step, that is the owner's go for exactly that work: start it now as for a new request, a free worker first, without asking again, on the open task it names, else on this one after completing its title and doneMeans. Keep a \"Follow-up to\" link there, leave the finished task closed and start nothing else. Cancel a task that only held this question if it is left unused, never one with a result.";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Pending {
    pub(super) by: Principal,
    pub(super) task: u32,
    pub(super) revision: u64,
    pub(super) question: u64,
    pub(super) generation: u64,
    pub(super) text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) images: Vec<String>,
    /// The sender's id of a comment. An answer has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) comment: Option<String>,
    #[serde(skip)]
    pub(super) turn: Option<String>,
    /// The task shows how the turn stands.
    #[serde(skip)]
    pub(super) told: bool,
}
impl Pending {
    pub(super) fn task(&self) -> u32 {
        self.task
    }
    pub(super) fn request(&self) -> String {
        match &self.comment {
            Some(key) => format!("{}{}/{key}", comments::PREFIX, self.task),
            None => format!("answer/{}/{}", self.task, self.question),
        }
    }
    /// Where the reply goes besides the chat.
    pub(super) fn destination(&self) -> Destination {
        match self.comment {
            Some(_) => Destination::Task { task: self.task },
            None => Destination::Chat,
        }
    }
    fn guide(&self) -> &'static str {
        if self.comment.is_some() {
            comments::GUIDE
        } else {
            RESUME
        }
    }
    /// Whether the task file holds what this turn is about.
    fn saved(&self, task: &ListTask) -> bool {
        if let Some(key) = &self.comment {
            return task.history.iter().any(|e| {
                e.kind == crate::modules::workspace_state::task_list::EntryKind::Comment
                    && e.key.as_ref() == Some(key)
            });
        }
        task.revision >= self.revision
            && task
                .decision
                .as_ref()
                .is_some_and(|d| d.answer.is_some() && d.revision == self.question)
    }
    fn action(&self, choice: u64) -> ChatAction {
        ChatAction::SendMessage {
            generation: self.generation,
            request: self.request(),
            text: self.text.clone(),
            images: self.images.clone(),
            choice_revision: (!self.images.is_empty()).then_some(choice),
        }
    }
}
impl State {
    pub(in super::super) fn is_answer(&self, turn: &str) -> bool {
        self.answers.iter().any(|p| p.turn.as_deref() == Some(turn))
    }
}
impl Writer {
    pub(in super::super) fn answer_task(
        &mut self,
        host: &dyn Host,
        c: Context,
        ask: TaskAnswer,
    ) -> Result<(ChatReply, bool), String> {
        if let Some(part) = &ask.part {
            for text in part.text.iter().chain(&part.selected) {
                ChatItem::check_message(text)?;
            }
        }
        let (task, mut settled) = (ask.task, ask.close);
        let ready = self.can_deliver(host, &c, &ask.images, ask.choice_revision);
        let mut next = self.wake.clone();
        host.answer(&c, &ask, &mut |row| {
            // To keep it for later or cancel it needs no agent and starts nothing.
            let left = row.status.is_closed() || row.status == Status::Planned;
            settled |= left && ask.images.is_empty();
            if !settled {
                ready.clone()?;
            }
            // Only the final row submits a turn. Earlier rows still require the same permission.
            settled |= row.pending();
            if !settled {
                let d = row.decision.as_ref().ok_or(STALE)?;
                let label = if d.confirm {
                    "Needs changes"
                } else {
                    "My answer"
                };
                let input = format!(
                    "Task #{} ({:?})\nQuestion: {:?}\n{label}: {}",
                    row.id,
                    row.title,
                    d.question,
                    d.answer_text().ok_or(STALE)?
                );
                ChatItem::check_message(&input)?;
                next.answers.push(Pending {
                    task,
                    revision: row.revision,
                    question: d.revision,
                    by: Principal::from(&c),
                    generation: self.change.generation,
                    text: input,
                    images: ask.images.clone(),
                    comment: None,
                    turn: None,
                    told: false,
                });
            }
            if let Some(entry) = next.tasks.get_mut(&u64::from(task)) {
                entry.person = row.person_revision;
            }
            if !settled || next.tasks.contains_key(&u64::from(task)) {
                next.save(self)?;
            }
            Ok(())
        })?;
        self.wake = next;
        if settled {
            return Ok((
                ChatReply::Changed {
                    change: self.change.clone(),
                },
                false,
            ));
        }
        self.deliver(host, c)
    }
    /// Refuses what the turn could not take, before the task is changed.
    pub(super) fn can_deliver(
        &self,
        host: &dyn Host,
        c: &Context,
        images: &[String],
        choice: Option<u64>,
    ) -> Result<(), String> {
        let policy = self.next_policy(host, c, false)?;
        if policy.full && !host.terminal(c) {
            return Err("terminal_input_required".into());
        }
        if images.is_empty() {
            return Ok(());
        }
        if choice != Some(self.selection.revision) {
            return Err(STALE.into());
        }
        engine::check_images(c, self.selection.engine, policy.model.as_deref())?;
        let message = journal::Message {
            text: "",
            images,
            caller: Some(c),
        };
        self.journal
            .accepted_turn("", self.change.generation, message)?;
        // No turn has them yet.
        self.journal.images("", images).map(|_| ())
    }
    /// Starts the turn of what was just saved.
    pub(super) fn deliver(
        &mut self,
        host: &dyn Host,
        c: Context,
    ) -> Result<(ChatReply, bool), String> {
        let last = self.wake.answers.last().ok_or(STALE)?;
        let (action, guide) = (last.action(self.selection.revision), last.guide());
        let sent = self.submit(host, c, action)?;
        if let ChatReply::Accepted { turn, .. } = &sent.0 {
            self.wake.answers.last_mut().unwrap().turn = Some(turn.clone());
            self.guide_answer(turn, guide);
        }
        Ok(sent)
    }
    /// A restored job starts from the saved text, so this may run twice.
    fn guide_answer(&mut self, turn: &str, guide: &str) {
        let job = self.queue.iter_mut().find(|j| j.key.turn == turn);
        if let Some(job) = job.filter(|j| !j.input.ends_with(guide)) {
            job.input.push_str(guide);
        }
    }
    pub(in super::super) fn restoring_answer(&self, turn: &str) -> bool {
        self.wake.is_answer(turn) && !self.queue.iter().any(|j| j.key.turn == turn)
    }
    pub(in super::super) fn index_answers(&mut self, queued: &[String]) -> Result<(), String> {
        let mut keep = Vec::new();
        for mut p in std::mem::take(&mut self.wake.answers) {
            if p.generation != self.change.generation {
                // Another agent took over since. It gets the words with a new turn.
                self.wake.moves.unheard(p);
                continue;
            }
            let c = p.by.context(self);
            let accepted = self.journal.accepted_turn(
                &p.request(),
                p.generation,
                journal::Message {
                    text: &p.text,
                    images: &p.images,
                    caller: Some(&c),
                },
            );
            // Lost images must not keep the chat closed.
            p.turn = match accepted {
                Err(_) if !p.images.is_empty() => None,
                other => other?,
            };
            if let Some(turn) = &p.turn {
                // The task still waits for the reply to a comment.
                if !queued.contains(turn) && p.comment.is_none() {
                    continue;
                }
            } else {
                // A prepared answer is committed only by the atomic task file replacement.
                use crate::modules::workspace_state::task_list;
                let path =
                    task_list::tasklist_path(&self.workspace, &self.space.id, &self.space.root)?;
                let list = task_list::load(&path).map_err(|_| BLOCKED)?;
                if !list.task(p.task).is_some_and(|t| p.saved(t)) {
                    continue;
                }
            }
            keep.push(p);
        }
        self.wake.answers = keep;
        Ok(())
    }
    pub(in super::super) fn resume_answers(&mut self, host: &dyn Host) -> Result<(), String> {
        if self.blocked {
            return Ok(());
        }
        for p in self.wake.answers.clone() {
            if let Some(turn) = &p.turn {
                if self.queue.iter().any(|j| j.key.turn == *turn) {
                    self.guide_answer(turn, p.guide());
                    continue;
                }
                if p.comment.is_some() {
                    continue;
                }
            }
            let c = p.by.context(self);
            let action = p.action(self.selection.revision);
            if !host.current(&c, &action)
                || (!host.terminal(&c) && host.policy(&c, self.selection.engine)?.full)
            {
                if let Some(turn) = &p.turn {
                    if self.journal.recover()?.queued.contains(turn) {
                        self.state(turn, TurnState::Cancelled, Some(STALE.into()))?;
                    }
                }
                if let Some(key) = &p.comment {
                    let _ = host.comment_ended(&c, &Ended::silent(p.task, key));
                }
                self.wake.answers.retain(|a| a.request() != p.request());
                self.wake.save(self)?;
                continue;
            }
            let sent = match self.submit(host, c, action) {
                // The images are gone, but the task holds the words.
                Err(_) if !p.images.is_empty() => {
                    let own = |a: &&mut Pending| a.request() == p.request();
                    let saved = self.wake.answers.iter_mut().find(own).ok_or(STALE)?;
                    saved.images.clear();
                    let words = saved.action(0);
                    self.wake.save(self)?;
                    self.submit(host, p.by.context(self), words)?
                }
                other => other?,
            };
            let (ChatReply::Accepted { turn, .. }, _) = sent else {
                return Err(BLOCKED.into());
            };
            self.guide_answer(&turn, p.guide());
            if let Some(a) = self
                .wake
                .answers
                .iter_mut()
                .find(|a| a.request() == p.request())
            {
                a.turn = Some(turn)
            }
        }
        self.settle_comments(host);
        Ok(())
    }
    pub(in super::super) fn forget_answer(&mut self, turn: &str) -> Result<(), String> {
        let own = |p: &&mut Pending| p.turn.as_deref() == Some(turn);
        if let Some(p) = self.wake.answers.iter_mut().find(own) {
            if p.comment.is_some() {
                p.told = false;
                return Ok(());
            }
        }
        self.drop_answer(turn)
    }
    pub(super) fn drop_answer(&mut self, turn: &str) -> Result<(), String> {
        let n = self.wake.answers.len();
        self.wake
            .answers
            .retain(|p| p.turn.as_deref() != Some(turn));
        if n != self.wake.answers.len() {
            self.wake.save(self)?;
        }
        Ok(())
    }
}

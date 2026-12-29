use super::*;

/// Only the model reads this. The chat keeps the owner's own words.
const RESUME: &str = "\n\nFollow this answer as written, even if it was not one of the choices. It settles only this question. Check the current state of the task and its workers before resuming: do not repeat finished or running work, and leave a newer question open. If it asks for changes, give them to the worker of this task, a finished one through agent_assign. If it picks a next step, that is the owner's go for exactly that work: start it now as for a new request, a free worker first, without asking again, on the open task it names, else on this one after completing its title and doneMeans. Keep a \"Follow-up to\" link there, leave the finished task closed and start nothing else. Cancel a task that only held this question if it is left unused, never one with a result.";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Pending {
    by: Principal,
    task: u32,
    revision: u64,
    question: u64,
    generation: u64,
    text: String,
    #[serde(skip)]
    turn: Option<String>,
}
impl Pending {
    pub(super) fn task(&self) -> u32 {
        self.task
    }
    fn request(&self) -> String {
        format!("answer/{}/{}", self.task, self.question)
    }
    fn action(&self) -> ChatAction {
        ChatAction::SendMessage {
            generation: self.generation,
            request: self.request(),
            text: self.text.clone(),
            images: vec![],
            choice_revision: None,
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
        task: u32,
        revision: u64,
        text: String,
        close: bool,
    ) -> Result<(ChatReply, bool), String> {
        // Closing works without a chat agent and starts nothing.
        if !close {
            self.next_policy(host, &c, false)?;
        }
        let mut next = self.wake.clone();
        host.answer(&c, task, revision, &text, close, &mut |row| {
            if !close {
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
                    d.answer.as_deref().ok_or(STALE)?
                );
                next.answers.push(Pending {
                    task,
                    revision: row.revision,
                    question: d.revision,
                    by: Principal::from(&c),
                    generation: self.change.generation,
                    text: input,
                    turn: None,
                });
            }
            if let Some(entry) = next.tasks.get_mut(&u64::from(task)) {
                entry.person = row.person_revision;
            }
            if !close || next.tasks.contains_key(&u64::from(task)) {
                next.save(self)?;
            }
            Ok(())
        })?;
        self.wake = next;
        if close {
            return Ok((
                ChatReply::Changed {
                    change: self.change.clone(),
                },
                false,
            ));
        }
        let action = self.wake.answers.last().ok_or(STALE)?.action();
        let sent = self.submit(host, c, action)?;
        if let ChatReply::Accepted { turn, .. } = &sent.0 {
            self.wake.answers.last_mut().unwrap().turn = Some(turn.clone());
            self.guide_answer(turn);
        }
        Ok(sent)
    }
    /// A restored job starts from the saved text, so this may run twice.
    fn guide_answer(&mut self, turn: &str) {
        let job = self.queue.iter_mut().find(|j| j.key.turn == turn);
        if let Some(job) = job.filter(|j| !j.input.ends_with(RESUME)) {
            job.input.push_str(RESUME);
        }
    }
    pub(in super::super) fn restoring_answer(&self, turn: &str) -> bool {
        self.wake.is_answer(turn) && !self.queue.iter().any(|j| j.key.turn == turn)
    }
    pub(in super::super) fn index_answers(&mut self, queued: &[String]) -> Result<(), String> {
        let mut keep = Vec::new();
        for mut p in std::mem::take(&mut self.wake.answers) {
            if p.generation != self.change.generation {
                continue;
            }
            p.turn = self.journal.accepted_turn(
                &p.request(),
                p.generation,
                journal::Message {
                    text: &p.text,
                    images: &[],
                    caller: None,
                },
            )?;
            if let Some(turn) = &p.turn {
                if !queued.contains(turn) {
                    continue;
                }
            } else {
                // A prepared answer is committed only by the atomic task file replacement.
                use crate::modules::workspace_state::task_list;
                let path =
                    task_list::tasklist_path(&self.workspace, &self.space.id, &self.space.root)?;
                let list = task_list::load(&path).map_err(|_| BLOCKED)?;
                if !list.task(p.task).is_some_and(|t| {
                    t.revision >= p.revision
                        && t.decision
                            .as_ref()
                            .is_some_and(|d| d.answer.is_some() && d.revision == p.question)
                }) {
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
                    self.guide_answer(turn);
                    continue;
                }
            }
            let c = p.by.context(self);
            if !host.current(&c, &p.action()) {
                if let Some(turn) = &p.turn {
                    self.state(turn, TurnState::Cancelled, Some(STALE.into()))?;
                }
                self.wake.answers.retain(|a| a.request() != p.request());
                self.wake.save(self)?;
                continue;
            }
            let (ChatReply::Accepted { turn, .. }, _) = self.submit(host, c, p.action())? else {
                return Err(BLOCKED.into());
            };
            self.guide_answer(&turn);
            if let Some(a) = self
                .wake
                .answers
                .iter_mut()
                .find(|a| a.request() == p.request())
            {
                a.turn = Some(turn)
            }
        }
        Ok(())
    }
    pub(in super::super) fn forget_answer(&mut self, turn: &str) -> Result<(), String> {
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

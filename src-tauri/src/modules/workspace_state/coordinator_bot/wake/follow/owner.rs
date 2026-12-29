//! What the owner wrote on a task card, for the review of that task.
use super::*;

/// A worker event starts with the worker's name, and a name cannot hold a line
/// break. So no worker can write an event that starts like this.
pub(crate) const OWNER: &str = "Owner message\n";
/// The newest messages one review gets.
const MESSAGES: usize = 8;

impl Review {
    /// A new event asks for a decision. Messages before the last settled one were read.
    pub(super) fn reopen(&mut self, seq: u64) {
        if !self.pending {
            self.heard = self.seq;
        }
        if self.report == 0 {
            self.report = self.seq;
        }
        self.seq = seq;
        self.pending = true;
        self.fresh = true;
        self.why = None;
    }
}

impl Writer {
    pub(in super::super::super) fn follow_action(
        &mut self,
        host: &dyn Host,
        c: Context,
        action: ChatAction,
    ) -> Result<(ChatReply, bool), String> {
        match action {
            ChatAction::ContinueWorker { task, seq, .. } => {
                self.continue_worker(host, c, task, seq)
            }
            ChatAction::InstructTask(ask) => self.instruct_task(host, c, ask),
            ChatAction::ConfigureFollow { enabled, .. } => self.configure_follow(enabled),
            _ => Err(STALE.into()),
        }
    }

    /// Wakes a review of the task with the owner's words. A task without a report
    /// that a review can answer gets an ordinary turn of this person instead.
    fn instruct_task(
        &mut self,
        host: &dyn Host,
        c: Context,
        ask: Instruction,
    ) -> Result<(ChatReply, bool), String> {
        let work = host.work(&c)?;
        let row = work.tasks.iter().find(|t| t["id"] == ask.task);
        let title = row.ok_or(STALE)?["title"].clone();
        let by = Principal::from(&c);
        let book = if self.active.is_none() && self.queue.is_empty() {
            self.observe(host)?
        } else {
            delegation::load(&self.workspace, &self.space, self.change.activation_epoch)?
        };
        // A grouped turn runs with the rights of whoever turned it on.
        let grouped = self.wake.owner.is_some();
        let same = self.wake.owner.as_ref().is_none_or(|owner| *owner == by);
        let run = self.wake.follow.tasks.get(&ask.task).map(|r| r.run.clone());
        let run = run.filter(|run| {
            same && !book.stopped.contains(&ask.task)
                && book.runs.get(run).is_some_and(|(id, _)| *id == ask.task)
        });
        let Some(run) = run else {
            let action = ChatAction::SendMessage {
                images: vec![],
                choice_revision: None,
                generation: ask.generation,
                request: ask.request,
                text: format!("Task #{} ({title}): {}", ask.task, ask.text),
            };
            return self.submit(host, c, action);
        };
        let item = ChatItem::Worker {
            run,
            task: Some(ask.task.to_string()),
            summary: format!("{OWNER}{}", ask.text),
        };
        let seq = self.append_seq(None, item, Durability::Sync)?;
        let r = self.wake.follow.tasks.get_mut(&ask.task).ok_or(STALE)?;
        r.reopen(seq);
        r.asked = seq;
        r.by = Some(by);
        r.count = 0;
        r.stopped = false;
        r.grouped = grouped;
        self.wake.save(self)?;
        Ok((
            ChatReply::Changed {
                change: self.refresh()?,
            },
            true,
        ))
    }

    /// The last worker report of a task and the owner messages no review has read.
    fn evidence(&self, id: u32) -> Result<(String, Vec<String>), String> {
        let entry = self.wake.follow.tasks.get(&id).ok_or(STALE)?;
        let number = id.to_string();
        // Versions before owner messages saved only `seq`.
        let seq = if entry.report == 0 {
            entry.seq
        } else {
            entry.report
        };
        let ChatItem::Worker { summary, .. } = self.journal.read(seq)?.ok_or(STALE)?.item else {
            return Err(STALE.into());
        };
        let mut words = vec![];
        for record in self.since(entry.heard)? {
            let ChatItem::Worker { task, summary, .. } = record.item else {
                continue;
            };
            if task.as_deref() != Some(&number) {
                continue;
            }
            if let Some(text) = summary.strip_prefix(OWNER) {
                words.push(text.to_owned());
            }
        }
        words.drain(..words.len().saturating_sub(MESSAGES));
        Ok((summary, words))
    }

    /// The report, and the owner's messages as one sentence when there are any.
    pub(in super::super) fn owner_words(&self, id: u32) -> Result<(String, String), String> {
        let (report, words) = self.evidence(id)?;
        let line = format!(
            " Owner messages on task #{id}, oldest first: {}.",
            serde_json::json!(words)
        );
        Ok((
            report,
            if words.is_empty() {
                String::new()
            } else {
                line
            },
        ))
    }
}

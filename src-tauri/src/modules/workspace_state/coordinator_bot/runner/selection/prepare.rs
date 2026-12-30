use super::*;

impl Writer {
    pub(in super::super) fn prepare(
        &mut self,
        host: &dyn Host,
        job: &mut Job,
    ) -> Result<(), String> {
        if job.key.generation != self.change.generation
            || job.engine != self.selection.engine
            || (!job.restored
                && job.policy != policy(host, &job.context, job.engine, job.policy.model.clone())?)
        {
            return Err(STALE.into());
        }
        let routes = self.journal.routes()?;
        let chat = routes.turn(&job.key.turn);
        self.context_chat = chat.to_owned();
        self.context_floor = routes.floor(chat);
        self.selection.effort = job.effort.clone();
        self.selection.model = job.policy.model.clone();
        let (digest, notes) = self.memory.snapshot(&job.context, host)?;
        let external = self.memory.external(&digest);
        if external {
            self.selection.checkpoint = None;
            self.memory
                .cut(&memory::dir(&job.context)?, job.seq.saturating_sub(1), None)?;
        }
        if let Some((policy, text, expected, include, _)) =
            self.selection.frozen.as_ref().filter(|f| f.4 == chat)
        {
            if expected != &digest || policy != &job.policy {
                // Discard the obsolete handoff. A subsequent manual send starts
                // fresh at the marker and cannot include old notes or history.
                self.selection.clear();
                return Err(STALE.into());
            }
            job.extra = text.clone();
            job.include_memory = *include;
        } else {
            let crossed = job.continuing && routes.cleared.contains(&job.key.turn);
            let previous = job.seq <= self.selection.conversation.start;
            let start = self.selection.turn_floor(job)?;
            job.include_memory = self.memory.included(start);
            job.resume = self
                .selection
                .checkpoint
                .take()
                .filter(|cp| {
                    !job.restored
                        && cp.matches(job)
                        && journal::chats::origin(&cp.key.turn) == chat
                        && routes.turn(&cp.key.turn) == chat
                })
                .map(|cp| cp.thread);
            let floor = start.max(self.memory.floor()).max(self.context_floor);
            let mut page = self
                .journal
                .page_in(previous.then_some(self.selection.conversation.start), chat)?;
            if !previous {
                self.selection.filter_conversation(&mut page);
            }
            // The explicit continuation gets its own redacted goal and receipts.
            // Never join its pre-clear records with the newer conversation.
            page.records.retain(|r| {
                !crossed && r.turn.as_ref().is_none_or(|t| !routes.cleared.contains(t))
            });
            self.memory.filter(&mut page);
            let cursor = page.records.last().map_or(0, |r| r.seq);
            page.records.retain(|r| {
                r.seq < job.seq
                    || !matches!(r.item, ChatItem::User { .. })
                    || (job.continuing && r.turn.as_ref() == Some(&job.key.turn))
            });
            let mut work = host.work(&job.context)?;
            if job.review.is_none() && !job.automatic {
                work.follow = self
                    .wake
                    .stalled_in(&work.tasks, |id| routes.task(id as u32) == chat);
                if !work.follow.is_empty() {
                    self.wake.save(self)?;
                }
            }
            work.follow.extend(self.wake.open_ends());
            Self::task_work(&routes, chat, &mut work);
            work.models = host.worker_models(&job.context);
            let goal = if job.continuing {
                if job.seq <= floor && !crossed {
                    return Err(STALE.into());
                }
                let saved = self.journal.saved(&job.key.turn)?.ok_or(STALE)?;
                let ChatItem::User { text, .. } = saved.record.item else {
                    return Err(STALE.into());
                };
                text
            } else if job.seq > floor + 1 {
                self.goal(floor, chat)?
            } else {
                String::new()
            };
            self.memory.sanitize_work(&mut work);
            let goal = self.memory.redact(&goal);
            job.extra = context::build(
                &job.policy,
                if job.include_memory { &notes } else { "" },
                &goal,
                &page,
                &work,
                floor,
                routes.delivered(chat, self.selection.delivered),
            );
            if !previous
                && !crossed
                && job.review.is_none()
                && job.policy.mcp
                && host.bridge_available()
            {
                context::history_hint(&mut job.extra);
            }
            self.selection.delivered = self.selection.delivered.max(cursor);
        }
        if let Some(text) = self.first_run(job, host, &notes)? {
            job.extra.push_str(text);
        }
        #[cfg(unix)]
        {
            self.selection.history = history::Window::at(job, self.change.revision, routes);
        }
        let bound = self.wake.is_answer(&job.key.turn);
        self.memory.begin(job, host, digest, bound);
        Ok(())
    }
}

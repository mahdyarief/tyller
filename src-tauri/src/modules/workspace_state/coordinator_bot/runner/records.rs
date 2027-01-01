use super::*;
impl Writer {
    /// Host-only export of the whole chat.
    pub(super) fn archive(&self, c: &Context) -> Result<(ChatReply, bool), String> {
        if !matches!(c.caller, Caller::Desktop(_)) {
            return Err(STALE.into());
        }
        let parent = self.workspace.parent().ok_or(BLOCKED)?;
        let path = journal::archive(&self.workspace, &self.space, parent)?;
        Ok((
            ChatReply::Archived {
                path: path.to_string_lossy().into_owned(),
            },
            false,
        ))
    }

    pub(super) fn append(
        &mut self,
        turn: Option<&str>,
        item: ChatItem,
        durability: Durability,
    ) -> Result<(), String> {
        self.append_seq(turn, item, durability).map(|_| ())
    }

    pub(super) fn append_seq(
        &mut self,
        turn: Option<&str>,
        item: ChatItem,
        durability: Durability,
    ) -> Result<u64, String> {
        let record = ChatRecord {
            version: 1,
            seq: 0,
            timestamp_ms: 0,
            revision: 0,
            turn: turn.map(String::from),
            request: None,
            source: if matches!(
                item,
                ChatItem::EngineChanged {
                    handover: Some(_),
                    ..
                }
            ) || (matches!(
                item,
                ChatItem::Turn {
                    state: TurnState::Failed,
                    ..
                }
            ) && turn.is_some_and(|t| self.selection.starts_handover(t)))
            {
                self.selection.engine_source()?
            } else if matches!(
                item,
                ChatItem::NewConversation
                    | ChatItem::MemoryUpdated {
                        author: Some(MemoryAuthor::You),
                        ..
                    }
            ) {
                "you".into()
            } else {
                "bot".into()
            },
            engine: self.selection.engine,
            model: self.selection.model.clone(),
            item,
        };
        match self.journal.append(record, durability) {
            Ok(seq) => Ok(seq),
            Err(_) => {
                self.blocked = true;
                Err(BLOCKED.into())
            }
        }
    }

    pub(super) fn state(
        &mut self,
        turn: &str,
        state: TurnState,
        reason: Option<String>,
    ) -> Result<(), String> {
        if state == TurnState::Running && reason.is_none() && self.selection.starts_handover(turn) {
            self.finish_state(turn, state, Some("handover".into()), None, None)?;
            return Ok(());
        }
        self.finish_state(turn, state, reason, None, None)
    }

    pub(super) fn refresh(&mut self) -> Result<ChatChanged, String> {
        let mut change = self.journal.metadata(self.change.activation_epoch)?.1;
        if self.active.is_some() {
            change.turn = self.active.as_ref().map(|a| a.key.turn.clone());
            change.context = self.change.context.take();
            change.activity = self.change.activity.take();
            change.activity_at = self.change.activity_at;
        }
        self.change = change;
        Ok(self.change.clone())
    }

    pub(super) fn stop(&mut self, host: &dyn Host) -> Result<(), String> {
        if let Some(active) = &mut self.active {
            if !active.stopped {
                active.stopped = true;
                #[cfg(target_os = "linux")]
                policy::cancel_reviews(&mut self.reviews);
                if host.revoke(&active.key).is_err() {
                    self.blocked = true;
                    return Err(BLOCKED.into());
                }
            }
        }
        Ok(())
    }

    pub(super) fn invalidate(&mut self, host: &dyn Host) -> Result<(), String> {
        self.stop_all(host)?;
        while let Some(job) = self.queue.pop_front() {
            if !job.continuing {
                self.state(&job.key.turn, TurnState::Cancelled, None)?;
            }
        }
        Ok(())
    }
}

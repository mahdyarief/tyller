use super::*;

impl Writer {
    pub(super) fn prepare_terminal(
        &mut self,
        host: &dyn Host,
        c: &Context,
        model: Option<&str>,
    ) -> Result<bool, String> {
        let engine = ChatEngine::Freebuff;
        if model.is_some()
            || !host.catalog().contains(&engine)
            || !host.available(engine)
            || !host.policy(c, engine)?.mcp
        {
            return Err("engine_unavailable".into());
        }
        // Retain queued text in history. Never deliver it after a switch.
        while let Some(job) = self.queue.pop_front() {
            self.state(
                &job.key.turn,
                TurnState::Cancelled,
                Some("manual_terminal".into()),
            )?;
        }
        if self.active.is_none() {
            self.select_terminal()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(in super::super) fn terminal_selected(&self) -> bool {
        self.selection.engine == ChatEngine::Freebuff
            || self
                .selection
                .pending
                .as_ref()
                .is_some_and(|p| p.agent_id == ChatEngine::Freebuff)
    }

    pub(in super::super) fn select_terminal(&mut self) -> Result<(), String> {
        let generation = self.change.generation.checked_add(1).ok_or(BLOCKED)?;
        self.selection.clear();
        self.selection.engine = ChatEngine::Freebuff;
        self.selection.model = None;
        self.append(
            None,
            ChatItem::EngineChanged {
                generation,
                handover: None,
            },
            Durability::Sync,
        )?;
        let seq = self.journal.page(None)?.records.last().ok_or(BLOCKED)?.seq;
        self.selection.floor = seq;
        self.selection.revision = seq;
        self.selection.accepted(ChatEngine::Freebuff, None);
        Ok(())
    }
}

use super::*;

impl Writer {
    pub(in super::super) fn choose(
        &mut self,
        host: &dyn Host,
        c: &Context,
        engine: ChatEngine,
        model: Option<String>,
        effort: Option<String>,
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
        if let Some(value) = &effort {
            registry::models::validate_effort(c, engine, model.as_deref(), value)?;
        }
        if handover && !pending {
            let preview = self.preview(host, c, engine, model)?;
            self.selection.review.as_mut().ok_or(STALE)?.effort = effort;
            return Ok((preview, false));
        }
        let selected = policy(host, c, engine, model.clone())?;
        let action = ChatAction::SetChoice {
            choice_revision: None,
            effort: effort.clone(),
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
                    effort: effort.clone(),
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
                effort,
                agent_id: engine,
                model_id: model,
            });
        } else {
            if let Some((frozen, ..)) = &mut s.frozen {
                // Preserve the confirmed context, without relaxing the policy checks.
                frozen.model = selected.model;
            }
            s.effort = effort.clone();
            s.next_effort = effort;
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

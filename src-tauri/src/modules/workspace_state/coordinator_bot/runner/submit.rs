use super::*;

impl Writer {
    pub(super) fn submit(
        &mut self,
        host: &dyn Host,
        c: Context,
        action: ChatAction,
    ) -> Result<(ChatReply, bool), String> {
        let ChatAction::SendMessage {
            images,
            request,
            text,
            choice_revision,
            generation,
        } = action
        else {
            return Err(STALE.into());
        };
        ChatItem::check_message(&text)?;
        let message = || journal::Message {
            text: &text,
            images: &images,
            caller: Some(&c),
        };
        if request.starts_with(next_step::PREFIX) {
            if let Some(turn) = self
                .journal
                .accepted_turn(&request, generation, message())?
            {
                return Ok((ChatReply::Accepted { request, turn }, false));
            }
            self.check_next(&c, &request, &text)?;
        }
        if !images.is_empty() && choice_revision != Some(self.selection.revision) {
            return Err(STALE.into());
        }
        if choice_revision.is_some_and(|seen| seen != self.selection.revision) {
            let turn = self
                .journal
                .accepted_turn(&request, generation, message())?
                .ok_or(STALE)?;
            return Ok((ChatReply::Accepted { request, turn }, false));
        }
        let engine = self.selection.engine;
        let policy = self.next_policy(host, &c, request.starts_with("wake/"))?;
        if !images.is_empty() {
            engine::check_images(&c, engine, policy.model.as_deref())?;
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
        let key = TurnKey {
            space: c.space.clone(),
            activation: c.activation,
            generation,
            turn: self.turn_id(&request, u128::from_be_bytes(bytes))?,
        };
        let source = if request.starts_with("wake/") {
            "automatic"
        } else {
            match c.caller {
                Caller::Desktop(_) => "desktop",
                Caller::Browser(_) => "browser",
            }
        };
        let receipt = self.journal.submit(
            &request,
            message(),
            &key,
            source,
            engine,
            policy.model.as_deref(),
        )?;
        let enqueue = !receipt.duplicate || self.restoring_answer(&receipt.turn);
        if !enqueue {
            let original = self.journal.read(receipt.seq)?.ok_or(BLOCKED)?;
            if original.request.as_ref() != Some(&request)
                || original.turn.as_ref() != Some(&receipt.turn)
            {
                return Err(BLOCKED.into());
            }
        } else {
            if let Some(next) = &self.selection.pending {
                self.selection.next_effort = next.effort.clone();
            }
            self.selection.accepted(engine, policy.model.clone());
            self.queue.push_back(Job {
                restored: false,
                continuing: false,
                effort: self.selection.next_effort.clone(),
                choice_revision: self.selection.revision,
                review: None,
                about: tracking::about(&request, &text),
                include_memory: true,
                automatic: source == "automatic",
                engine,
                seq: receipt.seq,
                policy,
                extra: String::new(),
                resume: None,
                key: TurnKey {
                    turn: receipt.turn.clone(),
                    ..key
                },
                context: c,
                input: text,
                images,
            });
        }
        self.refresh()?;
        Ok((
            ChatReply::Accepted {
                request,
                turn: receipt.turn,
            },
            enqueue,
        ))
    }
}

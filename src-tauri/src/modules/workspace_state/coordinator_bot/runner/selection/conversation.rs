use super::*;

pub(in super::super) fn is_clear(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/clear")
}

impl Writer {
    pub(in super::super) fn new_conversation(
        &mut self,
        c: &Context,
    ) -> Result<(ChatReply, bool), String> {
        let snapshot = self.idle_snapshot(c)?;
        let routes = self.journal.routes()?;
        if routes.many() {
            let id = self.address();
            if self
                .journal
                .page_in(None, id)?
                .records
                .last()
                .is_some_and(|r| matches!(r.item, ChatItem::NewConversation))
            {
                return Ok((
                    ChatReply::Changed {
                        change: snapshot.change,
                    },
                    false,
                ));
            }
            self.route_notice(format!("chat/clear/{id}"), "New conversation".into())?;
            self.selection.discard_review();
            self.selection.discard_archived(&*self.journal.routes()?);
            return Ok((
                ChatReply::Changed {
                    change: self.change.clone(),
                },
                true,
            ));
        }
        if snapshot
            .page
            .records
            .last()
            .is_some_and(|r| matches!(r.item, ChatItem::NewConversation))
        {
            return Ok((
                ChatReply::Changed {
                    change: snapshot.change,
                },
                false,
            ));
        }
        let cut = self.journal.interruption()?;
        let seq = self.append_seq(None, ChatItem::NewConversation, Durability::Sync)?;
        self.selection.clear();
        self.selection
            .conversation
            .start_at(seq, self.selection.floor, cut.as_ref());
        self.selection.floor = seq;
        self.selection.delivered = seq;
        let change = self.refresh()?;
        Ok((ChatReply::Changed { change }, true))
    }
}

impl Selection {
    pub(in super::super) fn before_clear(&self, turn: &str) -> bool {
        self.conversation
            .interrupted
            .as_ref()
            .is_some_and(|(old, _)| old == turn)
    }

    pub(super) fn turn_floor(&self, job: &Job) -> Result<u64, String> {
        if job.seq > self.conversation.start {
            return Ok(self.floor);
        }
        self.conversation
            .interrupted
            .as_ref()
            .filter(|(turn, _)| turn == &job.key.turn)
            .map(|(_, floor)| *floor)
            .ok_or_else(|| STALE.into())
    }

    pub(super) fn filter_conversation(&self, page: &mut ChatPage) {
        if let Some((turn, _)) = &self.conversation.interrupted {
            page.records.retain(|r| r.turn.as_ref() != Some(turn));
        }
    }
}

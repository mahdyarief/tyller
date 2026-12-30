use super::*;
impl Writer {
    pub(super) fn page_in(
        &self,
        before: Option<u64>,
        chat: Option<&str>,
    ) -> Result<ChatPage, String> {
        let room = chat.and_then(|id| self.index.routes.number(id));
        let mut records = Vec::new();
        let mut next_before = None;
        let mut bytes = 64;
        for (_, pos) in self
            .index
            .positions
            .range(..before.unwrap_or(u64::MAX))
            .rev()
        {
            if room
                .zip(pos.room)
                .is_some_and(|(expected, entry)| expected != entry)
            {
                continue;
            }
            if records.len() == PAGE_RECORDS || bytes + pos.len > PAGE_BYTES {
                next_before = records.last().map(|r: &ChatRecord| r.seq);
                break;
            }
            let mut record = self.disk.read(*pos).map_err(|_| ERROR)?;
            if chat.is_some_and(|id| self.index.routes.destination(&record) != id) {
                continue;
            }
            if record.source.starts_with("chat/clear/") {
                record.item = ChatItem::NewConversation;
            }
            if matches!(record.item, ChatItem::EngineChanged { .. })
                && record.source.starts_with("handover/")
            {
                record.source = "bot".into();
            }
            restart::show_tracking(&mut record);
            if let ChatItem::Turn {
                state: TurnState::Queued,
                reason,
                ..
            } = &mut record.item
            {
                *reason = None;
            }
            if record.source == "tool" {
                if let ChatItem::EffectStarted { operation }
                | ChatItem::EffectEnded { operation, .. } = &mut record.item
                {
                    if let Some(n) = operation.find(' ') {
                        operation.truncate(n);
                    }
                }
            }
            if matches!(record.item, ChatItem::Choice { .. }) {
                continue;
            }
            if let (
                Some(turn),
                ChatItem::Assistant {
                    batch: Some(batch), ..
                },
            ) = (&record.turn, &record.item)
            {
                if self.index.latest_answer.get(turn) != Some(batch) {
                    continue;
                }
            }
            bytes += pos.len;
            records.push(record);
        }
        records.reverse();
        Ok(ChatPage {
            records,
            next_before,
        })
    }
}

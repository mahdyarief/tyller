//! What the chat reads of the journal.
use super::*;

impl Writer {
    pub(super) fn metadata(&self, activation: u64) -> (ChatEngine, ChatChanged) {
        (
            self.index.engine.unwrap_or(registry::DEFAULT),
            ChatChanged {
                activation_epoch: activation,
                generation: self.index.generation,
                revision: self.index.revision,
                ..Default::default()
            },
        )
    }

    pub(super) fn page(&self, before: Option<u64>) -> Result<ChatPage, String> {
        let mut records = Vec::new();
        let mut next_before = None;
        let mut bytes = 64;
        for (_, pos) in self
            .index
            .positions
            .range(..before.unwrap_or(u64::MAX))
            .rev()
        {
            if records.len() == PAGE_RECORDS || bytes + pos.len > PAGE_BYTES {
                next_before = records.last().map(|r: &ChatRecord| r.seq);
                break;
            }
            let mut record = self.disk.read(*pos).map_err(|_| ERROR)?;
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

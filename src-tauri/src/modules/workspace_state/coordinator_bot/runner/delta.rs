use super::*;

// Retain only sequence numbers and one partial answer per recent revision,
// independent of device count. A cursor lives only as long as this writer.
#[derive(Default)]
pub(super) struct Windows(VecDeque<Window>);

struct Window {
    chat: Option<String>,
    cursor: String,
    change: ChatChanged,
    sequences: Vec<u64>,
    partial: Option<(u64, String, String)>,
}

impl Windows {
    pub(super) fn encode(&mut self, reply: &mut ChatReply, since: Option<&str>) {
        let ChatReply::Snapshot {
            snapshot,
            cursor,
            delta,
            ..
        } = reply
        else {
            return;
        };
        let chat = snapshot.chats.as_ref().map(|list| list.current.clone());
        let change = &snapshot.change;
        let records = &mut snapshot.page.records;
        self.0.retain(|w| {
            w.change.activation_epoch == change.activation_epoch
                && w.change.generation == change.generation
                && w.change.revision <= change.revision
        });
        if self
            .0
            .back()
            .is_none_or(|w| w.chat != chat || w.change.revision != change.revision)
        {
            let mut bytes = [0u8; 16];
            if getrandom::fill(&mut bytes).is_err() {
                return;
            }
            let id = u128::from_le_bytes(bytes);
            let partial = records.iter().rev().find_map(|r| match (&r.turn, &r.item) {
                (
                    Some(turn),
                    ChatItem::Assistant {
                        batch: Some(_),
                        partial: true,
                        text,
                        ..
                    },
                ) => Some((r.seq, turn.clone(), text.clone())),
                _ => None,
            });
            self.0.push_back(Window {
                chat: chat.clone(),
                cursor: format!("{id:032x}"),
                change: change.clone(),
                sequences: records.iter().map(|r| r.seq).collect(),
                partial,
            });
            if self.0.len() > 4 {
                self.0.pop_front();
            }
        }
        *cursor = self.0.back().map(|w| w.cursor.clone());
        let Some(base) = self
            .0
            .iter()
            .find(|w| w.chat == chat && Some(w.cursor.as_str()) == since)
        else {
            return;
        };
        if records
            .first()
            .is_some_and(|r| r.seq > base.change.revision.saturating_add(1))
        {
            return;
        }
        let mut keep = Vec::new();
        records.retain(|r| {
            if base.sequences.binary_search(&r.seq).is_ok() {
                keep.push(r.seq);
                false
            } else {
                true
            }
        });
        let mut prefix = None;
        if let Some((seq, turn, text)) = &base.partial {
            for r in records {
                if r.turn.as_ref() != Some(turn) || r.seq <= *seq {
                    continue;
                }
                if let ChatItem::Assistant {
                    batch: Some(_),
                    text: next,
                    ..
                } = &mut r.item
                {
                    if let Some(suffix) = next.strip_prefix(text) {
                        *next = suffix.to_owned();
                        prefix = Some((*seq, r.seq));
                    }
                    break;
                }
            }
        }
        *delta = Some(Box::new(ChatDelta {
            base: base.cursor.clone(),
            keep,
            prefix,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(seq: u64, text: String) -> ChatRecord {
        ChatRecord {
            version: 1,
            seq,
            timestamp_ms: 1234567890000,
            revision: seq,
            turn: Some("answer".into()),
            request: None,
            source: "bot".into(),
            engine: ChatEngine::Codex,
            model: None,
            item: ChatItem::Assistant {
                batch: Some(seq),
                text,
                partial: true,
                truncated: false,
                shape: None,
            },
        }
    }

    fn reply(step: u64, generation: u64) -> ChatReply {
        let mut records = Vec::new();
        for seq in 1..50 {
            let mut row = record(seq, String::new());
            row.turn = Some(format!("old-{seq}"));
            if let ChatItem::Assistant { partial, .. } = &mut row.item {
                *partial = false;
            }
            let size = serde_json::to_vec(&row).unwrap().len();
            if let ChatItem::Assistant { text, .. } = &mut row.item {
                *text = "x".repeat(345 - size);
            }
            records.push(row);
        }
        records.push(record(49 + step, "a".repeat(step as usize * 128)));
        ChatReply::Snapshot {
            cursor: None,
            delta: None,
            access: None,
            wake: None,
            policy_access: None,
            engines: None,
            snapshot: Box::new(ChatSnapshot {
                chats: None,
                image_support: Some(ImageSupport::Unsupported),
                change: ChatChanged {
                    activation_epoch: 1,
                    generation,
                    revision: 49 + step,
                    ..Default::default()
                },
                engine: ChatEngine::Codex,
                available: true,
                cli_only: None,
                can_assign: true,
                can_stop: true,
                active_turn: Some("answer".into()),
                state: Some(TurnState::Running),
                read_only: false,
                storage_warning: false,
                page: ChatPage {
                    records,
                    next_before: None,
                },
            }),
        }
    }

    #[test]
    fn bytes_per_answer() {
        let mut windows = Windows::default();
        let (mut before, mut after) = (0, 0);
        let mut since = None;
        for step in 1..=120 {
            let mut response = reply(step, 1);
            before += serde_json::to_vec(&response).unwrap().len();
            windows.encode(&mut response, since.as_deref());
            after += serde_json::to_vec(&response).unwrap().len();
            let ChatReply::Snapshot {
                cursor,
                delta,
                snapshot,
                ..
            } = response
            else {
                unreachable!()
            };
            if step > 1 {
                let patch = delta.unwrap();
                assert_eq!(patch.keep.len(), 49);
                assert_eq!(patch.prefix, Some((step + 48, step + 49)));
                assert!(
                    matches!(&snapshot.page.records[0].item, ChatItem::Assistant { text,.. } if text.len() == 128)
                );
            }
            since = cursor;
        }
        println!("15360 answer bytes, 120 replies: {before} -> {after}");
        assert!(after < before / 10);
    }

    #[test]
    fn a_shape_describes_the_rebuilt_text_not_the_suffix() {
        let mut windows = Windows::default();
        let mut first = reply(1, 1);
        windows.encode(&mut first, None);
        let ChatReply::Snapshot { cursor, .. } = first else {
            panic!()
        };
        let mut settled = reply(2, 1);
        let ChatReply::Snapshot { snapshot, .. } = &mut settled else {
            panic!()
        };
        let saved = ReplyShape {
            version: ReplyShape::VERSION,
            total: 1,
            steps: vec![],
            answer: Some(ReplyRange {
                start: 200,
                end: 256,
            }),
        };
        let last = &mut snapshot.page.records.last_mut().unwrap().item;
        if let ChatItem::Assistant { partial, shape, .. } = last {
            *partial = false;
            *shape = Some(saved.clone());
        }
        windows.encode(&mut settled, cursor.as_deref());
        let ChatReply::Snapshot {
            snapshot,
            delta: Some(delta),
            ..
        } = settled
        else {
            panic!()
        };
        assert_eq!(delta.prefix, Some((50, 51)));
        assert!(
            matches!(&snapshot.page.records[0].item, ChatItem::Assistant { text, shape, .. }
                if text.len() == 128 && shape.as_ref() == Some(&saved))
        );
    }

    #[test]
    fn devices_share_a_revision_but_restart_gap_and_switch_send_full_pages() {
        let mut windows = Windows::default();
        let mut initial = reply(1, 1);
        windows.encode(&mut initial, None);
        let ChatReply::Snapshot {
            cursor,
            delta: None,
            ..
        } = initial
        else {
            panic!()
        };
        for step in [2, 3, 3] {
            let mut response = reply(step, 1);
            windows.encode(&mut response, cursor.as_deref());
            assert!(matches!(
                response,
                ChatReply::Snapshot { delta: Some(_), .. }
            ));
        }
        for step in 4..=6 {
            windows.encode(&mut reply(step, 1), None);
        }
        let mut gap = reply(7, 1);
        windows.encode(&mut gap, cursor.as_deref());
        let ChatReply::Snapshot {
            cursor,
            delta: None,
            ..
        } = gap
        else {
            panic!()
        };
        let mut restart = reply(8, 1);
        Windows::default().encode(&mut restart, cursor.as_deref());
        assert!(matches!(restart, ChatReply::Snapshot { delta: None, .. }));
        let mut switched = reply(8, 2);
        windows.encode(&mut switched, cursor.as_deref());
        assert!(matches!(switched, ChatReply::Snapshot { delta: None, .. }));
    }
}

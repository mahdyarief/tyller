use super::*;

// Bound raw reads too, including superseded checkpoints. The next call
// rechecks access and lets a newer query cancel the rest of the scan.
impl Writer {
    pub(super) fn search(
        &self,
        query: &str,
        before: Option<u64>,
        chat: Option<&str>,
    ) -> Result<ChatReply, String> {
        let needle = query.trim().to_lowercase();
        let mut hits = Vec::new();
        let mut bytes = 0;
        for (count, (&seq, pos)) in self
            .index
            .positions
            .range(..before.unwrap_or(u64::MAX))
            .rev()
            .enumerate()
        {
            if count == 512 || bytes + pos.len > 2 * PAGE_BYTES || hits.len() == 20 {
                return Ok(ChatReply::Search {
                    hits,
                    before: Some(seq + 1),
                });
            }
            bytes += pos.len;
            let record = self.disk.read(*pos).map_err(|_| ERROR)?;
            if chat.is_some_and(|id| self.index.routes.destination(&record) != id) {
                continue;
            }
            let marked;
            let (who, text) = match &record.item {
                ChatItem::Closed(closure) => {
                    marked = closure.text();
                    ("Closed task", &marked)
                }
                ChatItem::User { text, images, .. } if !images.is_empty() => {
                    marked = format!(
                        "[{} images attached previously, reattach to inspect] {}",
                        images.len(),
                        text
                    );
                    ("You", &marked)
                }
                ChatItem::User { text, .. } => ("You", text),
                ChatItem::Assistant { batch, text, .. } => {
                    if let (Some(turn), Some(batch)) = (&record.turn, batch) {
                        if self.index.latest_answer.get(turn) != Some(batch) {
                            continue;
                        }
                    }
                    marked = delivery_policy::plain(text).to_owned();
                    ("Coordinator", &marked)
                }
                ChatItem::Worker { summary, .. } => ("Worker", summary),
                _ => continue,
            };
            if let Some(snippet) = snippet(text, &needle) {
                hits.push(ChatHit {
                    seq,
                    timestamp_ms: record.timestamp_ms,
                    who: who.into(),
                    snippet,
                });
            }
        }
        Ok(ChatReply::Search { hits, before: None })
    }
}

fn snippet(text: &str, needle: &str) -> Option<String> {
    let folded = text.to_lowercase();
    let hit = folded.find(needle)?;
    let offset = folded[..hit].chars().count().saturating_sub(40);
    let mut chars = text.chars().skip(offset);
    let mut result: String = chars.by_ref().take(160).collect();
    if offset > 0 {
        result.insert(0, '…');
    }
    if chars.next().is_some() {
        result.push('…');
    }
    Some(result)
}

#[test]
fn unicode_context() {
    assert_eq!(
        snippet("🌴 Sudah SELESAI", "selesai").unwrap(),
        "🌴 Sudah SELESAI"
    );
    assert!(snippet(&format!("{}café", "🌴".repeat(300)), "café")
        .unwrap()
        .ends_with("café"));
}

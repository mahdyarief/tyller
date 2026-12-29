use super::*;

// Give messages first claim on the remaining bytes. Restore chronological order
// after adding any secondary excerpts that still fit.
pub(super) fn recent(out: &mut String, page: &ChatPage, floor: u64) {
    let mut left = CONTEXT_BYTES.saturating_sub(out.len() + 128);
    let mut cut = page
        .next_before
        .is_some_and(|n| n > floor.saturating_add(1));
    let mut rows = Vec::new();
    for messages in [true, false] {
        for r in page.records.iter().rev().take_while(|r| r.seq > floor) {
            let marked;
            let (role, text) = match &r.item {
                ChatItem::User { text, images, .. } if messages && !images.is_empty() => {
                    marked = format!(
                        "[{} images attached previously, reattach to inspect] {text}",
                        images.len()
                    );
                    ("User", &marked)
                }
                ChatItem::User { text, .. } if messages => ("User", text),
                ChatItem::Assistant { text, partial, .. } if messages => (
                    if *partial {
                        "Partial answer"
                    } else {
                        "Assistant"
                    },
                    text,
                ),
                ChatItem::Worker { summary, .. } if !messages && r.turn.is_some() => {
                    ("Worker report", summary)
                }
                ChatItem::MindMap { title, .. } if !messages => ("Created mind map", title),
                ChatItem::Tool { summary, .. } if !messages => ("Tool result", summary),
                _ => continue,
            };
            if left < 80 {
                cut |= messages;
                break;
            }
            let mut row = String::new();
            section(
                &mut row,
                role,
                text,
                left.min(if messages { 8 * 1024 } else { 2200 }),
            );
            cut |= messages && row.ends_with(CUT);
            left -= row.len();
            rows.push((r.seq, row));
        }
    }
    rows.sort_unstable_by_key(|r| r.0);
    out.push_str("\nRecent turns");
    if cut {
        out.push_str(CUT);
    }
    for (_, row) in rows {
        out.push_str(&row);
    }
}

pub(in super::super) const HINT: &str = "\nUse history_read to find earlier messages omitted here.";

pub(in super::super) fn history_hint(text: &mut String) {
    if text.contains(&format!("\nRecent turns{CUT}")) {
        text.push_str(HINT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(seq: u64, item: ChatItem) -> ChatRecord {
        ChatRecord {
            version: 1,
            seq,
            timestamp_ms: 0,
            revision: seq,
            turn: Some("turn".into()),
            request: None,
            source: "host".into(),
            engine: ChatEngine::Codex,
            model: None,
            item,
        }
    }

    #[test]
    fn messages_take_priority_over_later_tools_and_stale_reports() {
        let mut page = ChatPage {
            records: Vec::new(),
            next_before: None,
        };
        for i in 1..=20 {
            page.records.push(record(
                i,
                ChatItem::User {
                    text: format!("decision {i} {} end {i}", "a".repeat(4000)),
                    images: vec![],
                    fingerprint: String::new(),
                },
            ));
        }
        for i in 21..=50 {
            let item = if i % 2 == 0 {
                ChatItem::Tool {
                    name: "test".into(),
                    summary: "z".repeat(4096),
                    allowed: true,
                }
            } else {
                ChatItem::Worker {
                    run: "old".into(),
                    task: None,
                    summary: "w".repeat(4096),
                }
            };
            page.records.push(record(i, item));
        }
        let mut text = String::new();
        recent(&mut text, &page, 0);
        history_hint(&mut text);
        assert!(text.len() > 80_000 && text.len() <= CONTEXT_BYTES);
        assert!(text.contains("end 1\"") && text.contains("end 20\""));
        assert_eq!(text.matches("\nUser:").count(), 20);
        assert!(!text.contains(HINT));
    }

    #[test]
    fn unicode_clipping_leaves_room_for_one_hint_and_preserves_order() {
        let records = (1..=30)
            .map(|i| {
                record(
                    i,
                    ChatItem::Assistant {
                        batch: None,
                        partial: false,
                        truncated: false,
                        text: format!("item {i}: {}", "😀".repeat(4000)),
                        shape: None,
                    },
                )
            })
            .collect();
        let page = ChatPage {
            records,
            next_before: None,
        };
        let mut text = String::new();
        recent(&mut text, &page, 0);
        history_hint(&mut text);
        assert!(text.len() > 95 * 1024 && text.len() <= CONTEXT_BYTES);
        assert_eq!(text.matches(HINT).count(), 1);
        assert!(text.find("item 29:").unwrap() < text.find("item 30:").unwrap());
        assert!(!text.contains("item 1:"));
        assert!(text
            .lines()
            .filter(|l| l.starts_with("Assistant:"))
            .all(|l| l.len() <= 8192 && l.ends_with(CUT)));
    }
}

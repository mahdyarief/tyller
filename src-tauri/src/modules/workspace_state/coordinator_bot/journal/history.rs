//! Private Coordinator projection. Never pass the unfiltered UI search through.
use super::*;
use serde_json::{json, Value};

const INVALID: &str = "invalid history request";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    query: Option<String>,
    before: Option<u64>,
    seq: Option<u64>,
    offset: Option<usize>,
    #[serde(default)]
    closed: bool,
}

/// Where the first of the words stands, when all of them are there.
fn found(text: &str, words: &str) -> Option<usize> {
    let text = text.to_lowercase();
    let places: Option<Vec<_>> = words.split_whitespace().map(|w| text.find(w)).collect();
    text.find(words).or(places?.into_iter().min())
}

pub(in super::super) fn read(
    workspace: &Path,
    space: &SpaceKey,
    (floor, forgotten): (u64, u64),
    before: u64,
    visible: impl Fn(&str, &ChatRecord) -> bool,
    args: Value,
) -> Result<Value, String> {
    let req: Request = serde_json::from_value(args).map_err(|_| INVALID)?;
    if req
        .query
        .as_ref()
        .is_some_and(|q| q.len() > 256 || q.trim().is_empty())
        || req.before == Some(0)
        || req.seq == Some(0)
        || (req.seq.is_some() && (req.query.is_some() || req.before.is_some()))
        || (req.seq.is_none() && req.offset.is_some())
    {
        return Err(INVALID.into());
    }
    let query = req.query.map(|q| q.trim().to_lowercase());
    let mut hits = Vec::new();
    let mut cursor = None;
    let mut bytes = 0;
    let recall = space.recall(workspace)?;
    let handle = connect(workspace, space)?;
    let w = handle.lock()?;
    if w.read_only {
        return Err(ERROR.into());
    }
    // A closed task is a record of work that task_list shows to every agent, so it
    // outlives a conversation. What the owner said stays behind the floor.
    let floor = if req.closed { 0 } else { floor };
    let start = floor.saturating_add(1).max(req.seq.unwrap_or(0));
    let end = before
        .min(req.before.unwrap_or(u64::MAX))
        .min(req.seq.unwrap_or(u64::MAX).saturating_add(1));
    let mut places: Vec<_> = if req.closed {
        let seqs = w.index.closed.values().map(|(_, seq)| *seq);
        seqs.filter(|seq| (start..end).contains(seq)).collect()
    } else {
        let range = w.index.positions.range(start.min(end)..end);
        range.map(|(seq, _)| *seq).collect()
    };
    places.sort_unstable();
    for (count, &seq) in places.iter().rev().enumerate() {
        let pos = w.index.positions.get(&seq).ok_or(ERROR)?;
        if count == 512 || bytes + pos.len > PAGE_BYTES * 2 || hits.len() == 5 {
            cursor = Some(seq + 1);
            break;
        }
        bytes += pos.len;
        let record = w.disk.read(*pos).map_err(|_| ERROR)?;
        let turn = record.turn.as_deref().unwrap_or_default();
        if !matches!(record.item, ChatItem::Closed(_))
            && (turn.is_empty() || !visible(turn, &record))
        {
            continue;
        }
        let (role, text) = match record.item {
            ChatItem::Closed(mut closure) => {
                if seq <= forgotten {
                    closure.decision = None;
                }
                ("closed task", closure.text())
            }
            ChatItem::User { text, .. } => ("user", text),
            ChatItem::Assistant {
                batch,
                text,
                partial,
                ..
            } => {
                if batch.is_some() && batch.as_ref() != w.index.latest_answer.get(turn) {
                    continue;
                }
                (
                    if partial {
                        "partial answer"
                    } else {
                        "assistant"
                    },
                    text,
                )
            }
            _ => continue,
        };
        let text = recall.redact(&text);
        let mut offset = req.offset.unwrap_or(0);
        if let Some(needle) = &query {
            let Some(found) = found(&text, needle) else {
                continue;
            };
            // Lowercasing can change UTF-8 byte length. Map back into the original.
            let mut remaining = found;
            offset = text
                .char_indices()
                .find_map(|(i, c)| {
                    let len = c.to_lowercase().map(char::len_utf8).sum::<usize>();
                    if remaining < len {
                        return Some(i);
                    }
                    remaining -= len;
                    None
                })
                .unwrap_or(0)
                .saturating_sub(160);
            offset = text.floor_char_boundary(offset);
        }
        if !text.is_char_boundary(offset) {
            return Err(INVALID.into());
        }
        // Bound encoded bytes too, including control characters and quotes.
        let budget = if req.seq.is_some() { 7800 } else { 1450 };
        let mut stop = text.floor_char_boundary(offset.saturating_add(budget).min(text.len()));
        loop {
            let excerpt = &text[offset..stop];
            if serde_json::to_string(excerpt).map_err(|_| ERROR)?.len() <= budget + 2 {
                hits.push(
                    json!({"seq":seq, "role":role, "text":excerpt, "offset":offset,
                    "nextOffset":(stop < text.len()).then_some(stop)}),
                );
                break;
            }
            stop = text.floor_char_boundary(offset + (stop - offset) / 2);
        }
    }
    Ok(json!({"messages": hits, "before": cursor}))
}

use super::*;

pub(super) fn split(mut r: ChatRecord) -> Result<Vec<ChatRecord>, String> {
    let text = match &mut r.item {
        ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => std::mem::take(text),
        _ => return Ok(vec![r]),
    };
    r.seq = u64::MAX;
    r.revision = u64::MAX;
    let overhead = disk::encode(&r).map_err(|_| ERROR)?.len();
    if overhead + 6 > RECORD_BYTES {
        return Err("record_too_large".into());
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let mut used = overhead;
    for (at, ch) in text.char_indices() {
        let cost = match ch {
            '"' | '\\' | '\n' | '\r' | '\t' | '\x08' | '\x0c' => 2,
            '\0'..='\x1f' => 6,
            _ => ch.len_utf8(),
        };
        if used + cost > RECORD_BYTES {
            parts.push(chunk(r.clone(), &text[start..at]));
            if let ChatItem::User { images, .. } = &mut r.item {
                images.clear();
            }
            start = at;
            used = overhead;
        }
        used += cost;
    }
    // Offsets into one whole answer mean nothing in its pieces.
    if let ChatItem::Assistant {
        text: whole, shape, ..
    } = &mut r.item
    {
        if !parts.is_empty() && shape.take().is_some() {
            *whole = text;
            return split(r);
        }
    }
    parts.push(chunk(r, &text[start..]));
    Ok(parts)
}
fn chunk(mut r: ChatRecord, s: &str) -> ChatRecord {
    match &mut r.item {
        ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => s.clone_into(text),
        _ => unreachable!(),
    }
    r
}

//! A long task list as agents read it.

use serde_json::{json, Value};

/// What one answer to an agent holds: a control message without its envelope.
const PAGE_BYTES: usize = tyller_control_protocol::MAX_MESSAGE_BYTES - 8 * 1024;

/// The list as it is when it fits one answer. A longer one is refused, so that
/// nobody takes a part for the whole, and read in pages by task number.
pub(in super::super::super) fn page(mut list: Value, args: &Value) -> Result<Value, String> {
    let after = args["after"].as_u64();
    if after.is_none() && list.to_string().len() <= PAGE_BYTES {
        return Ok(list);
    }
    let Some(after) = after else {
        return Err("list_too_large:Pass after 0, then nextAfter of each answer as after until an answer has none.".into());
    };
    let id = |row: &Value| row["id"].as_u64().unwrap_or(0);
    let mut rows = std::mem::take(list["tasks"].as_array_mut().ok_or("unavailable")?);
    rows.retain(|row| id(row) > after);
    rows.sort_by_key(id);
    let mut size = 0;
    let fit = rows
        .iter()
        .take_while(|row| {
            size += row.to_string().len() + 1;
            size <= PAGE_BYTES
        })
        .count()
        .max(1);
    if fit < rows.len() {
        rows.truncate(fit);
        list["nextAfter"] = json!(rows.last().map(id));
    }
    list["tasks"] = Value::Array(rows);
    Ok(list)
}

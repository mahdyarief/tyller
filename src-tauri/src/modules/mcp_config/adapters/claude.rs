use super::*;

pub(super) const READERS: &[&str] = &["claude", "commandcode", "openclaude"];

pub(super) fn validate(entry: &Value) -> Result<(), String> {
    if entry.get("transport").is_some()
        || entry
            .get("type")
            .is_some_and(|kind| kind != "sse" || entry.get("url").is_none())
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(())
}

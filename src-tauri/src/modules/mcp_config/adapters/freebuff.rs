use super::*;

pub(super) fn validate(entry: &Value) -> Result<(), String> {
    let remote = entry.get("url").is_some();
    if entry
        .get("type")
        .is_some_and(|kind| !remote || kind != "sse")
    {
        return Err(UNSUPPORTED.into());
    }
    if let Some(params) = entry.get("params") {
        if !remote
            || params
                .as_object()
                .is_none_or(|map| map.values().any(|v| !v.is_string()))
        {
            return Err(UNSUPPORTED.into());
        }
    }
    Ok(())
}

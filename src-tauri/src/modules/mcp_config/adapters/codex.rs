use super::*;

pub(super) fn normalize(entry: &mut Fields) -> Result<(), String> {
    rename(entry, "http_headers", "headers")
}

pub(super) fn encode(entry: &mut Fields) -> Result<(), String> {
    rename(entry, "headers", "http_headers")?;
    Ok(())
}

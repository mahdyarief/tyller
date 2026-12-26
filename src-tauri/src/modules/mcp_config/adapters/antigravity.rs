use super::*;

pub(super) fn normalize(entry: &mut Fields) -> Result<(), String> {
    rename(entry, "serverUrl", "url")
}

pub(super) fn encode(entry: &mut Fields) -> Result<(), String> {
    rename(entry, "url", "serverUrl")?;
    Ok(())
}

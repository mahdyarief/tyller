use super::*;

pub(super) fn normalize(entry: &mut Fields) -> Result<(), String> {
    if entry.contains_key("env") || entry.contains_key("args") {
        return Err(UNSUPPORTED.into());
    }
    rename(entry, "environment", "env")?;
    if let Some(command) = entry.remove("command") {
        let Value::Array(words) = command else {
            return Err(UNSUPPORTED.into());
        };
        let mut words = words.into_iter();
        let command = words.next().ok_or(UNSUPPORTED)?;
        entry.insert("command".into(), command);
        entry.insert("args".into(), Value::Array(words.collect()));
    }
    Ok(())
}

pub(super) fn encode(entry: &mut Fields) -> Result<(), String> {
    rename(entry, "env", "environment")?;
    if let Some(command) = entry.remove("command") {
        let mut words = vec![command];
        if let Some(Value::Array(args)) = entry.remove("args") {
            words.extend(args);
        }
        entry.insert("command".into(), Value::Array(words));
    }
    Ok(())
}

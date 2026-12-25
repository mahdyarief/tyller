use super::*;

fn is_secret_map_key(key: &str) -> bool {
    SECRET_MAPS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(key))
}

fn is_secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "credential",
    ]
    .iter()
    .any(|needle| lowered.contains(needle))
}

pub(super) fn mask_servers(servers: &Map<String, Value>) -> Map<String, Value> {
    servers
        .iter()
        .map(|(name, entry)| (name.clone(), mask_value(entry)))
        .collect()
}

fn mask_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| {
                    let masked = if is_secret_map_key(key) || is_secret_key(key) {
                        mask_leaf(item)
                    } else {
                        mask_value(item)
                    };
                    (key.clone(), masked)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(mask_value).collect()),
        other => other.clone(),
    }
}

fn mask_leaf(value: &Value) -> Value {
    match value {
        Value::String(_) => Value::String(MASK.to_string()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), mask_leaf(item)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(mask_leaf).collect()),
        other => other.clone(),
    }
}

pub(super) fn validate_servers<'a>(
    servers: &'a Value,
    context: &str,
) -> Result<&'a Map<String, Value>, String> {
    let map = servers
        .as_object()
        .ok_or_else(|| format!("{context} must be a JSON object"))?;
    for (name, entry) in map {
        if name.trim().is_empty() {
            return Err("server names must not be empty".to_string());
        }
        let obj = entry
            .as_object()
            .ok_or_else(|| format!("mcpServers.{name} must be a JSON object"))?;
        for key in ["command", "url"] {
            if let Some(value) = obj.get(key) {
                if !value.is_null() {
                    let text = value.as_str().ok_or_else(|| {
                        format!("mcpServers.{name}.{key} must be a non-empty string")
                    })?;
                    if text.trim().is_empty() {
                        return Err(format!(
                            "mcpServers.{name}.{key} must be a non-empty string"
                        ));
                    }
                }
            }
        }
        for key in ["type", "cwd"] {
            if let Some(value) = obj.get(key) {
                if !value.is_null() && !value.is_string() {
                    return Err(format!("mcpServers.{name}.{key} must be a string"));
                }
            }
        }
        if let Some(args) = obj.get("args") {
            if !args.is_null() {
                let list = args
                    .as_array()
                    .ok_or_else(|| format!("mcpServers.{name}.args must be an array of strings"))?;
                if list.iter().any(|item| !item.is_string()) {
                    return Err(format!(
                        "mcpServers.{name}.args must be an array of strings"
                    ));
                }
            }
        }
        for (key, value) in obj {
            if is_secret_map_key(key) && !value.is_null() {
                let map = value.as_object().ok_or_else(|| {
                    format!("mcpServers.{name}.{key} must be an object of strings")
                })?;
                if map.values().any(|item| !item.is_string()) {
                    return Err(format!("mcpServers.{name}.{key} values must be strings"));
                }
            }
        }
    }
    Ok(map)
}

/// Keeps top-level keys the UI never sees, drops server keys missing from the
/// submitted entry, and restores masked secrets from the stored entry instead
/// of writing the placeholder.
pub(super) fn merge_object(
    existing: Option<&Map<String, Value>>,
    submitted: &Value,
    name: &str,
) -> Result<Value, String> {
    let submitted = submitted
        .as_object()
        .ok_or_else(|| format!("mcpServers.{name} must be a JSON object"))?;
    let mut out = Map::new();
    for (key, value) in submitted {
        let secret = is_secret_map_key(key) || is_secret_key(key);
        let label = format!("mcpServers.{name}.{key}");
        let resolved = merge_value(
            existing.and_then(|map| map.get(key)),
            value,
            secret,
            &label,
        )?;
        out.insert(key.clone(), resolved);
    }
    Ok(Value::Object(out))
}

fn merge_value(
    existing: Option<&Value>,
    submitted: &Value,
    secret: bool,
    label: &str,
) -> Result<Value, String> {
    match submitted {
        Value::String(text) => {
            if secret && text == MASK {
                let stored = existing
                    .and_then(Value::as_str)
                    .filter(|stored| *stored != MASK)
                    .ok_or_else(|| format!("{label} is masked but has no stored value"))?;
                Ok(Value::String(stored.to_string()))
            } else {
                Ok(submitted.clone())
            }
        }
        Value::Object(map) => {
            let existing_map = existing.and_then(Value::as_object);
            let mut out = Map::new();
            for (key, value) in map {
                let child_secret = secret || is_secret_map_key(key) || is_secret_key(key);
                let child_label = format!("{label}.{key}");
                out.insert(
                    key.clone(),
                    merge_value(
                        existing_map.and_then(|map| map.get(key)),
                        value,
                        child_secret,
                        &child_label,
                    )?,
                );
            }
            Ok(Value::Object(out))
        }
        Value::Array(items) => {
            let existing_items = existing.and_then(Value::as_array);
            let aligned = existing_items.is_some_and(|stored| stored.len() == items.len());
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let stored = if aligned {
                    existing_items.and_then(|stored| stored.get(index))
                } else {
                    None
                };
                let item_label = format!("{label}[{index}]");
                out.push(merge_value(stored, item, secret, &item_label)?);
            }
            Ok(Value::Array(out))
        }
        other => Ok(other.clone()),
    }
}

fn contains_mask(value: &Value) -> bool {
    match value {
        Value::String(text) => text == MASK,
        Value::Object(map) => map.values().any(contains_mask),
        Value::Array(items) => items.iter().any(contains_mask),
        _ => false,
    }
}

fn args_list(entry: &Map<String, Value>) -> Vec<&Value> {
    entry
        .get("args")
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default()
}

pub(super) fn ensure_address_not_swapped(
    name: &str,
    submitted: &Value,
    existing_servers: &Map<String, Value>,
) -> Result<(), String> {
    if !contains_mask(submitted) {
        return Ok(());
    }
    let Some(stored) = existing_servers.get(name).and_then(Value::as_object) else {
        return Ok(());
    };
    let Some(submitted_entry) = submitted.as_object() else {
        return Ok(());
    };
    let swapped = |moved: bool| {
        moved.then(|| {
            format!("server {name} now has another server's address; enter its secrets again")
        })
    };
    if let Some(url) = submitted_entry.get("url").and_then(Value::as_str) {
        if stored.get("url").and_then(Value::as_str) != Some(url) {
            let moved = existing_servers.iter().any(|(other_name, other)| {
                other_name != name
                    && other
                        .as_object()
                        .and_then(|other| other.get("url"))
                        .and_then(Value::as_str)
                        == Some(url)
            });
            if let Some(err) = swapped(moved) {
                return Err(err);
            }
        }
    }
    if let Some(command) = submitted_entry.get("command").and_then(Value::as_str) {
        let submitted_args = args_list(submitted_entry);
        let submitted_pair = (Some(command), submitted_args);
        let stored_pair = (
            stored.get("command").and_then(Value::as_str),
            args_list(stored),
        );
        if stored_pair != submitted_pair {
            let moved = existing_servers.iter().any(|(other_name, other)| {
                other_name != name
                    && other.as_object().is_some_and(|other| {
                        (
                            other.get("command").and_then(Value::as_str),
                            args_list(other),
                        ) == submitted_pair
                    })
            });
            if let Some(err) = swapped(moved) {
                return Err(err);
            }
        }
    }
    Ok(())
}

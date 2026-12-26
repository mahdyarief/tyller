use super::*;

pub(super) fn validate_servers(servers: &Value) -> Result<&Map<String, Value>, String> {
    let map = servers.as_object().ok_or("Expected a server map")?;
    for (name, entry) in map {
        if name.trim().is_empty() {
            return Err("Invalid tool name".into());
        }
        let object = entry.as_object().ok_or("Expected a server object")?;
        for key in ["command", "url", "type", "cwd"] {
            if let Some(value) = object.get(key).filter(|v| !v.is_null()) {
                if value.as_str().is_none_or(|s| s.trim().is_empty()) {
                    return Err("Invalid tool field".into());
                }
            }
        }
        if let Some(args) = object.get("args").filter(|v| !v.is_null()) {
            if args
                .as_array()
                .is_none_or(|a| a.iter().any(|v| !v.is_string()))
            {
                return Err("Expected an array of strings".into());
            }
        }
        for (key, value) in object {
            if SECRET_MAPS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(key))
                && !value.is_null()
                && value
                    .as_object()
                    .is_none_or(|map| map.values().any(|v| !v.is_string()))
            {
                return Err("Expected a map of strings".into());
            }
        }
    }
    Ok(map)
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Edit {
    pub source: Option<Reference>,
    pub replace_variant: Option<Reference>,
    #[serde(default)]
    fields: std::collections::BTreeMap<String, Operation>,
    #[serde(default)]
    keep_authorization: bool,
}
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reference {
    pub agent: String,
    pub name: String,
    pub revision: String,
}
#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Operation {
    Keep,
    Replace { value: Value },
    Clear,
}

impl Edit {
    pub(super) fn reference(&self) -> Result<Option<&Reference>, String> {
        if self.replace_variant.is_some()
            && (self.source.is_some() || !self.fields.is_empty() || self.keep_authorization)
        {
            return Err("Choose a single variant replacement.".into());
        }
        Ok(self.replace_variant.as_ref().or(self.source.as_ref()))
    }

    pub(super) fn apply(&self, base: Option<&Value>) -> Result<Value, String> {
        let mut next = base.and_then(Value::as_object).cloned().unwrap_or_default();
        if base.is_none() && self.fields.is_empty() {
            return Err("Missing tool fields".into());
        }
        for (field, op) in &self.fields {
            if !matches!(
                field.as_str(),
                "command" | "args" | "env" | "url" | "headers" | "cwd"
            ) {
                return Err("Unknown tool field".into());
            }
            match op {
                Operation::Keep if next.contains_key(field) => {}
                Operation::Keep => return Err("Cannot keep a missing field".into()),
                Operation::Clear => {
                    next.remove(field);
                }
                Operation::Replace { value } if !value.is_null() => {
                    next.insert(field.clone(), value.clone());
                }
                Operation::Replace { .. } => return Err("Use clear to remove a field".into()),
            }
        }
        if let Some(old) = base {
            if old.get("url") != next.get("url")
                && !self.keep_authorization
                && !matches!(self.fields.get("headers"), Some(Operation::Replace { .. }))
            {
                let host = |v: &Value| {
                    reqwest::Url::parse(v.as_str()?)
                        .ok()?
                        .host_str()
                        .map(String::from)
                };
                let before = host(&old["url"]);
                if before.is_none() || before != host(&next["url"]) {
                    for key in ["headers", "httpHeaders", "http_headers", "env_http_headers"] {
                        if let Some(map) = next.get_mut(key).and_then(Value::as_object_mut) {
                            map.retain(|k, _| !k.eq_ignore_ascii_case("authorization"));
                        }
                    }
                }
            }
        }
        let result = Value::Object(next);
        validate_servers(&json!({"entry":result}))?;
        if result.get("url").is_some() == result.get("command").is_some() {
            return Err("Choose one command or URL".into());
        }
        if matches!(self.fields.get("url"), Some(Operation::Replace { .. }))
            && projection::origin(&result["url"]).is_none()
        {
            return Err("Invalid endpoint".into());
        }
        Ok(result)
    }
}

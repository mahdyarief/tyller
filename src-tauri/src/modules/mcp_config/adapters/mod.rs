mod antigravity;
mod claude;
mod codex;
mod freebuff;
mod kilo;
mod opencode;
#[cfg(test)]
mod tests;

use super::*;

type Fields = Map<String, Value>;
const UNSUPPORTED: &str = "Unsupported MCP entry. Check this file in the agent's terminal.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Agent {
    Claude,
    Codex,
    Antigravity,
    Freebuff,
    Opencode,
    Kilo,
}

fn exists(root: &Path, file: &str) -> bool {
    !matches!(root.join(file).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn rename(entry: &mut Fields, from: &str, to: &str) -> Result<(), String> {
    if let Some(value) = entry.remove(from) {
        if entry.insert(to.into(), value).is_some() {
            return Err(UNSUPPORTED.into());
        }
    }
    Ok(())
}

pub(super) fn is_home(root: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|home| {
        if home == root {
            return true;
        }
        // Unix callers already checked the physical project path.
        #[cfg(windows)]
        let Ok(root) = root.canonicalize() else {
            return false;
        };
        home.canonicalize().is_ok_and(|h| h == root)
    })
}

impl Agent {
    pub(super) const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Antigravity,
        Self::Freebuff,
        Self::Opencode,
        Self::Kilo,
    ];

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Freebuff => "freebuff",
            Self::Opencode => "opencode",
            Self::Kilo => "kilo",
        }
    }

    pub(super) fn file(self, root: &Path) -> &'static str {
        match self {
            Self::Claude => ".mcp.json",
            Self::Codex => ".codex/config.toml",
            Self::Antigravity => ".agents/mcp_config.json",
            Self::Freebuff => ".agents/mcp.json",
            Self::Opencode if exists(root, "opencode.jsonc") => "opencode.jsonc",
            Self::Opencode => "opencode.json",
            Self::Kilo => kilo::file(root),
        }
    }

    pub(super) fn global(self, home: bool) -> bool {
        home && matches!(self, Self::Codex | Self::Freebuff)
    }

    pub(super) fn require_confirmation(self, home: bool, allow_global: bool) -> Result<(), String> {
        if self.global(home) && !allow_global {
            return Err("Confirm the global configuration change before saving.".into());
        }
        Ok(())
    }

    pub(super) fn metadata(self, file: &str, home: bool) -> Value {
        let single = [self.id()];
        let readers = match self {
            Self::Claude => claude::READERS,
            _ => &single,
        };
        let (syntax, auth, disabled) = match self {
            Self::Claude => ("json", &["${VAR}"][..], None),
            Self::Codex => (
                "toml",
                &["bearer_token_env_var", "env_http_headers"][..],
                Some("enabled"),
            ),
            Self::Antigravity => ("jsonc", &[][..], None),
            Self::Freebuff => ("json", &["$VAR"][..], None),
            Self::Opencode => ("jsonc", &["{env:VAR}"][..], Some("disabled")),
            Self::Kilo => ("jsonc", &["{env:VAR}"][..], Some("enabled")),
        };
        let transports = if matches!(self, Self::Claude | Self::Freebuff) {
            &["stdio", "http", "sse"][..]
        } else {
            &["stdio", "http"][..]
        };
        json!({
            "agent": self.id(), "file": file, "readers": readers,
            "scope": if self.global(home) {"global"} else {"project"},
            "capabilities": {"syntax": syntax, "transports": transports, "authReferences": auth, "disabledField": disabled}
        })
    }

    pub(super) fn servers_at(self) -> &'static [&'static str] {
        match self {
            Self::Codex => &["mcp_servers"],
            Self::Opencode => &["mcp", "servers"],
            Self::Kilo => &["mcp"],
            _ => &["mcpServers"],
        }
    }

    pub(super) fn parse(self, file: &str, bytes: Option<&[u8]>) -> Result<Doc, String> {
        let text = match bytes {
            Some(bytes) => {
                std::str::from_utf8(bytes).map_err(|_| format!("{file} cannot be read"))?
            }
            None if self == Self::Codex => "",
            None => "{}\n",
        };
        match self {
            Self::Codex => Doc::toml(text),
            Self::Claude | Self::Freebuff => Doc::json(text, false),
            _ => Doc::json(text, true),
        }
        .map_err(|_| format!("{file} cannot be read"))
    }

    pub(super) fn stored(self, doc: &Doc) -> Result<Fields, String> {
        let mut map = doc.value().map_err(|_| "Invalid configuration")?;
        for key in self.servers_at() {
            map = match map.remove(*key) {
                None if self == Self::Opencode && *key == "servers" && !map.is_empty() => {
                    return Err(UNSUPPORTED.into())
                }
                None => return Ok(Fields::new()),
                Some(Value::Object(inner)) => inner,
                Some(_) => return Err("Invalid server map".into()),
            };
        }
        Ok(map)
    }

    fn kind(self, entry: &Fields) -> Option<&'static str> {
        let local = entry.contains_key("command");
        match self {
            Self::Claude | Self::Freebuff => Some(if local { "stdio" } else { "http" }),
            Self::Opencode | Self::Kilo => Some(if local { "local" } else { "remote" }),
            _ => None,
        }
    }

    pub(super) fn normalize(self, value: &Value) -> Result<Value, String> {
        let mut entry = value.as_object().ok_or(UNSUPPORTED)?.clone();
        match self {
            Self::Codex => codex::normalize(&mut entry)?,
            Self::Antigravity => antigravity::normalize(&mut entry)?,
            Self::Opencode => opencode::normalize(&mut entry)?,
            Self::Kilo => kilo::normalize(&mut entry)?,
            Self::Claude | Self::Freebuff => {}
        }
        if matches!(self, Self::Kilo | Self::Opencode)
            && !entry.contains_key("type")
            && !(self == Self::Opencode && entry.get("disabled") == Some(&json!(true)))
        {
            return Err(UNSUPPORTED.into());
        }
        if entry.get("type").and_then(Value::as_str) == self.kind(&entry) {
            entry.remove("type");
        }
        for key in ["args", "env", "headers"] {
            if entry.get(key).is_some_and(|v| {
                v.as_array().is_some_and(Vec::is_empty)
                    || v.as_object().is_some_and(Fields::is_empty)
            }) {
                entry.remove(key);
            }
        }
        let value = Value::Object(entry);
        self.validate(&value)?;
        Ok(value)
    }

    pub(super) fn validate(self, value: &Value) -> Result<(), String> {
        let entry = value.as_object().ok_or(UNSUPPORTED)?;
        let local = entry.contains_key("command");
        if local == entry.contains_key("url")
            || local && entry.contains_key("headers")
            || self != Self::Claude
                && !local
                && ["command", "args", "env", "cwd"]
                    .iter()
                    .any(|k| entry.contains_key(*k))
            || ["args", "env", "headers", "url", "command", "type", "cwd"]
                .iter()
                .any(|k| entry.get(*k).is_some_and(Value::is_null))
            || ["disabled", "enabled"]
                .iter()
                .any(|k| entry.get(*k).is_some_and(|v| !v.is_boolean()))
        {
            return Err(UNSUPPORTED.into());
        }
        match self {
            Self::Claude => claude::validate(value)?,
            Self::Freebuff => freebuff::validate(value)?,
            _ if entry.contains_key("type") => return Err(UNSUPPORTED.into()),
            _ => {}
        }
        Ok(())
    }

    pub(super) fn prepare_copy(self, value: &mut Value) -> Result<(), String> {
        let fields = value.as_object_mut().ok_or(UNSUPPORTED)?;
        fields.retain(|key, value| {
            !(key == "enabled" && value == true || key == "disabled" && value == false)
        });
        if fields.get("type") == Some(&json!("sse"))
            && !matches!(self, Self::Claude | Self::Freebuff)
        {
            return Err("This agent does not support SSE.".into());
        }
        for key in fields.keys() {
            match key.as_str() {
                "command" | "args" | "env" | "url" | "headers" | "type" => {}
                "cwd" if self == Self::Codex => {}
                _ => {
                    return Err(
                        "This tool has agent-specific options. Configure it in the terminal."
                            .into(),
                    )
                }
            }
        }
        Ok(())
    }

    pub(super) fn replace_variant(
        self,
        mut source: Value,
        destination: &Value,
    ) -> Result<Value, String> {
        let fields = source.as_object_mut().ok_or(UNSUPPORTED)?;
        fields.remove("enabled");
        fields.remove("disabled");
        fields.remove("timeout");
        fields.remove("startup_timeout_sec");
        fields.remove("tool_timeout_sec");
        self.prepare_copy(&mut source)?;
        let fields = source.as_object_mut().ok_or(UNSUPPORTED)?;
        let destination = destination.as_object().ok_or(UNSUPPORTED)?;
        for (key, value) in destination {
            match key.as_str() {
                "command" | "args" | "url" | "type" | "env" | "headers" | "cwd" => {}
                "params"
                | "bearer_token_env_var"
                | "env_http_headers"
                | "httpHeaders"
                | "http_headers"
                | "environment" => return Err(
                    "This agent uses private authentication options. Configure it in the terminal."
                        .into(),
                ),
                _ => {
                    fields.insert(key.clone(), value.clone());
                }
            }
        }
        self.validate(&source)
            .map_err(|_| "This agent cannot use the source transport with its current options.")?;
        Ok(source)
    }

    pub(super) fn encode(self, value: &Value, stored: Option<&Value>) -> Result<Value, String> {
        self.validate(value)?;
        let mut entry = value.as_object().ok_or(UNSUPPORTED)?.clone();
        if let Some(old) = stored {
            for key in ["args", "env", "headers"] {
                if let Some(empty) = old.get(key).filter(|v| {
                    v.as_array().is_some_and(Vec::is_empty)
                        || v.as_object().is_some_and(Fields::is_empty)
                }) {
                    entry.entry(key).or_insert_with(|| empty.clone());
                }
            }
        }
        if let Some(kind) = self.kind(&entry) {
            if kind != "stdio" || stored.is_some_and(|v| v.get("type").is_some()) {
                entry.entry("type").or_insert(json!(kind));
            }
        }
        match self {
            Self::Codex => codex::encode(&mut entry)?,
            Self::Antigravity => antigravity::encode(&mut entry)?,
            Self::Opencode => opencode::encode(&mut entry)?,
            Self::Kilo => kilo::encode(&mut entry)?,
            Self::Claude | Self::Freebuff => {}
        }
        Ok(Value::Object(entry))
    }
}

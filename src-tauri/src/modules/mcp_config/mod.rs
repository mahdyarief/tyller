//! The tools (MCP servers) of a project, in each agent's own project file:
//! reads a masked view and saves validated edits atomically, keeping secrets,
//! foreign keys, comments and backups.

mod text;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use text::Doc;

const MAX_BYTES: usize = 128 * 1024;
const MASK: &str = "********";
const SECRET_MAPS: [&str; 6] = [
    "env",
    "environment",
    "headers",
    "httpHeaders",
    "http_headers",
    "env_http_headers",
];

/// An agent with a known project file. The page and the file differ in key
/// names; the page always sees command, args, env, url and headers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Agent {
    Claude,
    Codex,
    Antigravity,
    Freebuff,
    Opencode,
}

impl Agent {
    const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::Antigravity,
        Self::Freebuff,
        Self::Opencode,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Freebuff => "freebuff",
            Self::Opencode => "opencode",
        }
    }

    fn file(self, root: &Path) -> &'static str {
        match self {
            Self::Claude => ".mcp.json",
            Self::Codex => ".codex/config.toml",
            Self::Antigravity => ".agents/mcp_config.json",
            Self::Freebuff => ".agents/mcp.json",
            // With both, OpenCode lets the .jsonc win.
            Self::Opencode if std::fs::symlink_metadata(root.join("opencode.jsonc")).is_ok() => {
                "opencode.jsonc"
            }
            Self::Opencode => "opencode.json",
        }
    }

    fn servers_at(self) -> &'static [&'static str] {
        match self {
            Self::Codex => &["mcp_servers"],
            Self::Opencode => &["mcp", "servers"],
            _ => &["mcpServers"],
        }
    }

    fn parse(self, file: &str, bytes: Option<&[u8]>) -> Result<Doc, String> {
        let text = match bytes {
            Some(bytes) => std::str::from_utf8(bytes).map_err(|e| format!("{file} cannot be read: {e}"))?,
            None if self == Self::Codex => "",
            None => "{}\n",
        };
        match self {
            Self::Codex => Doc::toml(text),
            // Claude Code itself refuses comments.
            _ => Doc::json(text, self != Self::Claude),
        }
        .map_err(|e| format!("{file} cannot be read: {e}"))
    }

    /// The servers as the file has them.
    fn stored(self, doc: &Doc) -> Result<Map<String, Value>, String> {
        let mut map = doc.value()?;
        for key in self.servers_at() {
            map = match map.remove(*key) {
                None => return Ok(Map::new()),
                Some(Value::Object(inner)) => inner,
                Some(_) => return Err(format!("{key} must be a JSON object")),
            };
        }
        Ok(map)
    }

    fn to_page(self, entry: &Value) -> Value {
        let Value::Object(mut entry) = entry.clone() else {
            return entry.clone();
        };
        match self {
            Self::Codex => rename(&mut entry, "http_headers", "headers"),
            Self::Antigravity => rename(&mut entry, "serverUrl", "url"),
            Self::Opencode => {
                rename(&mut entry, "environment", "env");
                if let Some(Value::Array(words)) = entry.get("command") {
                    let mut words = words.clone().into_iter();
                    let command = words.next();
                    let args = words.collect();
                    entry.remove("command");
                    entry.extend(command.map(|c| ("command".to_string(), c)));
                    entry.insert("args".into(), Value::Array(args));
                }
            }
            Self::Claude | Self::Freebuff => {}
        }
        if entry.get("type").is_some_and(|t| Some(t) == self.kind(&entry).as_ref()) {
            entry.remove("type");
        }
        for key in ["args", "env", "headers"] {
            let empty = match entry.get(key) {
                Some(Value::Array(items)) => items.is_empty(),
                Some(Value::Object(items)) => items.is_empty(),
                _ => false,
            };
            if empty {
                entry.remove(key);
            }
        }
        Value::Object(entry)
    }

    /// The `type` that follows from the other fields, so the page leaves it out.
    fn kind(self, entry: &Map<String, Value>) -> Option<Value> {
        let local = entry.contains_key("command");
        if !local && !entry.contains_key("url") {
            return None;
        }
        match self {
            Self::Claude | Self::Freebuff => Some(json!(if local { "stdio" } else { "http" })),
            Self::Opencode => Some(json!(if local { "local" } else { "remote" })),
            Self::Codex | Self::Antigravity => None,
        }
    }

    fn to_file(self, entry: &Value, stored: Option<&Value>) -> Value {
        let Value::Object(mut entry) = entry.clone() else {
            return entry.clone();
        };
        // Claude and Freebuff need no type for a local server: keep what is there.
        let needed = self.kind(&entry).filter(|kind| {
            *kind != "stdio" || stored.is_some_and(|stored| stored.get("type") == Some(kind))
        });
        if let Some(kind) = needed {
            entry.entry("type").or_insert(kind);
        }
        match self {
            Self::Codex => rename(&mut entry, "headers", "http_headers"),
            Self::Antigravity => rename(&mut entry, "url", "serverUrl"),
            Self::Opencode => {
                rename(&mut entry, "env", "environment");
                if let Some(command) = entry.remove("command") {
                    let mut words = vec![command];
                    if let Some(Value::Array(args)) = entry.remove("args") {
                        words.extend(args);
                    }
                    entry.insert("command".into(), Value::Array(words));
                }
            }
            Self::Claude | Self::Freebuff => {}
        }
        Value::Object(entry)
    }
}

fn rename(map: &mut Map<String, Value>, from: &str, to: &str) {
    if let Some(value) = map.remove(from) {
        map.insert(to.into(), value);
    }
}

pub(crate) fn read(root: &Path) -> Result<Value, String> {
    check_root(root)?;
    let files: Vec<Value> = Agent::ALL
        .into_iter()
        .map(|agent| {
            let file = agent.file(root);
            match read_file(root, agent, file) {
                Ok((revision, servers)) => json!({
                    "agent": agent.id(),
                    "file": file,
                    "revision": revision,
                    "servers": mask_servers(&servers),
                }),
                // One bad file does not hide the others.
                Err(error) => json!({
                    "agent": agent.id(),
                    "file": file,
                    "error": error,
                }),
            }
        })
        .collect();
    let home = dirs::home_dir().is_some_and(|home| {
        home == root || (home.canonicalize().ok()).is_some_and(|h| root.canonicalize().ok() == Some(h))
    });
    Ok(json!({"files": files, "home": home, "headless": headless()}))
}

/// Whether programs started here have no screen to open a window on.
fn headless() -> bool {
    cfg!(target_os = "linux")
        && ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .all(|name| std::env::var_os(name).is_none_or(|v| v.is_empty()))
}

fn read_file(
    root: &Path,
    agent: Agent,
    file: &str,
) -> Result<(String, Map<String, Value>), String> {
    let bytes = read_bytes(&config_path(root, file)?, file)?;
    let doc = agent.parse(file, bytes.as_deref())?;
    let servers = page_servers(agent, &agent.stored(&doc)?)?;
    Ok((revision_of(bytes.as_deref().unwrap_or(&[])), servers))
}

fn page_servers(
    agent: Agent,
    stored: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let servers = stored
        .iter()
        .map(|(name, entry)| (name.clone(), agent.to_page(entry)))
        .collect();
    validate_servers(&Value::Object(servers), "servers").cloned()
}

struct FileWrite {
    file: &'static str,
    path: PathBuf,
    old: Option<Vec<u8>>,
    new: Vec<u8>,
}

/// `changes` is a list of `{agent, revision, set: {name: entry}, remove: [name]}`.
/// Every file is prepared and checked before the first one is written.
fn save_with_backup(root: &Path, backup: &Path, changes: &Value) -> Result<Value, String> {
    check_root(root)?;
    let changes = changes.as_array().ok_or("changes must be a list")?;
    let mut writes: Vec<FileWrite> = Vec::new();
    let mut seen = Vec::new();
    for change in changes {
        let agent = Agent::ALL
            .into_iter()
            .find(|agent| change["agent"].as_str() == Some(agent.id()))
            .ok_or("unknown agent")?;
        if seen.contains(&agent) {
            return Err(format!("{} is listed twice", agent.id()));
        }
        seen.push(agent);
        writes.extend(prepare(root, agent, change)?);
    }
    let mut written = Vec::new();
    for write in &writes {
        write_file(root, backup, write).map_err(|error| {
            if written.is_empty() {
                error
            } else {
                format!("{error}. Already saved: {}", written.join(", "))
            }
        })?;
        written.push(write.file);
    }
    read(root)
}

fn prepare(root: &Path, agent: Agent, change: &Value) -> Result<Option<FileWrite>, String> {
    let file = agent.file(root);
    let path = config_path(root, file)?;
    let old = read_bytes(&path, file)?;
    let current = revision_of(old.as_deref().unwrap_or(&[]));
    if change["revision"].as_str() != Some(&current) {
        return Err(format!("stale revision: {file} changed on disk"));
    }
    let mut doc = agent.parse(file, old.as_deref())?;
    let stored = agent.stored(&doc)?;
    let existing = page_servers(agent, &stored)?;
    let empty = json!({});
    let set = validate_servers(change.get("set").unwrap_or(&empty), "servers")?;
    let place = |name| [agent.servers_at(), &[name]].concat();
    for name in change["remove"].as_array().into_iter().flatten() {
        let name = name.as_str().ok_or("server names must be strings")?;
        if set.contains_key(name) {
            return Err(format!("{name} is both set and removed"));
        }
        if stored.contains_key(name) {
            doc.remove(&place(name))?;
        }
    }
    for (name, entry) in set {
        if !stored.contains_key(name) {
            check_new(agent, name, entry)?;
        }
        ensure_address_not_swapped(name, entry, &existing)?;
        let entry = merge_object(existing.get(name).and_then(Value::as_object), entry, name)?;
        let next = agent.to_file(&entry, stored.get(name));
        // What the page leaves out of a plain entry is no change.
        if stored.get(name).is_some_and(|old| agent.to_page(old) == entry) {
            continue;
        }
        apply(&mut doc, &mut place(name), stored.get(name), &next)
            .map_err(|e| format!("{file}: {e}"))?;
    }
    let new = doc.text().into_bytes();
    if new.len() > MAX_BYTES {
        return Err(format!("{file} would exceed the {MAX_BYTES} byte limit"));
    }
    if new == doc_bytes(agent, old.as_deref()) {
        return Ok(None);
    }
    agent.parse(file, Some(&new))?;
    Ok(Some(FileWrite {
        file,
        path,
        old,
        new,
    }))
}

/// What an untouched file, or a missing one, would be written as.
fn doc_bytes(agent: Agent, old: Option<&[u8]>) -> Vec<u8> {
    match old {
        Some(old) => old.to_vec(),
        None if agent == Agent::Codex => Vec::new(),
        None => b"{}\n".to_vec(),
    }
}

fn check_new(agent: Agent, name: &str, entry: &Value) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if name.len() > 64 || !name.chars().all(plain) {
        return Err(format!(
            "{name}: use letters, digits, - and _ in a name, at most 64"
        ));
    }
    if agent == Agent::Freebuff && entry.get("url").is_some_and(|url| !url.is_null()) {
        return Err("Freebuff takes only tools that start with a command".into());
    }
    Ok(())
}

/// Writes only what differs, so comments beside the rest stay.
fn apply<'a>(
    doc: &mut Doc,
    path: &mut Vec<&'a str>,
    old: Option<&'a Value>,
    new: &'a Value,
) -> Result<(), String> {
    let (Some(Value::Object(old)), Value::Object(new)) = (old, new) else {
        return if old == Some(new) {
            Ok(())
        } else {
            doc.set(path, new)
        };
    };
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        path.push(key);
        doc.remove(path)?;
        path.pop();
    }
    for (key, value) in new {
        path.push(key);
        apply(doc, path, old.get(key), value)?;
        path.pop();
    }
    Ok(())
}

fn write_file(root: &Path, backup: &Path, write: &FileWrite) -> Result<(), String> {
    if let Some(old) = write.old.as_deref() {
        std::fs::create_dir_all(backup).map_err(|e| format!("prepare private backup: {e}"))?;
        write_backup(backup, write.file, old)?;
    }
    if let Some(dir) = write.path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    // Again right before writing: neither the file nor its folder was swapped.
    if read_bytes(&config_path(root, write.file)?, write.file)? != write.old {
        return Err(format!("stale revision: {} changed on disk", write.file));
    }
    write_atomic(&write.path, &write.new)
}

fn check_root(root: &Path) -> Result<(), String> {
    let meta =
        std::fs::symlink_metadata(root).map_err(|e| format!("inspect {}: {e}", root.display()))?;
    check_dir(root, &meta)
}

fn check_dir(path: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a symlink; refusing to touch MCP config",
            path.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    Ok(())
}

/// The path of `file` under `root`, with no symlink on the way.
fn config_path(root: &Path, file: &str) -> Result<PathBuf, String> {
    check_root(root)?;
    let path = root.join(file);
    if let Some(dir) = path.parent().filter(|dir| *dir != root) {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) => check_dir(dir, &meta)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("inspect {}: {e}", dir.display())),
        }
    }
    Ok(path)
}

fn read_bytes(path: &Path, file: &str) -> Result<Option<Vec<u8>>, String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("inspect {}: {e}", path.display())),
    };
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a symlink; refusing to touch MCP config",
            path.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() as usize > MAX_BYTES {
        return Err(format!("{file} exceeds the {MAX_BYTES} byte limit"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("{file} exceeds the {MAX_BYTES} byte limit"));
    }
    Ok(Some(bytes))
}

fn revision_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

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

fn mask_servers(servers: &Map<String, Value>) -> Map<String, Value> {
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

fn validate_servers<'a>(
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
fn merge_object(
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

fn ensure_address_not_swapped(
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

fn write_backup(dir: &Path, file: &str, bytes: &[u8]) -> Result<(), String> {
    let path = dir.join(format!("{}.tyller-backup", file.replace('/', "_")));
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{} is a symlink; refusing to write backup",
                path.display()
            ));
        }
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
    }
    write_atomic(&path, bytes)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mut file, tmp) = create_temp(dir, &name)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename into {}: {e}", path.display())
    })
}

fn create_temp(dir: &Path, name: &str) -> Result<(std::fs::File, PathBuf), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{name}.tyller-tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(&tmp)
        .map_err(|e| format!("create {}: {e}", tmp.display()))?;
    Ok((file, tmp))
}

/// Folder with the backups for `root`, under the app's local data dir.
pub(crate) fn backup_path(data_dir: &Path, root: &str) -> PathBuf {
    data_dir.join("mcp-backups").join(revision_of(root.as_bytes()))
}

/// Shared read body for the desktop command and the scoped browser route.
pub(crate) async fn read_body(root: String) -> Result<Value, String> {
    super::fs::blocking(move || read(Path::new(&root))).await
}

/// Shared save body for the desktop command and the scoped browser route.
pub(crate) async fn save_body(
    root: String,
    backup: PathBuf,
    changes: Value,
) -> Result<Value, String> {
    super::fs::blocking(move || {
        static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = SAVE.lock().map_err(|_| "Config unavailable")?;
        save_with_backup(Path::new(&root), &backup, &changes)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn mcp_config_read(webview: tauri::Webview, root: String) -> Result<Value, String> {
    super::workspace_state::settings_project(&webview, &root)?;
    read_body(root).await
}

#[tauri::command]
#[specta::specta]
pub async fn mcp_config_save(
    webview: tauri::Webview,
    root: String,
    changes: Value,
) -> Result<Value, String> {
    super::workspace_state::settings_project(&webview, &root)?;
    use tauri::Manager;
    let data_dir = webview
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?;
    let backup = backup_path(&data_dir, &root);
    save_body(root, backup, changes).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG_FILE: &str = ".mcp.json";
    const BACKUP_FILE: &str = ".mcp.json.tyller-backup";

    fn view(root: &Path, agent: &str) -> Result<Value, String> {
        let files = super::read(root)?["files"].take();
        let file = files.as_array().unwrap().iter().find(|f| f["agent"] == agent);
        let file = file.unwrap();
        match file["error"].as_str() {
            Some(error) => Err(error.into()),
            None => Ok(json!({"revision": file["revision"], "servers": file["servers"]})),
        }
    }

    /// Claude's file alone.
    fn read(root: &Path) -> Result<Value, String> {
        view(root, "claude")
    }

    fn save_as(root: &Path, agent: &str, revision: &str, servers: Value) -> Result<Value, String> {
        let remove: Vec<String> = match (view(root, agent), servers.as_object()) {
            (Ok(now), Some(next)) => now["servers"]
                .as_object()
                .unwrap()
                .keys()
                .filter(|name| !next.contains_key(*name))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let change = json!([{"agent": agent, "revision": revision, "set": servers, "remove": remove}]);
        save_with_backup(root, &root.join("private"), &change)?;
        view(root, agent)
    }

    fn save(root: &Path, revision: &str, servers: Value) -> Result<Value, String> {
        save_as(root, "claude", revision, servers)
    }

    fn pretty(value: &Value) -> String {
        let mut text = serde_json::to_string_pretty(value).unwrap();
        text.push('\n');
        text
    }

    fn sample() -> Value {
        json!({
            "foreignTop": {"keep": true},
            "mcpServers": {
                "local": {
                    "command": "npx",
                    "args": ["-y", "server"],
                    "env": {"API_KEY": "sk-real", "DEBUG": "1"},
                    "disabled": false
                },
                "remote": {
                    "type": "http",
                    "url": "https://example.test/mcp",
                    "headers": {"Authorization": "Bearer real"}
                }
            }
        })
    }

    fn seeded() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&sample())).unwrap();
        dir
    }

    #[test]
    fn read_masks_secrets_and_keeps_public_fields() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        assert_eq!(view["servers"]["local"]["env"]["API_KEY"], json!(MASK));
        assert_eq!(view["servers"]["local"]["env"]["DEBUG"], json!(MASK));
        assert_eq!(view["servers"]["local"]["command"], json!("npx"));
        assert_eq!(view["servers"]["local"]["disabled"], json!(false));
        assert_eq!(
            view["servers"]["remote"]["headers"]["Authorization"],
            json!(MASK)
        );
        assert_eq!(
            view["servers"]["remote"]["url"],
            json!("https://example.test/mcp")
        );
        assert_eq!(view["revision"].as_str().unwrap().len(), 64);
        assert!(view.get("foreignTop").is_none());
    }

    #[test]
    fn save_preserves_masked_secrets_foreign_keys_and_backup() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["local"]["env"]["DEBUG"] = json!("2");
        servers.as_object_mut().unwrap().remove("remote");
        servers["added"] = json!({
            "command": "node",
            "env": {"NEW": "value"},
            "custom": 1
        });
        let saved = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        assert_ne!(saved["revision"], view["revision"]);
        assert_eq!(saved["servers"]["local"]["env"]["API_KEY"], json!(MASK));
        assert_eq!(saved["servers"]["local"]["env"]["DEBUG"], json!(MASK));
        assert!(saved["servers"].get("remote").is_none());
        assert_eq!(saved["servers"]["added"]["env"]["NEW"], json!(MASK));

        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["foreignTop"], json!({"keep": true}));
        assert_eq!(raw["mcpServers"]["local"]["disabled"], json!(false));
        assert_eq!(
            raw["mcpServers"]["local"]["env"]["API_KEY"],
            json!("sk-real")
        );
        assert_eq!(raw["mcpServers"]["local"]["env"]["DEBUG"], json!("2"));
        assert!(raw["mcpServers"].get("remote").is_none());
        assert_eq!(raw["mcpServers"]["added"]["env"]["NEW"], json!("value"));
        assert_eq!(raw["mcpServers"]["added"]["custom"], json!(1));

        assert!(!dir.path().join(BACKUP_FILE).exists());
        let backup = std::fs::read_to_string(dir.path().join("private").join(BACKUP_FILE)).unwrap();
        assert_eq!(backup, pretty(&sample()));
    }

    #[test]
    fn save_rejects_stale_revision() {
        let dir = seeded();
        let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
        let err = save(dir.path(), "not-the-revision", json!({})).unwrap_err();
        assert!(err.contains("stale"), "{err}");
        assert_eq!(std::fs::read(dir.path().join(CONFIG_FILE)).unwrap(), before);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_config_and_root() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("real.json");
        std::fs::write(&target, pretty(&sample())).unwrap();
        symlink(&target, dir.path().join(CONFIG_FILE)).unwrap();
        assert!(read(dir.path()).unwrap_err().contains("symlink"));
        let rev = revision_of(&std::fs::read(&target).unwrap());
        assert!(save(dir.path(), &rev, json!({}))
            .unwrap_err()
            .contains("symlink"));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), pretty(&sample()));

        let linked_root = outside.path().join("root-link");
        symlink(dir.path(), &linked_root).unwrap();
        assert!(read(&linked_root).unwrap_err().contains("symlink"));
    }

    #[test]
    fn rejects_oversized_config_and_result() {
        let dir = tempfile::tempdir().unwrap();
        let big = format!(
            "{{\"mcpServers\":{{\"x\":{{\"command\":\"{}\"}}}}}}",
            "a".repeat(MAX_BYTES)
        );
        std::fs::write(dir.path().join(CONFIG_FILE), big).unwrap();
        assert!(read(dir.path()).unwrap_err().contains("byte limit"));

        let fresh = tempfile::tempdir().unwrap();
        let err = save(
            fresh.path(),
            &revision_of(&[]),
            json!({"s": {"command": "node", "args": ["a".repeat(MAX_BYTES)]}}),
        )
        .unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
        assert!(!fresh.path().join(CONFIG_FILE).exists());
    }

    #[test]
    fn rejects_masked_placeholder_without_stored_secret() {
        let dir = tempfile::tempdir().unwrap();
        let err = save(
            dir.path(),
            &revision_of(&[]),
            json!({"s": {"command": "node", "env": {"K": MASK}}}),
        )
        .unwrap_err();
        assert!(err.contains("masked"), "{err}");
        assert!(!dir.path().join(CONFIG_FILE).exists());

        let seeded_dir = seeded();
        let view = read(seeded_dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["remote"]["headers"]["X-New"] = json!(MASK);
        assert!(save(
            seeded_dir.path(),
            view["revision"].as_str().unwrap(),
            servers
        )
        .is_err());
    }

    #[test]
    fn save_restores_masked_values_at_every_depth() {
        let doc = json!({
            "mcpServers": {
                "deep": {
                    "command": "node",
                    "credentials": {"user": "real-user", "password": "real-pass"},
                    "tokens": ["tok-1", "tok-2"],
                    "items": [
                        {"name": "one", "apiKey": "sk-item-1"},
                        {"name": "two", "apiKey": "sk-item-2"}
                    ]
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let view = read(dir.path()).unwrap();
        assert_eq!(
            view["servers"]["deep"]["credentials"]["user"],
            json!(MASK)
        );
        assert_eq!(view["servers"]["deep"]["tokens"][0], json!(MASK));
        assert_eq!(
            view["servers"]["deep"]["items"][0]["apiKey"],
            json!(MASK)
        );
        let mut servers = view["servers"].clone();
        servers["deep"]["command"] = json!("deno");
        let saved = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        assert_eq!(saved["servers"]["deep"]["credentials"]["user"], json!(MASK));
        assert_eq!(saved["servers"]["deep"]["items"][0]["apiKey"], json!(MASK));
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["mcpServers"]["deep"]["command"], json!("deno"));
        assert_eq!(
            raw["mcpServers"]["deep"]["credentials"]["user"],
            json!("real-user")
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["credentials"]["password"],
            json!("real-pass")
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["tokens"],
            json!(["tok-1", "tok-2"])
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["items"][0]["apiKey"],
            json!("sk-item-1")
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["items"][1]["apiKey"],
            json!("sk-item-2")
        );
    }

    #[test]
    fn save_removes_absent_keys_from_server_but_keeps_top_level() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["local"].as_object_mut().unwrap().remove("env");
        servers["local"].as_object_mut().unwrap().remove("args");
        servers["remote"].as_object_mut().unwrap().remove("url");
        let saved = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        assert!(saved["servers"]["local"].get("env").is_none());
        assert!(saved["servers"]["local"].get("args").is_none());
        assert!(saved["servers"]["remote"].get("url").is_none());
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["foreignTop"], json!({"keep": true}));
        assert!(raw["mcpServers"]["local"].get("env").is_none());
        assert!(raw["mcpServers"]["local"].get("args").is_none());
        assert!(raw["mcpServers"]["remote"].get("url").is_none());
        assert_eq!(
            raw["mcpServers"]["remote"]["headers"]["Authorization"],
            json!("Bearer real")
        );
    }

    #[test]
    fn save_refuses_exchanged_server_addresses_with_masked_secrets() {
        let doc = json!({
            "mcpServers": {
                "a": {
                    "type": "http",
                    "url": "https://a.example.test/mcp",
                    "headers": {"Authorization": "Bearer real-a"}
                },
                "b": {
                    "type": "http",
                    "url": "https://b.example.test/mcp",
                    "headers": {"Authorization": "Bearer real-b"}
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        let a = servers["a"].clone();
        let b = servers["b"].clone();
        servers["a"] = b;
        servers["b"] = a;
        let err = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap_err();
        assert!(
            err.contains("server a now has another server's address; enter its secrets again"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(CONFIG_FILE)).unwrap(), before);

        let mut servers = view["servers"].clone();
        servers["a"]["url"] = json!("https://new.example.test/mcp");
        save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(
            raw["mcpServers"]["a"]["url"],
            json!("https://new.example.test/mcp")
        );
        assert_eq!(
            raw["mcpServers"]["a"]["headers"]["Authorization"],
            json!("Bearer real-a")
        );
    }

    #[test]
    fn save_allows_command_change_to_shared_command_with_different_args() {
        let doc = json!({
            "mcpServers": {
                "a": {
                    "command": "uvx",
                    "args": ["server-a"],
                    "env": {"API_KEY": "sk-real-a"}
                },
                "b": {
                    "command": "npx",
                    "args": ["server-b"],
                    "env": {"API_KEY": "sk-real-b"}
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["a"]["command"] = json!("npx");
        save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["mcpServers"]["a"]["command"], json!("npx"));
        assert_eq!(raw["mcpServers"]["a"]["args"], json!(["server-a"]));
        assert_eq!(
            raw["mcpServers"]["a"]["env"]["API_KEY"],
            json!("sk-real-a")
        );
        assert_eq!(
            raw["mcpServers"]["b"]["env"]["API_KEY"],
            json!("sk-real-b")
        );
    }

    #[test]
    fn save_refuses_exchanged_command_and_args_with_masked_secrets() {
        let doc = json!({
            "mcpServers": {
                "a": {
                    "command": "npx",
                    "args": ["server-a"],
                    "env": {"API_KEY": "sk-real-a"}
                },
                "b": {
                    "command": "npx",
                    "args": ["server-b"],
                    "env": {"API_KEY": "sk-real-b"}
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        let a = servers["a"].clone();
        let b = servers["b"].clone();
        servers["a"] = b;
        servers["b"] = a;
        let err = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap_err();
        assert!(
            err.contains("server a now has another server's address; enter its secrets again"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(CONFIG_FILE)).unwrap(), before);
    }

    #[test]
    fn rejects_masked_item_when_list_length_changes_or_nested_secret_missing() {
        let doc = json!({
            "mcpServers": {"s": {"command": "node", "tokens": ["tok-real"]}}
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["s"]["tokens"] = json!([MASK, "tok-new"]);
        let err = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap_err();
        assert!(err.contains("is masked but has no stored value"), "{err}");

        let err = save(
            dir.path(),
            view["revision"].as_str().unwrap(),
            json!({"s": {"command": "node", "tokens": ["tok-real"], "credentials": {"user": MASK}}}),
        )
        .unwrap_err();
        assert!(err.contains("is masked but has no stored value"), "{err}");
    }

    #[test]
    fn missing_file_reads_empty_and_first_save_creates_it() {
        let dir = tempfile::tempdir().unwrap();
        let view = read(dir.path()).unwrap();
        assert_eq!(view["servers"], json!({}));
        assert_eq!(view["revision"], json!(revision_of(&[])));
        let saved = save(
            dir.path(),
            view["revision"].as_str().unwrap(),
            json!({"s": {"command": "node", "args": ["a"]}}),
        )
        .unwrap();
        assert_eq!(saved["servers"]["s"]["args"], json!(["a"]));
        assert!(dir.path().join(CONFIG_FILE).exists());
        assert!(!dir.path().join(BACKUP_FILE).exists());
        assert_eq!(read(dir.path()).unwrap(), saved);
    }

    #[test]
    fn unchanged_save_does_not_rewrite_or_back_up() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        let saved = save(
            dir.path(),
            view["revision"].as_str().unwrap(),
            view["servers"].clone(),
        )
        .unwrap();
        assert_eq!(saved, view);
        assert!(!dir.path().join(BACKUP_FILE).exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap(),
            pretty(&sample())
        );
    }

    #[test]
    fn rejects_malformed_json_and_invalid_servers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "{not json").unwrap();
        assert!(read(dir.path()).is_err());

        std::fs::write(dir.path().join(CONFIG_FILE), "{\"mcpServers\": []}").unwrap();
        assert!(read(dir.path()).is_err());

        let seeded_dir = seeded();
        let view = read(seeded_dir.path()).unwrap();
        let rev = view["revision"].as_str().unwrap();
        let before = std::fs::read(seeded_dir.path().join(CONFIG_FILE)).unwrap();
        assert!(save(seeded_dir.path(), rev, json!(["not", "object"])).is_err());
        assert!(save(
            seeded_dir.path(),
            rev,
            json!({"s": {"command": "node", "env": {"K": 1}}})
        )
        .is_err());
        assert!(save(
            seeded_dir.path(),
            rev,
            json!({"s": {"command": "node", "args": [1]}})
        )
        .is_err());
        assert!(save(seeded_dir.path(), rev, json!({"": {"command": "node"}})).is_err());
        assert_eq!(
            std::fs::read(seeded_dir.path().join(CONFIG_FILE)).unwrap(),
            before
        );
    }

    struct Fixture {
        agent: &'static str,
        file: &'static str,
        text: &'static str,
        /// `text` after adding `new` and changing the command of `old` to deno.
        edited: &'static str,
        /// `text` after removing `old`.
        removed: &'static str,
    }

    const FIXTURES: [Fixture; 5] = [
        Fixture {
            agent: "claude",
            file: ".mcp.json",
            text: "{\n    \"mine\": [1,2],\n    \"mcpServers\": {\n        \"old\": { \"command\": \"node\", \"env\": {\"KEY\": \"sk-real\"} }\n    }\n}\n",
            edited: "{\n    \"mine\": [1,2],\n    \"mcpServers\": {\n        \"old\": { \"command\": \"deno\", \"env\": {\"KEY\": \"sk-real\"} },\n        \"new\": {\n          \"args\": [\n            \"-y\",\n            \"tool\"\n          ],\n          \"command\": \"npx\"\n        }\n    }\n}\n",
            removed: "{\n    \"mine\": [1,2],\n    \"mcpServers\": {\n    }\n}\n",
        },
        Fixture {
            agent: "codex",
            file: ".codex/config.toml",
            text: "# my settings\nmodel = \"x\" # keep\n\n# about old\n[mcp_servers.old]\ncommand = \"node\" # runs it\n\n[mcp_servers.old.env]\nKEY = \"sk-real\"\n\n# last\n[profiles.a]\nmodel = \"y\"\n",
            edited: "# my settings\nmodel = \"x\" # keep\n\n# about old\n[mcp_servers.old]\ncommand = \"deno\" # runs it\n\n[mcp_servers.old.env]\nKEY = \"sk-real\"\n\n[mcp_servers.new]\nargs = [\"-y\", \"tool\"]\ncommand = \"npx\"\n\n# last\n[profiles.a]\nmodel = \"y\"\n",
            removed: "# my settings\nmodel = \"x\" # keep\n\n# about old\n\n# last\n[profiles.a]\nmodel = \"y\"\n",
        },
        Fixture {
            agent: "antigravity",
            file: ".agents/mcp_config.json",
            text: "{\n  // about old\n  \"mcpServers\": {\n    \"old\": {\"command\": \"node\", \"env\": {\"KEY\": \"sk-real\"}}, // note\n  },\n}\n",
            edited: "{\n  // about old\n  \"mcpServers\": {\n    \"old\": {\"command\": \"deno\", \"env\": {\"KEY\": \"sk-real\"}}, // note\n    \"new\": {\n      \"args\": [\n        \"-y\",\n        \"tool\"\n      ],\n      \"command\": \"npx\"\n    }\n  },\n}\n",
            removed: "{\n  // about old\n  \"mcpServers\": {\n     // note\n  },\n}\n",
        },
        Fixture {
            agent: "freebuff",
            file: ".agents/mcp.json",
            text: "{\"mcpServers\":{\"old\":{\"command\":\"node\",\"env\":{\"KEY\":\"$KEY\"}}},\"z\":null}",
            edited: "{\"mcpServers\":{\"old\":{\"command\":\"deno\",\"env\":{\"KEY\":\"$KEY\"}},\n  \"new\": {\n    \"args\": [\n      \"-y\",\n      \"tool\"\n    ],\n    \"command\": \"npx\"\n  }\n},\"z\":null}",
            removed: "{\"mcpServers\":{},\"z\":null}",
        },
        Fixture {
            agent: "opencode",
            file: "opencode.jsonc",
            text: "{\n  /* top */\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"remote\", \"url\": \"https://o.test\"},\n      // about old\n      \"old\": {\n        \"type\": \"local\",\n        \"command\": [\"node\"],\n        \"environment\": {\"KEY\": \"sk-real\"}, // key\n        \"enabled\": true\n      } // end\n    }\n  }\n}\n",
            edited: "{\n  /* top */\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"remote\", \"url\": \"https://o.test\"},\n      // about old\n      \"old\": {\n        \"type\": \"local\",\n        \"command\": [\n          \"deno\"\n        ],\n        \"environment\": {\"KEY\": \"sk-real\"}, // key\n        \"enabled\": true\n      }, // end\n      \"new\": {\n        \"command\": [\n          \"npx\",\n          \"-y\",\n          \"tool\"\n        ],\n        \"type\": \"local\"\n      }\n    }\n  }\n}\n",
            removed: "{\n  /* top */\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"remote\", \"url\": \"https://o.test\"}\n      // about old\n       // end\n    }\n  }\n}\n",
        },
    ];

    fn write(root: &Path, file: &str, text: &str) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn each_agent_adds_edits_and_removes_and_keeps_the_rest() {
        for f in FIXTURES {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            write(root, f.file, f.text);
            let text = || std::fs::read_to_string(root.join(f.file)).unwrap();
            let shown = view(root, f.agent).unwrap();
            let old = &shown["servers"]["old"];
            assert_eq!(old["command"], json!("node"), "{}", f.agent);
            assert_eq!(old["env"], json!({"KEY": MASK}), "{}", f.agent);
            assert!(old.get("type").is_none(), "{}", f.agent);

            // Saving what is shown changes nothing.
            let revision = shown["revision"].as_str().unwrap();
            save_as(root, f.agent, revision, shown["servers"].clone()).unwrap();
            assert_eq!(text(), f.text, "{}", f.agent);

            let mut servers = shown["servers"].clone();
            servers["old"]["command"] = json!("deno");
            servers["new"] = json!({"command": "npx", "args": ["-y", "tool"]});
            let saved = save_as(root, f.agent, revision, servers.clone()).unwrap();
            assert_eq!(text(), f.edited, "{}", f.agent);
            assert_eq!(saved["servers"], servers, "{}", f.agent);
            let backup = format!("private/{}.tyller-backup", f.file.replace('/', "_"));
            assert_eq!(std::fs::read_to_string(root.join(backup)).unwrap(), f.text);

            assert!(save_as(root, f.agent, revision, json!({}))
                .unwrap_err()
                .contains("stale"));

            write(root, f.file, f.text);
            let mut servers = shown["servers"].clone();
            servers.as_object_mut().unwrap().remove("old");
            save_as(root, f.agent, revision, servers).unwrap();
            assert_eq!(text(), f.removed, "{}", f.agent);
        }
    }

    #[test]
    fn one_save_makes_the_files_of_several_agents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = json!({"url": "https://docs.test/mcp", "headers": {"X-Key": "v"}});
        let agents = ["claude", "codex", "antigravity", "opencode"];
        let changes: Vec<Value> = agents
            .iter()
            .map(|agent| json!({"agent": agent, "revision": revision_of(&[]), "set": {"docs": entry}}))
            .collect();
        save_with_backup(root, &root.join("private"), &json!(changes)).unwrap();
        for agent in agents {
            let shown = view(root, agent).unwrap();
            assert_eq!(
                shown["servers"]["docs"],
                json!({"url": "https://docs.test/mcp", "headers": {"X-Key": MASK}}),
                "{agent}"
            );
        }
        let json_at = |file: &str| -> Value {
            serde_json::from_slice(&std::fs::read(root.join(file)).unwrap()).unwrap()
        };
        assert_eq!(json_at(".mcp.json")["mcpServers"]["docs"]["type"], "http");
        assert_eq!(
            json_at(".agents/mcp_config.json")["mcpServers"]["docs"]["serverUrl"],
            "https://docs.test/mcp"
        );
        assert_eq!(
            json_at("opencode.json")["mcp"]["servers"]["docs"]["type"],
            "remote"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".codex/config.toml")).unwrap(),
            "[mcp_servers.docs]\nhttp_headers = { X-Key = \"v\" }\nurl = \"https://docs.test/mcp\"\n"
        );
    }

    #[test]
    fn a_refused_change_writes_none_of_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let set = |agent: &str, name: &str, entry: Value| {
            json!({"agent": agent, "revision": revision_of(&[]), "set": {name: entry}})
        };
        let good = set("claude", "docs", json!({"command": "npx"}));
        for bad in [
            set("freebuff", "docs", json!({"url": "https://docs.test/mcp"})),
            set("codex", "a.b", json!({"command": "npx"})),
            set("codex", "docs", json!({"command": "npx", "env": {"K": MASK}})),
            json!({"agent": "codex", "revision": "old", "set": {}}),
            json!({"agent": "pi", "revision": "", "set": {}}),
            good.clone(),
        ] {
            save_with_backup(root, &root.join("private"), &json!([good, bad])).unwrap_err();
            assert_eq!(std::fs::read_dir(root).unwrap().count(), 0, "{bad}");
        }
    }

    #[test]
    fn a_bad_file_is_named_and_does_not_hide_the_others() {
        for f in FIXTURES {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            write(root, f.file, "key = \"sk-real\" oops");
            let error = view(root, f.agent).unwrap_err();
            assert!(error.contains(f.file), "{error}");
            assert!(!error.contains("sk-real"), "{error}");
            let others = super::read(root).unwrap()["files"].take();
            let bad = others.as_array().unwrap().iter().filter(|f| f.get("error").is_some());
            assert_eq!(bad.count(), 1);
            let revision = revision_of(b"key = \"sk-real\" oops");
            save_as(root, f.agent, &revision, json!({"a": {"command": "b"}})).unwrap_err();
            assert_eq!(
                std::fs::read_to_string(root.join(f.file)).unwrap(),
                "key = \"sk-real\" oops"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlinked_file_or_folder_of_every_agent() {
        use std::os::unix::fs::symlink;
        let entry = || json!({"a": {"command": "b"}});
        for f in FIXTURES {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let target = outside.path().join("real");
            std::fs::write(&target, f.text).unwrap();
            let path = dir.path().join(f.file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(&target, &path).unwrap();
            let revision = revision_of(f.text.as_bytes());
            let error = save_as(dir.path(), f.agent, &revision, entry()).unwrap_err();
            assert!(error.contains("symlink"), "{error}");
            assert_eq!(std::fs::read_to_string(&target).unwrap(), f.text);
        }
        for (agent, folder) in [("codex", ".codex"), ("freebuff", ".agents")] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            symlink(outside.path(), dir.path().join(folder)).unwrap();
            let error = save_as(dir.path(), agent, &revision_of(&[]), entry()).unwrap_err();
            assert!(error.contains("symlink"), "{error}");
            assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_comment_above_the_first_section_outlives_it() {
        let mut doc = Doc::toml("# header\n[mcp_servers.a]\ncommand = \"x\"\n").unwrap();
        doc.remove(&["mcp_servers", "a"]).unwrap();
        assert_eq!(doc.text(), "# header\n");
        let mut doc = Doc::toml("mcp_servers = { a = { command = \"x\" } } # one line\n").unwrap();
        doc.set(&["mcp_servers", "b"], &json!({"command": "y"})).unwrap();
        assert_eq!(doc.value().unwrap()["mcp_servers"]["b"]["command"], "y");
        assert!(doc.text().ends_with("# one line\n"));
    }

    #[test]
    fn json_edits_survive_odd_layouts() {
        for text in [
            "{}",
            "{ // only a note\n}",
            "{\"a\": 1 /* , } */ }",
            "{\"a\": \"// no \\\" comment\",}",
            "{\r\n\t\"a\": [1, 2,],\r\n}",
            "{\"k\": 1, \"k\": {\"n\": 2}}",
        ] {
            let mut doc = Doc::json(text, true).unwrap();
            let before = doc.value().unwrap();
            doc.set(&["k", "n"], &json!({"deep": ["x"]})).unwrap();
            assert_eq!(doc.value().unwrap()["k"]["n"], json!({"deep": ["x"]}), "{text}");
            doc.remove(&["k"]).unwrap();
            let mut expected = before;
            expected.remove("k");
            assert_eq!(doc.value().unwrap(), expected, "{text}");
        }
        for bad in ["", "[]", "{,}", "{\"a\": 1,,}", "{ /* open }", "{\"a\" 1}"] {
            assert!(Doc::json(bad, true).is_err(), "{bad}");
        }
        assert!(Doc::json("{} // no", false).is_err());
    }
}

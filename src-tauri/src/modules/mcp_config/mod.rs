//! The tools (MCP servers) of a project, in each agent's own project file:
//! reads a projected view and replaces each validated file atomically, keeping secrets,
//! foreign keys, comments and backups.

pub(crate) mod diagnostics;
mod projection;
mod text;

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use text::Doc;

const MAX_BYTES: usize = 128 * 1024;
const SECRET_MAPS: [&str; 6] = [
    "env",
    "environment",
    "headers",
    "httpHeaders",
    "http_headers",
    "env_http_headers",
];

/// An agent with a known project file. The page and the file differ in key
/// names. The normalized entry stays on the host.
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
            Some(bytes) => {
                std::str::from_utf8(bytes).map_err(|e| format!("{file} cannot be read: {e}"))?
            }
            None if self == Self::Codex => "",
            None => "{}\n",
        };
        match self {
            Self::Codex => Doc::toml(text),
            // Claude Code itself refuses comments.
            _ => Doc::json(text, self != Self::Claude),
        }
        .map_err(|_| format!("{file} cannot be read"))
    }

    /// The servers as the file has them.
    fn stored(self, doc: &Doc) -> Result<Map<String, Value>, String> {
        let mut map = doc.value().map_err(|_| "Invalid configuration")?;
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
        if entry
            .get("type")
            .is_some_and(|t| Some(t) == self.kind(&entry).as_ref())
        {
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
    let mut groups = Vec::new();
    let files: Vec<Value> = Agent::ALL
        .into_iter()
        .map(|agent| {
            let file = agent.file(root);
            match read_file(root, agent, file) {
                Ok((revision, servers)) => {
                    let mut shown = Map::new();
                    for (name, entry) in servers {
                        if !merge::valid_name(&name) {
                            continue;
                        }
                        let group = groups
                            .iter()
                            .position(|seen| seen == &entry)
                            .unwrap_or_else(|| {
                                groups.push(entry.clone());
                                groups.len() - 1
                            });
                        shown.insert(name, projection::project(&entry, group));
                    }
                    json!({
                        "agent": agent.id(),
                        "file": file,
                        "revision": revision,
                        "shared": file_io::is_shared(&root.join(file)),
                        "servers": shown,
                    })
                }
                // One bad file does not hide the others.
                Err(error) => json!({
                    "agent": agent.id(),
                    "file": file,
                    "error": format!("{file}: {error}"),
                }),
            }
        })
        .collect();
    let home = dirs::home_dir().is_some_and(|home| {
        home == root
            || (home.canonicalize().ok()).is_some_and(|h| root.canonicalize().ok() == Some(h))
    });
    Ok(json!({"v":2,"files": files, "home": home, "headless": headless()}))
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
    Ok((projection::revision(root, file, bytes.as_deref())?, servers))
}

fn page_servers(agent: Agent, stored: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let servers = stored
        .iter()
        .map(|(name, entry)| (name.clone(), agent.to_page(entry)))
        .collect();
    validate_servers(&Value::Object(servers)).cloned()
}

mod save;
#[cfg(test)]
use save::save_with_backup;

mod file_io;
pub(crate) use file_io::write_atomic;
#[cfg(test)]
use file_io::write_backup;
use file_io::{check_root, config_path, read_bytes};

fn revision_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

mod merge;
use merge::validate_servers;

/// Folder with the backups for `root`, under the app's local data dir.
pub(crate) fn backup_path(data_dir: &Path, root: &str) -> PathBuf {
    data_dir
        .join("mcp-backups")
        .join(revision_of(root.as_bytes()))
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
    authorize: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<Value, String> {
    super::fs::blocking(move || {
        static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = SAVE.lock().map_err(|_| "Config unavailable")?;
        save::save_authorized(Path::new(&root), &backup, &changes, &authorize)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn mcp_config_read(webview: tauri::Webview, space_id: String) -> Result<Value, String> {
    let root = super::workspace_state::settings_project(&webview, &space_id)?;
    read_body(root).await
}

#[tauri::command]
#[specta::specta]
pub async fn mcp_config_save(
    webview: tauri::Webview,
    space_id: String,
    changes: Value,
) -> Result<Value, String> {
    let root = super::workspace_state::settings_project(&webview, &space_id)?;
    use tauri::Manager;
    let data_dir = webview
        .path()
        .app_local_data_dir()
        .map_err(|_| "App data directory unavailable")?;
    let backup = backup_path(&data_dir, &root);
    let expected = root.clone();
    save_body(root, backup, changes, move || {
        if super::workspace_state::settings_project(&webview, &space_id)? == expected {
            Ok(())
        } else {
            Err("Workspace changed".into())
        }
    })
    .await
}

#[cfg(test)]
mod tests;

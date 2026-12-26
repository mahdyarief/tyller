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

mod adapters;
use adapters::Agent;

pub(crate) fn read(root: &Path) -> Result<Value, String> {
    read_with_home(root, adapters::is_home(root, dirs::home_dir().as_deref()))
}

fn read_with_home(root: &Path, home: bool) -> Result<Value, String> {
    check_root(root)?;
    let mut groups = Vec::new();
    let files: Vec<Value> = Agent::ALL
        .into_iter()
        .map(|agent| {
            let file = agent.file(root);
            let mut info = agent.metadata(file, home);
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
                        let mut projected = projection::project(&entry, group);
                        if entry["type"] == "sse" {
                            projected["transport"] = json!("sse");
                        }
                        shown.insert(name, projected);
                    }
                    info["revision"] = json!(revision);
                    info["shared"] = json!(file_io::is_shared(&root.join(file)));
                    info["servers"] = Value::Object(shown);
                }
                Err(error) => info["error"] = json!(format!("{file}: {error}")),
            }
            info
        })
        .collect();
    Ok(
        json!({"v":2,"files": files, "home": home, "headless": headless(),
        "unsupported": [
            {"agent":"pi","hint":"Check MCP support in the Pi terminal with pi --help."},
            {"agent":"grok","hint":"Check MCP support in the Grok terminal with grok --help."}
        ]}),
    )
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
        .map(|(name, entry)| Ok((name.clone(), agent.normalize(entry)?)))
        .collect::<Result<Map<_, _>, String>>()?;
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

//! One snapshot of launch prerequisites. Only static reasons cross IPC.
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{check_root, read_file, Agent};

const MAX_TOOLS: usize = 512;
const MAX_PATH_DIRS: usize = 128;
const MAX_PATH_BYTES: usize = 32 * 1024;

#[tauri::command]
#[specta::specta]
pub async fn mcp_config_diagnostics(
    webview: tauri::Webview,
    space_id: String,
) -> Result<Value, String> {
    let root = super::super::workspace_state::settings_project(&webview, &space_id)?;
    body(root).await
}

pub(crate) async fn body(root: String) -> Result<Value, String> {
    super::super::fs::blocking(move || {
        inspect(Path::new(&root), std::env::var_os("PATH").as_deref())
    })
    .await
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Found,
    Missing(&'static str),
    Unchecked(&'static str),
    Disabled,
}

impl Status {
    fn report(self, agent: Agent, name: &str) -> Value {
        let (status, reason) = match self {
            Self::Found => ("Executable found", "Executable available on this host."),
            Self::Missing(reason) => ("Missing", reason),
            Self::Unchecked(reason) => ("Unchecked", reason),
            Self::Disabled => ("Disabled", "Disabled in the agent file."),
        };
        json!({"agent": agent.id(), "name": name, "status": status, "reason": reason})
    }
}

fn inspect(root: &Path, path: Option<&OsStr>) -> Result<Value, String> {
    let root = &check_root(root).map_err(|_| "Project unavailable")?;
    let mut checks = Checks::new(root, path);
    let mut results = Vec::new();
    for agent in Agent::ALL {
        let Ok((_, servers)) = read_file(root, agent, agent.file(root)) else {
            continue;
        };
        for (name, entry) in servers {
            if !super::merge::valid_name(&name) {
                continue;
            }
            if results.len() == MAX_TOOLS {
                return Ok(Value::Array(results));
            }
            results.push(checks.status(&entry).report(agent, &name));
        }
    }
    Ok(Value::Array(results))
}

struct Checks<'a> {
    root: &'a Path,
    path: Option<&'a OsStr>,
    commands: HashMap<(PathBuf, String), Status>,
}

impl<'a> Checks<'a> {
    fn new(root: &'a Path, path: Option<&'a OsStr>) -> Self {
        let path = path.filter(|path| {
            !path.is_empty()
                && path.len() <= MAX_PATH_BYTES
                && std::env::split_paths(path)
                    .take(MAX_PATH_DIRS + 1)
                    .enumerate()
                    .all(|(i, dir)| i < MAX_PATH_DIRS && !network_path(&dir))
        });
        Self {
            root,
            path,
            commands: HashMap::new(),
        }
    }

    fn status(&mut self, entry: &Value) -> Status {
        if entry["disabled"] == true || entry["enabled"] == false {
            return Status::Disabled;
        }
        let Some(command) = entry["command"].as_str() else {
            return url_status(entry["url"].as_str());
        };
        if entry["url"].is_string() {
            return Status::Unchecked("Multiple transports configured.");
        }
        let cwd = entry["cwd"].as_str().unwrap_or("");
        if dynamic(cwd)
            || dynamic(command)
            || wrapper(command)
            || entry["env"]
                .as_object()
                .is_some_and(|env| env.keys().any(|key| key.eq_ignore_ascii_case("PATH")))
        {
            return Status::Unchecked("Shell or environment settings may affect the command.");
        }
        let cwd = self.root.join(cwd);
        let key = (cwd, command.to_owned());
        *self
            .commands
            .entry(key)
            .or_insert_with_key(|(cwd, command)| resolve(cwd, command, self.path))
    }
}

fn network_path(path: &Path) -> bool {
    let value = path.as_os_str().as_encoded_bytes();
    value.starts_with(b"//") || value.starts_with(b"\\\\")
}

fn dynamic(value: &str) -> bool {
    value.starts_with('~')
        || value.contains(['$', '%', '`', '\0', '\n', '\r'])
        || network_path(Path::new(value))
}

fn wrapper(command: &str) -> bool {
    let name = command
        .split_whitespace()
        .next()
        .unwrap_or(command)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .to_ascii_lowercase();
    matches!(
        name.trim_end_matches(".exe"),
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "dash"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "env"
            | "sudo"
            | "exec"
            | "wsl"
            | "busybox"
    ) || command.contains(['|', '&', ';', '>', '<', '"', '\''])
        || (!command.contains(['/', '\\']) && command.contains(char::is_whitespace))
}

fn url_status(url: Option<&str>) -> Status {
    match url {
        None => Status::Unchecked("No launch command or URL."),
        Some(url) if url.contains('$') => Status::Unchecked("URL may need environment expansion."),
        Some(url)
            if tauri::Url::parse(url)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host()) =>
        {
            Status::Unchecked("URL syntax checked locally.")
        }
        Some(_) => Status::Unchecked("Invalid HTTP or HTTPS URL."),
    }
}

fn resolve(cwd: &Path, command: &str, path: Option<&OsStr>) -> Status {
    if !cwd.join(".").is_dir() {
        return Status::Missing("Working directory is inaccessible.");
    }
    let binary = Path::new(command);
    if command.starts_with("/tmp/.mount_") {
        return Status::Missing("Temporary AppImage mount. Choose a persistent executable.");
    }
    let explicit = binary.is_absolute()
        || command.contains(std::path::MAIN_SEPARATOR)
        || (cfg!(windows) && command.contains('/'));
    if !explicit && path.is_none() {
        return Status::Unchecked("Host PATH is unavailable or exceeds the lookup limit.");
    }
    if which::which_in(command, path, cwd).is_ok() {
        Status::Found
    } else if binary.is_absolute() {
        Status::Missing("Absolute path is missing or not executable.")
    } else if explicit {
        Status::Missing("Relative path is missing or not executable.")
    } else {
        Status::Missing("Executable not found on the host PATH.")
    }
}

#[cfg(test)]
mod tests;

mod boot;
mod hydrate;
mod load;
mod save;

use serde::Deserialize;
use serde_json::{Map, Value};

#[cfg(test)]
use super::pane::SplitDir;
use super::WorkspaceError;
#[cfg(test)]
use super::Workspace;
#[cfg(test)]
use super::{PaneNode, Tab, TabKind, TerminalTab, WorkspaceEnv, DEFAULT_SPACE_ID};

pub use boot::{backup_path, boot_workspace, ensure_backup, restored_cwds, rollback, BootOptions};
pub use load::{load_workspace, needs_migration_bytes};
pub use save::{active_tab_ids, record_saved_active_tab_ids, save_workspace};
#[cfg(test)]
use boot::{comparable_cwd, fresh_tab_cwd};

pub const WORKSPACE_STORE_NAME: &str = "tyller-spaces.json";
pub const WORKSPACE_BACKUP_NAME: &str = "tyller-spaces.json.pre-solid2.bak";
const SCHEMA_VERSION: u64 = 1;

#[derive(Debug)]
pub enum PersistenceError {
    Json(serde_json::Error),
    UnsupportedVersion(Value),
    InvalidSpaces,
    InvalidStore(String),
    Workspace(WorkspaceError),
    Io(std::io::Error),
}

impl std::fmt::Display for PersistenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(f, "invalid workspace store: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported workspace schema version: {version}")
            }
            Self::InvalidSpaces => f.write_str("invalid workspace spaces list"),
            Self::InvalidStore(message) => write!(f, "invalid workspace store: {message}"),
            Self::Workspace(error) => write!(f, "could not restore workspace: {error:?}"),
            Self::Io(error) => write!(f, "could not read workspace store: {error}"),
        }
    }
}

impl std::error::Error for PersistenceError {}

impl From<serde_json::Error> for PersistenceError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<WorkspaceError> for PersistenceError {
    fn from(error: WorkspaceError) -> Self {
        Self::Workspace(error)
    }
}

impl From<std::io::Error> for PersistenceError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

fn invalid(message: impl Into<String>) -> PersistenceError {
    PersistenceError::InvalidStore(message.into())
}

/// Strict reader for one tab object. Returns `None` for an unrecognised
/// variant: the caller keeps the raw value opaque instead of dropping it.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum HydrateTab {
    Terminal(TerminalDisk),
    Editor { path: String },
    Preview { url: String },
    Markdown { path: String },
}

#[derive(Deserialize)]
struct TerminalDisk {
    tree: Value,
    #[serde(default)]
    blocks: bool,
    #[serde(rename = "customTitle", default)]
    custom_title: Option<String>,
    #[serde(default)]
    shell: Option<String>,
    #[serde(default)]
    private: bool,
}

fn object(value: &Value) -> Result<&Map<String, Value>, PersistenceError> {
    value
        .as_object()
        .ok_or_else(|| invalid("expected an object"))
}

fn opt_string(map: &Map<String, Value>, key: &str) -> Result<Option<String>, PersistenceError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid(format!("\"{key}\" must be a string"))),
    }
}

fn req_string(map: &Map<String, Value>, key: &str) -> Result<String, PersistenceError> {
    match map.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        _ => Err(invalid(format!("\"{key}\" must be a string"))),
    }
}

fn f64_vec(map: &Map<String, Value>, key: &str) -> Result<Vec<f64>, PersistenceError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_f64()
                    .ok_or_else(|| invalid(format!("\"{key}\" must hold numbers")))
            })
            .collect(),
        Some(_) => Err(invalid(format!("\"{key}\" must be an array"))),
    }
}

fn extras_of(map: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    map.iter()
        .filter(|(key, _)| !known.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

#[cfg(test)]
#[path = "tests/persistence.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/orchestration.rs"]
mod orchestration_tests;

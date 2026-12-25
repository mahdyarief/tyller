use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::pane::{
    normalized_ratios, normalized_sizes, ratios_equivalent, AgentSessionRef, SplitDir,
};
use super::{
    PaneId, PaneNode, Space, SpaceMeta, Tab, TabId, TabKind, TerminalTab, Workspace, WorkspaceEnv,
    WorkspaceError, DEFAULT_SPACE_ID,
};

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

fn marker_ok(store: &Map<String, Value>, key: &str) -> Result<bool, PersistenceError> {
    match store.get(key) {
        None => Ok(false),
        Some(value) => match value {
            Value::Number(number) if *number == serde_json::Number::from(SCHEMA_VERSION) => Ok(true),
            other => Err(PersistenceError::UnsupportedVersion(other.clone())),
        },
    }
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

/// Decide whether a loaded document is already canonical Solid form
/// (both markers present and equal to 1). Anything else loads fine but
/// must be backed up before the first converted write.
pub fn needs_migration_bytes(bytes: &[u8]) -> bool {
    let Ok(store) = serde_json::from_slice::<Map<String, Value>>(bytes) else {
        return true;
    };
    if store.is_empty() {
        return false;
    }
    let react = store.get("version").and_then(Value::as_u64);
    let solid = store.get("schemaVersion").and_then(Value::as_u64);
    !(react == Some(SCHEMA_VERSION) && solid == Some(SCHEMA_VERSION))
}

pub fn load_workspace(bytes: &[u8]) -> Result<Workspace, PersistenceError> {
    let mut store: Map<String, Value> = serde_json::from_slice(bytes)?;
    if store.is_empty() {
        return Ok(Workspace::default());
    }
    let react_ok = marker_ok(&store, "version")?;
    let solid_ok = marker_ok(&store, "schemaVersion")?;
    let needs_migration = !(react_ok && solid_ok);

    let spaces_value = store
        .remove("spaces")
        .ok_or_else(|| invalid("missing \"spaces\""))?;
    let spaces_array = spaces_value
        .as_array()
        .ok_or_else(|| invalid("\"spaces\" must be an array"))?;
    if spaces_array.is_empty() && store.contains_key("settings") {
        return Err(invalid("\"spaces\" must not be empty for a non-empty store"));
    }

    // Top-level: everything that is not a known key is retained verbatim.
    let mut root_unknown: BTreeMap<String, Value> = BTreeMap::new();
    let mut active_id_by_window: Option<Value> = None;
    for (key, value) in store.iter() {
        match key.as_str() {
            "spaces" | "activeId" | "version" | "schemaVersion" => {}
            "activeIdByWindow" => active_id_by_window = Some(value.clone()),
            _ if key.starts_with("state:") => {}
            _ => {
                root_unknown.insert(key.clone(), value.clone());
            }
        }
    }
    let saved_active = store.remove("activeId");

    let mut workspace = Workspace::default();
    workspace.retained.needs_migration = needs_migration;
    workspace.retained.original_bytes = Some(bytes.to_vec());
    workspace.retained.root_unknown = root_unknown;
    workspace.retained.active_id_by_window = active_id_by_window;

    let mut seen_panes: HashSet<String> = HashSet::new();
    let mut seen_tabs: HashSet<u64> = HashSet::new();

    for space_value in spaces_array {
        let map = object(space_value)?;
        let id = req_string(map, "id")?;
        if id.is_empty() {
            return Err(invalid("space id must not be empty"));
        }
        if workspace.spaces.iter().any(|s| s.meta.id == id) {
            return Err(invalid(format!("duplicate space id \"{id}\"")));
        }
        let name = req_string(map, "name")?;
        let root = opt_string(map, "root")?;
        let created_at = match map.get("createdAt") {
            None | Some(Value::Null) => 0.0,
            Some(value) => value
                .as_f64()
                .ok_or_else(|| invalid("\"createdAt\" must be a number"))?,
        };
        let updated_at = match map.get("updatedAt") {
            None | Some(Value::Null) => 0.0,
            Some(value) => value
                .as_f64()
                .ok_or_else(|| invalid("\"updatedAt\" must be a number"))?,
        };
        if !created_at.is_finite()
            || created_at < 0.0
            || !updated_at.is_finite()
            || updated_at < 0.0
        {
            return Err(invalid("space timestamps must be nonnegative and finite"));
        }
        let color = match map.get("color") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| invalid("\"color\" must be a small integer"))?,
            ),
        };
        let view = opt_string(map, "view")?;
        let host_window_label = opt_string(map, "hostWindowLabel")?;
        if let (Some(view), Some(host)) = (&view, &host_window_label) {
            if view != host {
                return Err(invalid(
                    "\"view\" and \"hostWindowLabel\" disagree; refusing to guess",
                ));
            }
        }
        let view = view.or_else(|| host_window_label.clone());
        let host_window_label = view.clone();

        let return_to = match map.get("returnTo") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => None,
        };
        let return_to_kept = return_to.is_none()
            && matches!(map.get("returnTo"), Some(value) if !value.is_null());

        // Unknown space fields are retained per space id; a non-object
        // `returnTo` is one of them (kept byte-for-byte, never reinterpreted).
        let mut extras = extras_of(
            map,
            &[
                "id",
                "name",
                "root",
                "env",
                "color",
                "view",
                "hostWindowLabel",
                "returnTo",
                "orchestration",
                "createdAt",
                "updatedAt",
            ],
        );
        if return_to_kept {
            extras.insert("returnTo".into(), map["returnTo"].clone());
        }
        workspace.retained.space_extras.insert(id.clone(), extras);

        // env: absent/null -> local; local, wsl, and SSH parse into their
        // typed form (SSH spaces stay SSH with no live connection —
        // disconnected — and are never treated as local). Anything else
        // is preserved raw and never treated as local.
        let env = match map.get("env") {
            None | Some(Value::Null) => WorkspaceEnv::Local,
            Some(value) => match serde_json::from_value::<WorkspaceEnv>(value.clone()) {
                Ok(env) => env,
                _ => {
                    workspace.retained.raw_env.insert(id.clone(), value.clone());
                    WorkspaceEnv::Local
                }
            },
        };

        // A saved opt-in belongs to one space on one environment. Legacy,
        // malformed, copied and unrecognized environments fail closed.
        let orchestration = map.get("orchestration").and_then(|saved| {
            if workspace.retained.raw_env.contains_key(&id)
                || saved.get("spaceId")?.as_str()? != id
                || saved.get("env")? != &serde_json::to_value(&env).ok()?
            {
                return None;
            }
            let control: super::Orchestration = serde_json::from_value(saved.get("control")?.clone()).ok()?;
            (control.activation_epoch <= control.revision
                && (control.activation_epoch % 2 == 1) == control.enabled)
                .then_some(control)
        });
        let meta = SpaceMeta {
            orchestration,
            id: id.clone(),
            name,
            root,
            env,
            color,
            view,
            host_window_label,
            return_to,
            created_at,
            updated_at,
        };

        // state:<id>
        let mut state_map: Map<String, Value> = match store.remove(&format!("state:{id}")) {
            Some(Value::Object(map)) => map,
            Some(_) => return Err(invalid(format!("\"state:{id}\" must be an object"))),
            None => Map::new(),
        };
        let state_extras = extras_of(&state_map, &["tabs", "activeTabIndex", "cards", "tabGroups"]);
        if !state_extras.is_empty() {
            workspace
                .retained
                .state_extras
                .insert(id.clone(), state_extras);
        }
        let saved_index = match state_map.remove("activeTabIndex") {
            None | Some(Value::Null) => 0usize,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| invalid("\"activeTabIndex\" must be a count"))?,
        };
        let tab_values = match state_map.remove("tabs") {
            Some(Value::Array(values)) => values,
            _ => Vec::new(),
        };

        let mut tabs = Vec::new();
        let mut unknown_tabs: Vec<Value> = Vec::new();
        for tab_value in tab_values {
            hydrate_disk_tab(
                &mut workspace,
                tab_value,
                &mut seen_panes,
                &mut seen_tabs,
                &mut tabs,
                &mut unknown_tabs,
            )?;
        }
        if !unknown_tabs.is_empty() {
            workspace
                .retained
                .unknown_tabs
                .insert(id.clone(), unknown_tabs);
        }
        let active_tab_id = tabs
            .get(saved_index)
            .or_else(|| tabs.first())
            .map(|tab| tab.id);
        let mut space = Space {
            meta,
            tabs,
            active_tab_id,
            tab_mru: active_tab_id.into_iter().collect(),
            persisted_active_tab_id: active_tab_id,
            tab_groups: Vec::new(),
            page_tab: None,
        };
        if !state_map.get("tabGroups").is_some_and(|saved| space.load_groups(saved)) {
            if let Some(cards) = state_map.get("cards") {
                space.load_cards(cards);
            }
        }
        workspace.spaces.push(space);
    }

    // Orphan `state:<id>` keys whose space is gone: keep them opaquely.
    for (key, value) in store.iter() {
        if let Some(space_id) = key.strip_prefix("state:") {
            if !workspace.spaces.iter().any(|s| s.meta.id == space_id) {
                workspace
                    .retained
                    .orphan_states
                    .insert(key.clone(), value.clone());
            }
        }
    }

    workspace.active_id = saved_active
        .as_ref()
        .and_then(Value::as_str)
        .filter(|id| workspace.spaces.iter().any(|space| space.meta.id == *id))
        .map(str::to_owned)
        .or_else(|| workspace.spaces.first().map(|space| space.meta.id.clone()));
    workspace.space_mru = workspace.active_id.iter().cloned().collect();
    Ok(workspace)
}

fn hydrate_disk_tab(
    workspace: &mut Workspace,
    value: Value,
    seen_panes: &mut HashSet<String>,
    seen_tabs: &mut HashSet<u64>,
    tabs: &mut Vec<Tab>,
    unknown_tabs: &mut Vec<Value>,
) -> Result<(), PersistenceError> {
    let map = match value.as_object() {
        Some(map) => map.clone(),
        None => {
            unknown_tabs.push(value);
            return Ok(());
        }
    };
    let Some(Value::String(kind)) = map.get("kind") else {
        unknown_tabs.push(value);
        return Ok(());
    };
    match kind.as_str() {
        "ai-diff" | "git-diff" | "git-history" | "git-commit-file" => {
            // These kinds never hydrate into the live model (React marks
            // them `local:true` and skips them); keep them opaque so a
            // round trip through this build does not destroy them.
            unknown_tabs.push(value);
            return Ok(());
        }
        _ => {}
    }
    if map.get("local") == Some(&Value::Bool(true)) {
        return Err(invalid(
            "persisted private tab found; refusing to load or rewrite it",
        ));
    }
    let disk: HydrateTab = match serde_json::from_value(value.clone()) {
        Ok(disk) => disk,
        Err(_) => {
            unknown_tabs.push(value);
            return Ok(());
        }
    };
    // Tab extras (outside the typed fields) survive keyed by runtime id.
    // The runtime tab id is allocated after pane ids (below) so restored
    // ids increase in document order: leaves, splits, then tabs.
    let tab_extras = extras_of(
        &map,
        &[
            "kind",
            "tree",
            "blocks",
            "customTitle",
            "shell",
            "path",
            "url",
            "preview",
            "id",
            "local",
            "private",
        ],
    );
    let deferred_extras = if tab_extras.is_empty() { None } else { Some(tab_extras) };
    if let Some(id_value) = map.get("id") {
        let numeric = id_value.as_u64();
        match numeric {
            Some(n) if n > 0 => {
                if !seen_tabs.insert(n) {
                    return Err(invalid("duplicate persisted tab id"));
                }
            }
            _ => return Err(invalid("persisted tab id must be a positive integer")),
        }
    }

    match disk {
        HydrateTab::Terminal(terminal) => {
            let mut sessions: Vec<Option<AgentSessionRef>> = Vec::new();
            let mut active_leaf: Option<u32> = None;
            if terminal.tree.is_null() {
                unknown_tabs.push(value);
                return Ok(());
            }
            let tree = hydrate_pane(
                workspace,
                &terminal.tree,
                &mut active_leaf,
                seen_panes,
                &mut sessions,
            )?;
            let mut first_leaf: Option<u32> = None;
            let mut first_cwd: Option<String> = None;
            let mut marked_cwd: Option<String> = None;
            visit_leaves(&tree, &mut |id, cwd| {
                if first_leaf.is_none() {
                    first_leaf = Some(id);
                    first_cwd = cwd.map(str::to_owned);
                }
                if active_leaf == Some(id) {
                    marked_cwd = cwd.map(str::to_owned);
                }
            });
            let active_leaf_id = active_leaf
                .or(first_leaf)
                .expect("hydrated pane has a leaf");
            let cwd = marked_cwd.or(first_cwd);
            let title = terminal.custom_title.clone().unwrap_or_else(|| {
                if terminal.private {
                    return "private".to_owned();
                }
                match cwd.as_deref().filter(|c| !c.is_empty()) {
                    Some(c) => super::basename(c).to_owned(),
                    None if terminal.blocks => "blocks".to_owned(),
                    None => "shell".to_owned(),
                }
            });
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            workspace
                .retained
                .shell_by_tab
                .insert(id_key(tab_id), terminal.shell.unwrap_or_default());
            let _ = sessions;
            tabs.push(Tab {
                id: tab_id,
                title,
                cold: true,
                kind: TabKind::Terminal(TerminalTab {
                    tree,
                    active_leaf_id,
                    blocks: terminal.blocks,
                    private: terminal.private,
                    custom_title: terminal.custom_title,
                    cwd,
                    shell: None,
                }),
            });
        }
        HydrateTab::Editor { path } => {
            let preview = map.get("preview") == Some(&Value::Bool(true));
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            tabs.push(Tab {
                id: tab_id,
                title: super::basename(&path).to_owned(),
                cold: true,
                kind: TabKind::Editor {
                    path,
                    dirty: false,
                    preview,
                    override_language: None,
                },
            });
        }
        HydrateTab::Preview { url } => {
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            tabs.push(Tab {
                id: tab_id,
                title: super::title_from_url(&url),
                cold: true,
                kind: TabKind::Preview { url },
            });
        }
        HydrateTab::Markdown { path } => {
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            tabs.push(Tab {
                id: tab_id,
                title: super::basename(&path).to_owned(),
                cold: true,
                kind: TabKind::Markdown {
                    path,
                    override_language: None,
                },
            });
        }
    }
    Ok(())
}

fn id_key(id: u32) -> String {
    id.to_string()
}

fn hydrate_pane(
    workspace: &mut Workspace,
    value: &Value,
    active_leaf: &mut Option<u32>,
    seen_panes: &mut HashSet<String>,
    sessions: &mut Vec<Option<AgentSessionRef>>,
) -> Result<PaneNode, PersistenceError> {
    let map = object(value)?;
    let kind = req_string(map, "kind")?;
    match kind.as_str() {
        "leaf" => {
            let id = workspace.alloc_leaf_id()?;
            let cwd = opt_string(map, "cwd")?;
            let active = map.get("active") == Some(&Value::Bool(true));
            if active && active_leaf.is_none() {
                *active_leaf = Some(id);
            }
            let session = match map.get("session") {
                None | Some(Value::Null) => None,
                Some(session_value) => {
                    let s = object(session_value)?;
                    Some(AgentSessionRef {
                        agent: req_string(s, "agent")?,
                        session_id: req_string(s, "sessionId")?,
                    })
                }
            };
            sessions.push(session.clone());

            // Durable pane id: keep a stored one (validating uniqueness),
            // allocate exactly once for a missing one.
            let pane_id = match map.get("paneId") {
                None | Some(Value::Null) => {
                    let allocated = workspace.alloc_pane_id()?;
                    seen_panes.insert(allocated.as_str().to_owned());
                    Some(allocated)
                }
                Some(Value::String(text)) if !text.is_empty() => {
                    if !seen_panes.insert(text.clone()) {
                        return Err(invalid(format!("duplicate paneId \"{text}\"")));
                    }
                    workspace.note_pane_id(text);
                    PaneId::new(text.clone()).ok()
                }
                Some(_) => return Err(invalid("\"paneId\" must be a nonempty string")),
            };

            let host_id = opt_string(map, "hostId")?.and_then(|h| super::HostId::new(h).ok());
            let session_id =
                opt_string(map, "sessionId")?.and_then(|h| super::SessionId::new(h).ok());
            let pty_instance =
                opt_string(map, "ptyInstance")?.and_then(|h| super::PtyInstanceId::new(h).ok());
            let pty_id = match map.get("ptyId") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| invalid("\"ptyId\" must be a u32"))?,
                ),
            };

            let extras = extras_of(
                map,
                &[
                    "kind",
                    "cwd",
                    "active",
                    "paneId",
                    "session",
                    "hostId",
                    "sessionId",
                    "ptyInstance",
                    "ptyId",
                ],
            );
            if !extras.is_empty() {
                if let Some(pane) = &pane_id {
                    workspace
                        .retained
                        .leaf_extras
                        .insert(pane.as_str().to_owned(), extras);
                }
            }
            Ok(PaneNode::Leaf {
                id,
                slot_id: None,
                cwd,
                pane_id,
                session,
                host_id,
                session_id,
                pty_instance,
                pty_id,
            })
        }
        "split" => {
            let dir = match req_string(map, "dir")?.as_str() {
                "row" => SplitDir::Row,
                "col" => SplitDir::Col,
                _ => return Err(invalid("\"dir\" must be \"row\" or \"col\"")),
            };
            let children_values = match map.get("children") {
                Some(Value::Array(values)) => values.clone(),
                _ => return Err(invalid("\"children\" must be an array")),
            };
            let mut children = Vec::new();
            for child in &children_values {
                children.push(hydrate_pane(
                    workspace,
                    child,
                    active_leaf,
                    seen_panes,
                    sessions,
                )?);
            }
            match children.len() {
                0 => {
                    let id = workspace.alloc_leaf_id()?;
                    let pane_id = workspace.alloc_pane_id()?;
                    seen_panes.insert(pane_id.as_str().to_owned());
                    sessions.push(None);
                    Ok(PaneNode::Leaf {
                        id,
                        slot_id: None,
                        cwd: None,
                        pane_id: Some(pane_id),
                        session: None,
                        host_id: None,
                        session_id: None,
                        pty_instance: None,
                        pty_id: None,
                    })
                }
                1 => Ok(children.remove(0)),
                count => {
                    let split_id = workspace.alloc_leaf_id()?;
                    let ratios_value = f64_vec(map, "ratios")?;
                    let sizes_value = f64_vec(map, "sizes")?;
                    let ratios = if !ratios_value.is_empty() {
                        if ratios_value.len() != count {
                            return Err(invalid("\"ratios\" must be positive and match \"children\""));
                        }
                        normalized_ratios(&ratios_value, count)
                            .unwrap_or_else(|| super::pane::equal_ratios(count))
                    } else if !sizes_value.is_empty() {
                        normalized_sizes(&sizes_value, count)
                            .map(|sizes| sizes.into_iter().map(|s| s / 100.0).collect::<Vec<_>>())
                            .unwrap_or_else(|| super::pane::equal_ratios(count))
                    } else {
                        super::pane::equal_ratios(count)
                    };
                    let sizes =
                        if !sizes_value.is_empty() && (ratios_equivalent(&ratios_value, &ratios) || ratios_value.is_empty()) {
                            normalized_sizes(&sizes_value, count)
                        } else {
                            None
                        };
                    let node = PaneNode::Split {
                        id: split_id,
                        dir,
                        children,
                        ratios,
                        sizes: sizes.unwrap_or_default(),
                    };
                    let extras = extras_of(map, &["kind", "dir", "children", "ratios", "sizes"]);
                    if !extras.is_empty() {
                        let key = split_key(&node);
                        workspace.retained.split_extras.insert(key, extras);
                    }
                    Ok(node)
                }
            }
        }
        _ => Err(invalid(format!("unknown pane kind \"{kind}\""))),
    }
}

fn split_key(node: &PaneNode) -> String {
    // Keyed by the first leaf's pane id inside the split, stable across a
    // split's own runtime id being reallocated on the next load.
    let first = node.leaf_ids().first().copied();
    match first {
        Some(_) => node
            .pane_id_of_first_leaf()
            .unwrap_or_else(|| "split".to_owned()),
        None => "split".to_owned(),
    }
}

fn visit_leaves(node: &PaneNode, visit: &mut impl FnMut(u32, Option<&str>)) {
    match node {
        PaneNode::Leaf { id, cwd, .. } => visit(*id, cwd.as_deref()),
        PaneNode::Split { children, .. } => {
            for child in children {
                visit_leaves(child, visit);
            }
        }
    }
}

fn is_persisted(tab: &Tab) -> bool {
    match &tab.kind {
        // Private tabs persist too, flagged, so their hosted shell reattaches
        // after a restart and the assistant still cannot read it (owner, 2026-12-17).
        TabKind::Terminal(_)
        | TabKind::Editor { dirty: false, .. }
        | TabKind::Preview { .. }
        | TabKind::Markdown { .. } => true,
        _ => false,
    }
}

fn pane_value(node: &PaneNode, active_leaf_id: u32, retained: &super::RetainedDocument) -> Value {
    match node {
        PaneNode::Leaf {
            cwd,
            pane_id,
            session,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let mut map = Map::new();
            map.insert("kind".into(), Value::String("leaf".into()));
            let mut extras: Map<String, Value> = Map::new();
            if let Some(pane) = pane_id {
                map.insert("paneId".into(), Value::String(pane.as_str().to_owned()));
                if let Some(stored) = retained.leaf_extras.get(pane.as_str()) {
                    extras = stored.clone();
                }
            }
            map.extend(extras);
            if let Some(cwd) = cwd {
                map.insert("cwd".into(), Value::String(cwd.clone()));
            }
            if let Some(session) = session {
                map.insert(
                    "session".into(),
                    serde_json::json!({
                        "agent": session.agent,
                        "sessionId": session.session_id,
                    }),
                );
            }
            if let Some(host) = host_id {
                map.insert("hostId".into(), Value::String(host.as_str().to_owned()));
            }
            if let Some(session) = session_id {
                map.insert(
                    "sessionId".into(),
                    Value::String(session.as_str().to_owned()),
                );
            }
            if let Some(instance) = pty_instance {
                map.insert(
                    "ptyInstance".into(),
                    Value::String(instance.as_str().to_owned()),
                );
            }
            if let Some(pty) = pty_id {
                map.insert("ptyId".into(), Value::from(*pty));
            }
            let id = match node {
                PaneNode::Leaf { id, .. } => *id,
                _ => 0,
            };
            if id == active_leaf_id {
                map.insert("active".into(), Value::Bool(true));
            }
            Value::Object(map)
        }
        PaneNode::Split {
            dir,
            children,
            ratios,
            sizes,
            ..
        } => {
            let mut map = Map::new();
            map.insert("kind".into(), Value::String("split".into()));
            map.insert(
                "dir".into(),
                Value::String(
                    match dir {
                        SplitDir::Row => "row",
                        SplitDir::Col => "col",
                    }
                    .into(),
                ),
            );
            let key = split_key(node);
            if let Some(extras) = retained.split_extras.get(&key) {
                map.extend(extras.clone());
            }
            map.insert(
                "children".into(),
                Value::Array(
                    children
                        .iter()
                        .map(|child| pane_value(child, active_leaf_id, retained))
                        .collect(),
                ),
            );
            let equal = ratios
                .iter()
                .all(|ratio| *ratio == 1.0 / children.len() as f64);
            if !equal {
                map.insert(
                    "ratios".into(),
                    Value::Array(ratios.iter().map(|r| serde_json::json!(r)).collect()),
                );
            } else if !sizes.is_empty() {
                map.insert(
                    "sizes".into(),
                    Value::Array(sizes.iter().map(|s| serde_json::json!(s)).collect()),
                );
            }
            Value::Object(map)
        }
    }
}

fn tab_value(tab: &Tab, workspace: &Workspace) -> Option<Value> {
    if !is_persisted(tab) {
        return None;
    }
    let mut map = Map::new();
    match &tab.kind {
        TabKind::Terminal(terminal) => {
            map.insert("kind".into(), Value::String("terminal".into()));
            if terminal.blocks {
                map.insert("blocks".into(), Value::Bool(true));
            }
            if terminal.private {
                map.insert("private".into(), Value::Bool(true));
            }
            if let Some(title) = &terminal.custom_title {
                map.insert("customTitle".into(), Value::String(title.clone()));
            }
            if let Some(shell) = terminal
                .shell
                .as_ref()
                .or_else(|| workspace.retained.shell_by_tab.get(&id_key(tab.id)))
                .filter(|shell| !shell.is_empty())
            {
                map.insert("shell".into(), Value::String(shell.clone()));
            }
            map.insert(
                "tree".into(),
                pane_value(&terminal.tree, terminal.active_leaf_id, &workspace.retained),
            );
        }
        TabKind::Editor { path, preview, .. } => {
            map.insert("kind".into(), Value::String("editor".into()));
            map.insert("path".into(), Value::String(path.clone()));
            if *preview {
                map.insert("preview".into(), Value::Bool(true));
            }
        }
        TabKind::Preview { url } => {
            map.insert("kind".into(), Value::String("preview".into()));
            map.insert("url".into(), Value::String(url.clone()));
        }
        TabKind::Markdown { path, .. } => {
            map.insert("kind".into(), Value::String("markdown".into()));
            map.insert("path".into(), Value::String(path.clone()));
        }
        _ => return None,
    }
    if let Some(extras) = workspace.retained.tab_extras.get(&tab.id) {
        for (key, value) in extras {
            map.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Some(Value::Object(map))
}

fn active_disk_tab(workspace: &Workspace, space: &Space) -> Option<(usize, TabId)> {
    let preferred = (workspace.active_id.as_deref() == Some(&space.meta.id))
        .then_some(space.active_tab_id)
        .flatten();
    let tabs = || {
        space
            .tabs
            .iter()
            .filter(|tab| is_persisted(tab))
            .enumerate()
    };
    let find = |id| tabs().find(|(_, tab)| Some(tab.id) == id);
    find(preferred)
        .or_else(|| find(space.persisted_active_tab_id))
        .or_else(|| tabs().next())
        .map(|(index, tab)| (index, tab.id))
}

pub fn active_tab_ids(workspace: &Workspace) -> Vec<(String, Option<TabId>)> {
    workspace
        .spaces
        .iter()
        .map(|space| {
            (
                space.meta.id.clone(),
                active_disk_tab(workspace, space).map(|(_, id)| id),
            )
        })
        .collect()
}

pub fn record_saved_active_tab_ids(workspace: &mut Workspace, tabs: Vec<(String, Option<TabId>)>) {
    for (id, tab) in tabs {
        if let Some(space) = workspace
            .spaces
            .iter_mut()
            .find(|space| space.meta.id == id)
        {
            space.persisted_active_tab_id = tab;
        }
    }
}

fn space_value(meta: &SpaceMeta, workspace: &Workspace) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), Value::String(meta.id.clone()));
    map.insert("name".into(), Value::String(meta.name.clone()));
    map.insert(
        "root".into(),
        match &meta.root {
            Some(root) => Value::String(root.clone()),
            None => Value::Null,
        },
    );
    if let Some(raw) = workspace.retained.raw_env.get(&meta.id) {
        map.insert("env".into(), raw.clone());
    } else {
        map.insert(
            "env".into(),
            serde_json::to_value(&meta.env).unwrap_or(Value::Null),
        );
    }
    if let Some(control) = &meta.orchestration {
        map.insert("orchestration".into(), serde_json::json!({
            "spaceId": meta.id, "env": meta.env, "control": control
        }));
    }
    if let Some(color) = meta.color {
        map.insert("color".into(), Value::from(color));
    }
    let view = meta.view.as_ref().or(meta.host_window_label.as_ref());
    if let Some(view) = view {
        map.insert("view".into(), Value::String(view.clone()));
        map.insert("hostWindowLabel".into(), Value::String(view.clone()));
    }
    if let Some(return_to) = &meta.return_to {
        map.insert("returnTo".into(), Value::String(return_to.clone()));
    }
    map.insert("createdAt".into(), serde_json::json!(meta.created_at));
    map.insert("updatedAt".into(), serde_json::json!(meta.updated_at));
    if let Some(extras) = workspace.retained.space_extras.get(&meta.id) {
        for (key, value) in extras {
            map.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Value::Object(map)
}

pub fn save_workspace(workspace: &Workspace) -> Result<Vec<u8>, PersistenceError> {
    // A retained unknown variant blocks the save: silently dropping it
    // would destroy data this build does not understand.
    if workspace
        .retained
        .unknown_tabs
        .values()
        .any(|tabs| !tabs.is_empty())
    {
        return Err(invalid(
            "workspace contains a tab kind this build does not understand; refusing to save",
        ));
    }

    let mut store = Map::new();
    store.insert("version".into(), Value::from(SCHEMA_VERSION));
    store.insert("schemaVersion".into(), Value::from(SCHEMA_VERSION));
    store.insert(
        "activeId".into(),
        serde_json::to_value(&workspace.active_id)?,
    );
    if let Some(by_window) = &workspace.retained.active_id_by_window {
        store.insert("activeIdByWindow".into(), by_window.clone());
    }
    store.insert(
        "spaces".into(),
        Value::Array(
            workspace
                .spaces
                .iter()
                .map(|space| space_value(&space.meta, workspace))
                .collect(),
        ),
    );
    for space in &workspace.spaces {
        let tabs: Vec<Value> = space
            .tabs
            .iter()
            .filter_map(|tab| tab_value(tab, workspace))
            .collect();
        let mut state = Map::new();
        state.insert("tabs".into(), Value::Array(tabs));
        state.insert(
            "activeTabIndex".into(),
            Value::from(active_disk_tab(workspace, space).map_or(0, |(index, _)| index)),
        );
        let saved: Vec<TabId> =
            space.tabs.iter().filter(|tab| is_persisted(tab)).map(|tab| tab.id).collect();
        if let Some(groups) = space.saved_groups(&saved) {
            state.insert("tabGroups".into(), groups);
        }
        if let Some(extras) = workspace.retained.state_extras.get(&space.meta.id) {
            for (key, value) in extras {
                state.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        store.insert(format!("state:{}", space.meta.id), Value::Object(state));
    }
    for (key, value) in &workspace.retained.orphan_states {
        store.entry(key.clone()).or_insert_with(|| value.clone());
    }
    for (key, value) in &workspace.retained.root_unknown {
        store.entry(key.clone()).or_insert_with(|| value.clone());
    }
    Ok(serde_json::to_vec_pretty(&store)?)
}

pub fn restored_cwds(workspace: &Workspace) -> Vec<(WorkspaceEnv, String)> {
    let mut result = Vec::new();
    for space in &workspace.spaces {
        // A remotely-preserved space must never be authorized as its local
        // placeholder env.
        if workspace.is_remote_preserved_space(&space.meta.id, &space.meta.env) {
            continue;
        }
        for tab in &space.tabs {
            if let TabKind::Terminal(terminal) = &tab.kind {
                visit_leaves(&terminal.tree, &mut |_, cwd| {
                    if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
                        if !result
                            .iter()
                            .any(|(env, path)| env == &space.meta.env && path == cwd)
                        {
                            result.push((space.meta.env.clone(), cwd.to_owned()));
                        }
                    }
                });
            }
        }
    }
    result
}

#[derive(Default)]
pub struct BootOptions {
    pub explicit_launch_dir: Option<String>,
    pub launch_dir: Option<String>,
    pub home: Option<String>,
    pub restored_home: Option<String>,
    pub default_env: WorkspaceEnv,
    pub now: f64,
}

fn comparable_cwd(path: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;

    let drive_path =
        matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
    let normalized = if drive_path || path.starts_with("\\\\") {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    let trimmed_len = normalized.trim_end_matches('/').len();
    let length = if trimmed_len == 0 {
        normalized.len()
    } else if drive_path && trimmed_len == 2 {
        3
    } else {
        trimmed_len
    };
    match normalized {
        Cow::Owned(mut path) => {
            path.truncate(length);
            Cow::Owned(path)
        }
        Cow::Borrowed(path) => Cow::Borrowed(&path[..length]),
    }
}

fn fresh_tab_cwd(
    env: &WorkspaceEnv,
    restored_home: Option<String>,
    launch_dir: Option<String>,
    home: Option<String>,
) -> Option<String> {
    restored_home.or_else(|| match env {
        WorkspaceEnv::Local => launch_dir.or(home),
        WorkspaceEnv::Wsl { .. } | WorkspaceEnv::Ssh { .. } => None,
    })
}

pub fn boot_workspace(
    workspace: &mut Workspace,
    options: BootOptions,
) -> Result<(), WorkspaceError> {
    let BootOptions {
        explicit_launch_dir,
        launch_dir,
        home,
        restored_home,
        default_env,
        now,
    } = options;
    let explicit_launch_dir = explicit_launch_dir.filter(|path| !path.is_empty());
    let fresh_workspace = workspace.spaces.is_empty();
    if fresh_workspace {
        let id = DEFAULT_SPACE_ID.to_owned();
        let meta = SpaceMeta {
            id: id.clone(),
            orchestration: None,
            name: "Default".to_owned(),
            root: explicit_launch_dir
                .clone()
                .or_else(|| launch_dir.clone())
                .or_else(|| home.clone()),
            env: if explicit_launch_dir.is_some() {
                WorkspaceEnv::Local
            } else {
                default_env
            },
            color: None,
            view: None,
            host_window_label: None,
            return_to: None,
            created_at: now,
            updated_at: now,
        };
        workspace.active_id = Some(id.clone());
        workspace.space_mru.push(id);
        workspace.spaces.push(Space {
            meta,
            tabs: Vec::new(),
            active_tab_id: None,
            tab_mru: Vec::new(),
            persisted_active_tab_id: None,
            tab_groups: Vec::new(),
            page_tab: None,
        });
    }
    if let Some(cwd) = &explicit_launch_dir {
        let active_is_local = workspace.spaces.iter().any(|space| {
            Some(&space.meta.id) == workspace.active_id.as_ref()
                && space.meta.env == WorkspaceEnv::Local
                && !workspace.is_remote_preserved_space(&space.meta.id, &space.meta.env)
        });
        if !active_is_local {
            if let Some(id) = workspace
                .spaces
                .iter()
                .find(|space| {
                    space.meta.env == WorkspaceEnv::Local
                        && !workspace.is_remote_preserved_space(&space.meta.id, &space.meta.env)
                })
                .map(|space| space.meta.id.clone())
            {
                workspace.select_space(&id)?;
            } else {
                workspace.create_space(
                    "Local".into(),
                    Some(cwd.clone()),
                    WorkspaceEnv::Local,
                    now,
                )?;
            }
        }
    }
    let Some(index) = workspace
        .spaces
        .iter()
        .position(|space| Some(&space.meta.id) == workspace.active_id.as_ref())
    else {
        return Ok(());
    };
    let space = &workspace.spaces[index];
    let explicit = explicit_launch_dir.is_some();
    let selected = if let Some(cwd) = explicit_launch_dir {
        let target = comparable_cwd(&cwd);
        let matching_tab = space.tabs.iter().find(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => terminal
                .tree
                .leaf_cwd(terminal.active_leaf_id)
                .is_some_and(|saved| comparable_cwd(saved) == target),
            _ => false,
        });
        if let Some(tab) = matching_tab {
            Some(tab.id)
        } else {
            let tab = workspace.fresh_terminal(Some(cwd), false, false, true, None)?;
            let id = tab.id;
            workspace.spaces[index].tabs.push(tab);
            Some(id)
        }
    } else if space.tabs.is_empty() {
        let cwd = if fresh_workspace && space.meta.env == WorkspaceEnv::Local {
            launch_dir
        } else {
            fresh_tab_cwd(&space.meta.env, restored_home, launch_dir, home)
        };
        let tab = workspace.fresh_terminal(cwd, false, false, true, None)?;
        let id = tab.id;
        workspace.spaces[index].tabs.push(tab);
        Some(id)
    } else {
        space.active_tab_id
    };
    if let Some(id) = selected {
        workspace.spaces[index].select_tab(id);
        if explicit {
            workspace.spaces[index].persisted_active_tab_id = Some(id);
        }
    }
    workspace.sync_groups();
    Ok(())
}

/// Exclusive, verified backup of the pre-migration bytes. Returns the
/// backup path. Fails if `path` exists with different contents: a backup
/// is created once and never overwritten by a later conversion.
pub fn ensure_backup(path: &Path, original: &[u8]) -> Result<PathBuf, PersistenceError> {
    let backup = backup_path(path);
    match std::fs::read(&backup) {
        Ok(existing) if existing == original => Ok(backup),
        Ok(_) => Err(invalid(
            "a different pre-migration backup already exists; refusing to overwrite it",
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let parent = backup
                .parent()
                .ok_or_else(|| invalid("backup has no parent directory"))?;
            std::fs::create_dir_all(parent)?;
            // Create-new + write + sync, so a crash mid-backup never
            // leaves a truncated file that later reads as "the" backup.
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup)
                .map_err(|e| match e.kind() {
                    ErrorKind::AlreadyExists => invalid(
                        "a different pre-migration backup already exists; refusing to overwrite it",
                    ),
                    _ => PersistenceError::Io(e),
                })?;
            use std::io::Write;
            file.write_all(original)?;
            file.sync_all()?;
            drop(file);
            #[cfg(target_os = "linux")]
            {
                std::fs::File::open(parent)?.sync_all()?;
            }
            if std::fs::read(&backup)? != original {
                return Err(invalid("backup verification failed"));
            }
            Ok(backup)
        }
        Err(e) => Err(PersistenceError::Io(e)),
    }
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_owned())
        .unwrap_or_else(|| WORKSPACE_STORE_NAME.into());
    name.push(".pre-solid2.bak");
    path.with_file_name(name)
}

/// Atomically restore `path` from a validated copy (`bytes` must parse as
/// a workspace document). The caller must have stopped the writer first.
pub fn rollback(path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
    load_workspace(bytes)?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("store has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let tmp = path.with_extension("json.pre-solid2-restore.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    #[cfg(target_os = "linux")]
    {
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/persistence.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/orchestration.rs"]
mod orchestration_tests;

//! Scoped Solid remote documents (`/api/app/invoke` table routes).
//!
//! A `RemoteDocument` is keyed by an opaque stream token and carries
//! session-local selection, subscriptions and explorer root ownership.
//! It never holds locks across await and is cancelled when device or
//! session scope stops being current.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use tauri::Manager as _;

use super::super::super::fs::to_canon;
use super::super::super::workspace::WorkspaceEnv;
use super::super::access::{AccessError, AccessScope};
use tyller_workspace_core::workspace::Workspace as WorkspaceTrait;

mod confinement;

pub use confinement::*;

/// Poll budget for `state_poll` (contract: up to 15 s).
pub const POLL_WAIT: Duration = Duration::from_secs(15);

/// Bound on one document's explorer roots. Roots survive unsubscribe (so a
/// remount's `explorer:*` meta is still owned); the first ones opened are
/// evicted once this many are held.
pub const MAX_EXPLORER_ROOTS_PER_DOC: usize = 16;

/// One scoped Git repository: `repo_root` is the canonical root of the open
/// repository, `space_id` the granted space it was opened under.
#[derive(Clone, Debug)]
pub struct ScmRepoRec {
    pub space_id: String,
    pub repo_root: PathBuf,
}

#[derive(Clone, Debug)]
pub struct ExplorerRootRec {
    pub space_id: String,
    /// Canonical confined root (display path kept separately by native).
    pub canonical: PathBuf,
    pub display: String,
}

/// One scoped browser document/session.
#[derive(Clone)]
pub struct RemoteDocument {
    pub session_id: String,
    pub device_id: String,
    pub document_id: String,
    pub grant_epoch: u64,
    pub subscriptions: BTreeSet<String>,
    pub selected_space: Option<String>,
    /// The active space in the last workspace view this page was sent.
    pub shown_space: Option<String>,
    pub focused_tab: Option<u32>,
    last_by_space: HashMap<String, u32>,
    /// The tabs this page chose, the last one first.
    pub shown_tabs: Vec<u32>,
    /// The space this page showed before it slept, now in another tab of the
    /// device: the person chooses, so this page gets no other one.
    pub taken: Option<String>,
    /// This page is leaving for the monitor: main keeps its spaces.
    pub leaving: bool,
    pub rev: u64,
    pub explorer_roots: HashMap<String, ExplorerRootRec>,
    /// Owned scoped Git repositories, keyed by `scm::ScmTopics::repo_id`.
    pub scm_repos: HashMap<String, ScmRepoRec>,
    /// Open order of `explorer_roots` (oldest first) for bounded eviction.
    pub explorer_order: VecDeque<String>,
    /// Full scoped snapshot is owed before the next poll frame batch.
    pub needs_snapshot: bool,
    /// The newest long poll of this token; an older one ends.
    pub poll: u64,
}

impl RemoteDocument {
    pub fn new(scope: &AccessScope) -> Self {
        Self {
            session_id: scope.session_id.clone(),
            device_id: scope.device_id.clone(),
            document_id: scope.document_id.clone(),
            grant_epoch: scope.grant_epoch,
            subscriptions: BTreeSet::new(),
            selected_space: None,
            shown_space: None,
            focused_tab: None,
            last_by_space: HashMap::new(),
            shown_tabs: Vec::new(),
            taken: None,
            leaving: false,
            rev: 1,
            explorer_roots: HashMap::new(),
            scm_repos: HashMap::new(),
            explorer_order: VecDeque::new(),
            needs_snapshot: true,
            poll: 0,
        }
    }

    pub fn select_space(&mut self, id: &str) {
        self.selected_space = Some(id.to_owned());
        self.focused_tab = self.last_by_space.get(id).copied();
    }

    pub fn focus_tab(&mut self, tab_id: u32) {
        self.focused_tab = Some(tab_id);
        if let Some(space) = self.selected_space.as_ref().or(self.shown_space.as_ref()) {
            self.last_by_space.insert(space.clone(), tab_id);
        }
        self.shown_tabs.retain(|id| *id != tab_id);
        self.shown_tabs.insert(0, tab_id);
        if let Some(old) = self.shown_tabs.get(256) {
            self.last_by_space.retain(|_, tab| tab != old);
            self.shown_tabs.truncate(256);
        }
    }

    pub fn bump(&mut self) {
        self.rev = self.rev.saturating_add(1).max(1);
    }

    /// Starts a poll and takes the place of the last one. After a lost connection
    /// the host may hold that one for a while; the page that came back must not wait.
    pub fn claim_poll(&mut self) -> u64 {
        self.poll += 1;
        self.poll
    }

    pub fn matches_scope(&self, scope: &AccessScope) -> bool {
        self.device_id == scope.device_id
            && self.grant_epoch == scope.grant_epoch
            && (scope.session_id.is_empty() || self.session_id == scope.session_id)
            && (scope.document_id.is_empty() || self.document_id == scope.document_id)
    }
}

pub type DocumentMap = Mutex<HashMap<String, RemoteDocument>>;

/// Evicts oldest explorer roots until `explorer_roots` holds at most
/// `MAX_EXPLORER_ROOTS_PER_DOC`, never touching roots with a live `explorer:*`
/// or `explorer:*:meta` subscription. Evicted ids are returned so the caller
/// can release relay demand for them.
pub fn evict_explorer_roots(doc: &mut RemoteDocument, order: &mut VecDeque<String>) -> Vec<String> {
    let subscribed: BTreeSet<String> = doc
        .subscriptions
        .iter()
        .filter_map(|t| {
            t.strip_prefix("explorer:")
                .map(|rest| rest.strip_suffix(":meta").unwrap_or(rest).to_string())
        })
        .collect();
    let mut evicted = Vec::new();
    let mut idx = 0;
    while doc.explorer_roots.len() > MAX_EXPLORER_ROOTS_PER_DOC && idx < order.len() {
        let id = order[idx].clone();
        if subscribed.contains(&id) || !doc.explorer_roots.contains_key(&id) {
            idx += 1;
            continue;
        }
        order.remove(idx);
        doc.explorer_roots.remove(&id);
        evicted.push(id);
    }
    evicted
}

pub fn mint_token() -> String {
    super::super::access::mint_document_nonce()
}

/// Global topics `/app/` may read besides the workspace: Settings and the
/// custom themes it lists.
pub const GLOBAL_APP_TOPICS: &[&str] = &["settings", "themes:custom"];

/// Legal scoped topics: `workspace`, `space:<id>`, `workers:<spaceId>`, `chat:<spaceId>`, `explorer:<rootId>`,
/// `explorer:<rootId>:meta`, and [`GLOBAL_APP_TOPICS`]. Anything else is
/// `invalid_topic`.
pub fn legal_topic(topic: &str) -> bool {
    if matches!(
        topic,
        "workspace"
            | "cli-decisions"
            | "control-requests"
            | super::super::super::agent_state::SUMMARY
    ) || GLOBAL_APP_TOPICS.contains(&topic)
    {
        return true;
    }
    if let Some(id) = topic
        .strip_prefix("space:")
        .or_else(|| topic.strip_prefix("workers:"))
        .or_else(|| topic.strip_prefix("chat:"))
    {
        return !id.is_empty() && !id.contains(':') && !id.contains('/');
    }
    if let Some(rest) = topic.strip_prefix("explorer:") {
        let root = rest.strip_suffix(":meta").unwrap_or(rest);
        return !root.is_empty() && !root.contains('/') && !root.contains(':');
    }
    if let Some(rest) = topic.strip_prefix("git:") {
        let repo = rest.strip_suffix(":files").unwrap_or(rest);
        return !repo.is_empty() && !repo.contains(':') && !repo.contains('/');
    }
    false
}

/// Whether this device may follow `workers:<space_id>`: the Space is granted
/// to it, as for `space:<id>`, and so is viewing its workers.
pub fn may_view_workers(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    scope: &AccessScope,
    space_id: &str,
) -> bool {
    scope.space_ids.contains(space_id)
        && devices
            .orchestration_grant(&scope.device_id, scope.grant_epoch, space_id)
            .is_some_and(|grant| grant.view)
}

#[cfg(test)]
pub fn topic_kind(topic: &str) -> &'static str {
    if topic == "workspace" {
        "workspace"
    } else if GLOBAL_APP_TOPICS.contains(&topic) {
        "global"
    } else if topic.starts_with("space:") {
        "space"
    } else if topic.starts_with("git:") {
        if topic.ends_with(":files") {
            "git-files"
        } else {
            "git"
        }
    } else if topic.ends_with(":meta") {
        "explorer-meta"
    } else {
        "explorer"
    }
}

/// `repoId` carried by a legal `git:<repoId>` or `git:<repoId>:files` topic.
pub fn git_topic_repo(topic: &str) -> &str {
    let rest = topic.strip_prefix("git:").unwrap_or("");
    rest.strip_suffix(":files").unwrap_or(rest)
}

/// Parses `{bootId, rev}` base stamps (contract decimal-string rev).
pub fn parse_base(base: &serde_json::Value) -> Result<(String, u64), AccessError> {
    let boot = base
        .get("bootId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing base.bootId"))?
        .to_string();
    let rev_raw = base
        .get("rev")
        .ok_or_else(|| AccessError::invalid_request("missing base.rev"))?;
    let rev = match rev_raw {
        serde_json::Value::String(s) => s
            .trim()
            .parse::<u64>()
            .map_err(|_| AccessError::invalid_request("invalid base.rev"))?,
        serde_json::Value::Number(n) => n
            .as_u64()
            .ok_or_else(|| AccessError::invalid_request("invalid base.rev"))?,
        _ => return Err(AccessError::invalid_request("invalid base.rev")),
    };
    Ok((boot, rev))
}

pub fn invalid_topic(topic: &str) -> AccessError {
    AccessError::new("invalid_topic", &format!("invalid topic: {topic}"))
}

pub fn stream_expired(message: &str) -> AccessError {
    AccessError::new("stream_expired", message)
}

pub const SCOPED_COMMANDS: &[&str] = &[
    "state_stream_open",
    "state_subscribe",
    "state_unsubscribe",
    "state_poll",
    "workspace_command",
    "workspace_pane",
    "orchestration_workers",
    "coordinator_chat",
    "agent_usage_snapshot",
    "agent_decision_respond",
    "agent_acknowledge",
    "control_page_turn",
    "host_detached",
    "host_stop_detached",
    "host_stop_all_detached",
    "host_reattach_detached",
    "mcp_config_diagnostics",
    "mcp_config_read",
    "mcp_config_save",
    "agent_install",
    "workspace_set_space_view",
    "workspace_leave_page",
    "workspace_path_open",
    "explorer_open",
    "explorer_set_expanded",
    "explorer_refresh",
    "explorer_set_preferences",
    "sys_resource_snapshot",
    "fs_read_file_scoped",
    "scm_open_scoped",
    "git_diff_scoped",
    // Local-only until scoped Space resolution is wired. Never relay a caller-supplied root.
    "task_worktree_inventory",
    "task_worktree_view",
    "task_worktree_action",
    "fs_list_dirs_scoped",
];

/// Canonical decimal-string rev for a poll `since` argument.
pub fn parse_since(args: &serde_json::Value) -> Result<u64, AccessError> {
    let raw = args
        .get("since")
        .ok_or_else(|| AccessError::invalid_request("missing since"))?;
    match raw {
        serde_json::Value::String(s) => s
            .trim()
            .parse::<u64>()
            .map_err(|_| AccessError::invalid_request("invalid since")),
        serde_json::Value::Number(n) => n
            .as_u64()
            .ok_or_else(|| AccessError::invalid_request("invalid since")),
        _ => Err(AccessError::invalid_request("invalid since")),
    }
}

/// Relay webview label for a scoped session (explorer owner identity).
pub fn relay_label(app: &tauri::AppHandle, scope: &AccessScope) -> Result<String, AccessError> {
    let state = app.state::<super::super::WebRemoteState>();
    let Some(relay) = state.relay_sessions() else {
        return Err(AccessError::workspace_unavailable("relay unavailable"));
    };
    relay.lookup_scoped(
        &scope.session_id,
        &scope.device_id,
        &scope.document_id,
        scope.grant_epoch,
    )
}

pub fn relay_webview(app: &tauri::AppHandle, label: &str) -> Result<tauri::Webview, AccessError> {
    let window = app
        .get_webview_window(label)
        .ok_or_else(|| AccessError::not_found("relay webview unavailable"))?;
    Ok(window.as_ref().clone())
}

#[cfg(test)]
mod tests;

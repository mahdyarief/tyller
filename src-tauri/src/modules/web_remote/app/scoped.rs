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

use super::super::access::{AccessError, AccessScope};
use super::super::super::fs::to_canon;
use super::super::super::workspace::WorkspaceEnv;
use tyller_workspace_core::workspace::Workspace as WorkspaceTrait;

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
    /// The tabs this page chose, the last one first.
    pub shown_tabs: Vec<u32>,
    /// This page already got a space of its own; it never gets a second one.
    pub own_space: bool,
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
            shown_tabs: Vec::new(),
            own_space: false,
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

    pub fn focus_tab(&mut self, tab_id: u32) {
        self.focused_tab = Some(tab_id);
        self.shown_tabs.retain(|id| *id != tab_id);
        self.shown_tabs.insert(0, tab_id);
        self.shown_tabs.truncate(256);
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
pub fn evict_explorer_roots(
    doc: &mut RemoteDocument,
    order: &mut VecDeque<String>,
) -> Vec<String> {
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

/// Legal scoped topics: `workspace`, `space:<id>`, `workers:<spaceId>`, `explorer:<rootId>`,
/// `explorer:<rootId>:meta`, and [`GLOBAL_APP_TOPICS`]. Anything else is
/// `invalid_topic`.
pub fn legal_topic(topic: &str) -> bool {
    if matches!(topic, "workspace" | "cli-decisions" | "control-requests" | super::super::super::agent_state::SUMMARY) || GLOBAL_APP_TOPICS.contains(&topic) {
        return true;
    }
    if let Some(id) = topic
        .strip_prefix("space:")
        .or_else(|| topic.strip_prefix("workers:"))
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

/// Confines `path` under a remote (non-local) root using the workspace
/// backend instead of the local file system. Absolute paths only, `..`
/// rejected, and the canonical result must stay inside `root_canonical`.
/// Missing paths are checked through their nearest existing ancestor.
pub fn confine_workspace(
    workspace: &dyn WorkspaceTrait,
    root_canonical: &Path,
    path: &str,
) -> Result<String, AccessError> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(AccessError::invalid_request("path must be absolute"));
    }
    if p.components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }

    // Canonicalize the path; when it does not exist yet, walk up to the
    // nearest existing ancestor and re-attach the missing tail.
    let canonical = match workspace.canonicalize(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut cur = PathBuf::from(path);
            let mut tail: Vec<std::ffi::OsString> = Vec::new();
            let mut resolved_ancestor: Option<String> = None;
            while !cur.as_os_str().is_empty() {
                match workspace.canonicalize(cur.to_string_lossy().as_ref()) {
                    Ok(c) => {
                        resolved_ancestor = Some(c);
                        break;
                    }
                    Err(e2) if e2.kind() == std::io::ErrorKind::NotFound => {
                        // There, but resolving to nothing: a dangling link, whose target may be outside.
                        if workspace.symlink_metadata(cur.to_string_lossy().as_ref()).is_ok() {
                            return Err(AccessError::invalid_request("path escapes explorer root"));
                        }
                        if let Some(name) = cur.file_name() {
                            tail.push(name.to_os_string());
                        }
                        if !cur.pop() {
                            break;
                        }
                    }
                    Err(_) => {
                        return Err(AccessError::invalid_request("path escapes explorer root"))
                    }
                }
            }
            let Some(anc) = resolved_ancestor else {
                return Err(AccessError::invalid_request("path escapes explorer root"));
            };
            let mut res = PathBuf::from(anc);
            for comp in tail.iter().rev() {
                res.push(comp);
            }
            res.to_string_lossy().into_owned()
        }
        Err(_) => return Err(AccessError::invalid_request("path escapes explorer root")),
    };
    if !Path::new(&canonical).starts_with(root_canonical) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }
    Ok(path.to_string())
}

/// Resolve the workspace a remote Explorer call should use for a space.
/// `None` or null means "inherit the space env"; an explicit value must
/// match the space env (including SSH host).
pub fn space_workspace(
    workspace: Option<WorkspaceEnv>,
    space_env: &WorkspaceEnv,
) -> Result<WorkspaceEnv, AccessError> {
    match workspace {
        None => Ok(space_env.clone()),
        Some(ws) if ws == *space_env => Ok(ws),
        Some(_) => Err(AccessError::denied("workspace does not match space")),
    }
}

/// Confines `path` under `root`: absolute paths only, `..` components
/// rejected, and canonical (symlink-resolved) result must stay inside the
/// canonical root. Returns the display path to hand to native explorer.
pub fn confine(root_display: &str, root_canonical: &Path, path: &str) -> Result<String, AccessError> {
    // On Windows a verbatim path hides `..` behind forward slashes.
    let clean = to_canon(path);
    let p = Path::new(&clean);
    if !p.is_absolute() {
        return Err(AccessError::invalid_request("path must be absolute"));
    }
    if p.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }

    // Display-level confinement (covers not-yet-existing descendants), before
    // anything on disk is asked about the path.
    let root_norm = to_canon(root_display);
    let root_norm = root_norm.trim_end_matches('/');
    if clean != root_norm && !clean.starts_with(&format!("{root_norm}/")) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }
    // Resolve the path component by component, following every symlink we
    // meet (including dangling ones) and capping the number of hops. The
    // final component may not exist yet (new file). Compare the resolved
    // path against the canonical root.
    #[derive(Clone)]
    enum Step {
        Root,
        Cur,
        Parent,
        Normal(String),
    }
    let mut result = PathBuf::new();
    let mut queue: Vec<Step> = p
        .components()
        .map(|c| match c {
            std::path::Component::RootDir => Step::Root,
            std::path::Component::CurDir => Step::Cur,
            std::path::Component::ParentDir => Step::Parent,
            std::path::Component::Normal(n) => Step::Normal(n.to_string_lossy().into_owned()),
            std::path::Component::Prefix(_) => Step::Normal(c.as_os_str().to_string_lossy().into_owned()),
        })
        .collect();
    let mut idx = 0usize;
    let mut hops = 0usize;
    while idx < queue.len() {
        let step = queue[idx].clone();
        idx += 1;
        match step {
            Step::Root => {
                // Keeps the drive on Windows.
                result.push("/");
            }
            Step::Cur => {}
            Step::Parent => {
                result.pop();
            }
            Step::Normal(name) => {
                result.push(&name);
                // A drive alone (`C:`) names the current folder, not an entry.
                if result.has_root() && result.is_symlink() {
                    hops += 1;
                    if hops > 64 {
                        return Err(AccessError::invalid_request("path escapes explorer root"));
                    }
                    let link = std::fs::read_link(&result)
                        .map_err(|_| AccessError::invalid_request("path escapes explorer root"))?;
                    result.pop();
                    let base = result.clone();
                    let target = if link.is_absolute() {
                        link
                    } else {
                        base.join(link)
                    };
                    let new_steps: Vec<Step> = target
                        .components()
                        .map(|c| match c {
                            std::path::Component::RootDir => Step::Root,
                            std::path::Component::CurDir => Step::Cur,
                            std::path::Component::ParentDir => Step::Parent,
                            std::path::Component::Normal(n) => Step::Normal(n.to_string_lossy().into_owned()),
                            std::path::Component::Prefix(_) => {
                                Step::Normal(c.as_os_str().to_string_lossy().into_owned())
                            }
                        })
                        .collect();
                    for (i, st) in new_steps.into_iter().enumerate() {
                        queue.insert(idx + i, st);
                    }
                }
            }
        }
    }
    // The root is verbatim there, and case and short names do not matter.
    #[cfg(windows)]
    let result = crate::modules::workspace::canonical_or_resolved(&result);
    if !result.starts_with(root_canonical) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }
    Ok(path.to_string())
}

/// Parses `{bootId, rev}` base stamps (contract decimal-string rev).
pub fn parse_base(base: &serde_json::Value) -> Result<(String, u64), AccessError> {
    let boot = base
        .get("bootId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing base.bootId"))?
        .to_string();
    let rev_raw = base.get("rev").ok_or_else(|| AccessError::invalid_request("missing base.rev"))?;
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
    "agent_usage_snapshot",
    "agent_decision_respond",
    "agent_acknowledge",
    "control_page_turn",
    "host_detached",
    "host_stop_detached",
    "host_stop_all_detached",
    "host_reattach_detached",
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
pub fn relay_label(
    app: &tauri::AppHandle,
    scope: &AccessScope,
) -> Result<String, AccessError> {
    let state = app.state::<super::super::WebRemoteState>();
    let Some(relay) = state.relay_sessions() else {
        return Err(AccessError::workspace_unavailable("relay unavailable"));
    };
    relay
        .lookup_scoped(&scope.session_id, &scope.device_id, &scope.document_id, scope.grant_epoch)

}

pub fn relay_webview(
    app: &tauri::AppHandle,
    label: &str,
) -> Result<tauri::Webview, AccessError> {
    let window = app
        .get_webview_window(label)
        .ok_or_else(|| AccessError::not_found("relay webview unavailable"))?;
    Ok(window.as_ref().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confine_workspace_allows_inside_root_and_rejects_escapes() {
        use std::fs;
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("file.txt");
        fs::write(&file, "x").unwrap();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("linkout")).unwrap();
            std::os::unix::fs::symlink(dir.path().join("nowhere"), root.join("dangling")).unwrap();
        }

        let ws = tyller_workspace_core::host::HostWorkspace::new(WorkspaceEnv::Local);
        let root_canon = ws.canonicalize(root.to_str().unwrap()).unwrap();
        let root_path = std::path::Path::new(&root_canon);

        // inside root accepted
        assert!(confine_workspace(&ws, root_path, &file.to_string_lossy()).is_ok());
        // root itself accepted
        assert!(confine_workspace(&ws, root_path, &root.to_string_lossy()).is_ok());
        // missing file inside root accepted (ancestor exists)
        let missing = root.join("new.txt");
        assert!(confine_workspace(&ws, root_path, &missing.to_string_lossy()).is_ok());
        // symlink out rejected
        #[cfg(unix)]
        for link in ["linkout", "dangling", "dangling/new.txt"] {
            assert!(confine_workspace(&ws, root_path, &root.join(link).to_string_lossy()).is_err(), "{link}");
        }
        // outside root rejected
        assert!(confine_workspace(&ws, root_path, &outside.to_string_lossy()).is_err());
        // .. rejected
        assert!(confine_workspace(&ws, root_path, &format!("{}/../outside.txt", root.display())).is_err());
        // not absolute rejected
        assert!(confine_workspace(&ws, root_path, "relative.txt").is_err());
        // an unreachable server is refused, even for a path inside the root
        let offline = tyller_workspace_core::unavailable::Unavailable::new(WorkspaceEnv::Local, "offline");
        assert!(confine_workspace(&offline, root_path, &file.to_string_lossy()).is_err());
        // a root opened through a symlink is accepted
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            assert!(confine_workspace(&ws, root_path, &alias.join("file.txt").to_string_lossy()).is_ok());
        }
    }

    #[test]
    fn space_workspace_matches_env_and_rejects_mismatch() {
        let ssh: WorkspaceEnv = serde_json::from_str(r#"{"kind":"ssh","host":"a"}"#).unwrap();
        let ssh_other: WorkspaceEnv = serde_json::from_str(r#"{"kind":"ssh","host":"b"}"#).unwrap();
        // None/null inherits space env
        assert_eq!(space_workspace(None, &ssh).unwrap(), ssh);
        // matching workspace accepted
        assert_eq!(space_workspace(Some(ssh.clone()), &ssh).unwrap(), ssh);
        // local for ssh space rejected
        assert!(space_workspace(Some(WorkspaceEnv::Local), &ssh).is_err());
        // different host rejected
        assert!(space_workspace(Some(ssh_other), &ssh).is_err());
    }

    #[test]
    fn workers_topic_needs_the_space_and_its_view_grant() {
        use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};
        let state = crate::modules::web_remote::WebRemoteState::default();
        let devices = state.devices();
        let spaces: std::collections::BTreeSet<String> = ["a".into(), "b".into()].into();
        let app_only = Grant { app: true, ..Default::default() };
        let (device, _) = devices.add_with_grant_and_spaces("browser", app_only, spaces.clone());
        let epoch = || devices.inventory()[0].grant_epoch;
        let scope = || AccessScope {
            device_id: device.id.clone(),
            grant_epoch: epoch(),
            space_ids: spaces.clone(),
            session_id: "session".into(),
            document_id: "document".into(),
            tab: "tab".into(),
        };
        // App is full access: every assigned Space shows workers until switched off.
        assert!(may_view_workers(&devices, &scope(), "a"));
        assert!(may_view_workers(&devices, &scope(), "b"));
        let view = OrchestrationGrant { view: true, ..Default::default() };
        devices
            .set_orchestration_grant(&device.id, epoch(), "b", OrchestrationGrant::default())
            .unwrap();
        devices.set_orchestration_grant(&device.id, epoch(), "a", view).unwrap();
        let subscribed = scope();
        assert!(may_view_workers(&devices, &subscribed, "a"));
        assert!(!may_view_workers(&devices, &subscribed, "b"), "switched off");
        let elsewhere = AccessScope { space_ids: ["b".into()].into(), ..scope() };
        assert!(!may_view_workers(&devices, &elsewhere, "a"), "Space not granted");
        // Revoked while subscribed: the same check runs again for every frame.
        devices
            .set_orchestration_grant(&device.id, epoch(), "a", OrchestrationGrant::default())
            .unwrap();
        assert!(!may_view_workers(&devices, &subscribed, "a"));
        assert!(!may_view_workers(&devices, &scope(), "a"));

        // Full access needs no grant, except where the desktop switched it off.
        let (watcher, _) = devices.add_with_grant_and_spaces("watch", Grant::default(), spaces.clone());
        assert!(devices.update(&watcher.id, Grant::ALL));
        let watcher_scope = || AccessScope {
            device_id: watcher.id.clone(),
            grant_epoch: devices
                .inventory()
                .into_iter()
                .find(|entry| entry.id == watcher.id)
                .unwrap()
                .grant_epoch,
            space_ids: spaces.clone(),
            session_id: "session".into(),
            document_id: "document".into(),
            tab: "tab".into(),
        };
        let current = watcher_scope();
        devices
            .set_orchestration_grant(&watcher.id, current.grant_epoch, "a", OrchestrationGrant::default())
            .unwrap();
        let after = watcher_scope();
        assert!(may_view_workers(&devices, &after, "b"));
        assert!(!may_view_workers(&devices, &after, "a"), "switched off");
        assert!(devices.update(&watcher.id, Grant { app: false, ..Grant::ALL }));
        assert!(!may_view_workers(&devices, &watcher_scope(), "b"), "revoked while connected");
    }

    #[test]
    fn topics_are_exactly_the_legal_forms() {
        assert!(legal_topic("workspace"));
        assert!(legal_topic("space:default"));
        assert!(legal_topic("workers:default"));
        assert!(!legal_topic("workers:"));
        assert!(!legal_topic("workers:a:b"));
        assert!(!legal_topic("workers:a/b"));
        assert!(legal_topic("explorer:7"));
        assert!(legal_topic("explorer:7:meta"));
        assert!(legal_topic("settings"));
        assert!(legal_topic("themes:custom"));
        assert!(!legal_topic("settings:other"));
        assert!(!legal_topic("settings:assistant-library"));
        assert!(!legal_topic("agents"));
        assert!(legal_topic("agents:summary"));
        assert!(legal_topic("cli-decisions"));
        assert!(legal_topic("control-requests"));
        assert!(!legal_topic("control-requests:main"));
        assert!(!legal_topic("cli-decisions:main"));
        assert!(!legal_topic("space:"));
        assert!(!legal_topic("explorer:"));
        // Built-in assistant streams are gone: neither valid nor empty suffixes.
        assert!(!legal_topic("workspace-diff:3"));
        assert!(!legal_topic("workspace-diff:"));
        assert!(!legal_topic("workspace-diff:abc"));
        assert!(!legal_topic("workspace-diff:3:extra"));
        assert!(!legal_topic("ai:turn"));
        assert!(!legal_topic("ai:turn:"));
        assert!(!legal_topic("ai:turn:1"));
        assert!(!legal_topic("ai:turn:abc"));
        assert!(!legal_topic("ai:turn:1:extra"));
    }

    #[test]
    fn confinement_rejects_escape_and_parent() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let root_s = root.to_string_lossy().into_owned();
        let inside = root.join("sub");
        assert!(confine(&root_s, &root, inside.to_str().unwrap()).is_ok());
        assert!(confine(&root_s, &root, "/etc/passwd").is_err());
        assert!(confine(&root_s, &root, "../escape").is_err());
        assert!(confine(&root_s, &root, "relative").is_err());
        assert!(confine(&root_s, &root, &format!("{root_s}/../escape")).is_err());
        // The spelling the pages get, which on Windows is not the canonical one.
        let shown = to_canon(&root);
        assert!(confine(&shown, &root, &format!("{shown}/sub")).is_ok());
        assert!(confine(&shown, &root, &format!("{shown}/a/../../b")).is_err());
        assert!(confine(&shown, &root, &format!("{shown}-other")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn confinement_rejects_dangling_symlink_escape() {
        let root = std::env::temp_dir().join(format!("tyller-confine-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let link = root.join("escape-link");
        let _ = std::fs::remove_file(&link);
        let _ = std::os::unix::fs::symlink("/etc/does-not-exist", &link);
        let root_s = root.to_string_lossy().into_owned();
        let root_canon = std::fs::canonicalize(&root).unwrap();
        assert!(confine(&root_s, &root_canon, link.to_str().unwrap()).is_err());
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir(&root);
    }

    #[cfg(unix)]
    #[test]
    fn confinement_accepts_valid_symlink_inside_root_opened_via_alias() {
        let base = std::env::temp_dir().join(format!("tyller-confine-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.txt"), b"x").unwrap();
        let ok = real.join("ok");
        let _ = std::fs::remove_file(&ok);
        std::os::unix::fs::symlink(real.join("a.txt"), &ok).unwrap();
        let alias = base.join("alias");
        let _ = std::fs::remove_file(&alias);
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let root_canon = std::fs::canonicalize(&real).unwrap();
        let root_display = alias.to_string_lossy().into_owned();
        let path = alias.join("ok").to_string_lossy().into_owned();
        assert!(confine(&root_display, &root_canon, &path).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn confinement_rejects_dangling_symlink_through_symlinked_outside_folder() {
        let base = std::env::temp_dir().join(format!("tyller-confine-chain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let out = base.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let sub = real.join("sub");
        let _ = std::fs::remove_file(&sub);
        std::os::unix::fs::symlink(base.join("out"), &sub).unwrap();
        let via = real.join("via");
        let _ = std::fs::remove_file(&via);
        std::os::unix::fs::symlink("sub/missing", &via).unwrap();
        let root_canon = std::fs::canonicalize(&real).unwrap();
        let root_display = real.to_string_lossy().into_owned();
        let path = via.to_string_lossy().into_owned();
        assert!(confine(&root_display, &root_canon, &path).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn confinement_accepts_valid_symlink() {
        let base = std::env::temp_dir().join(format!("tyller-confine-valid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.txt"), b"x").unwrap();
        let link = real.join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(real.join("a.txt"), &link).unwrap();
        let root_canon = std::fs::canonicalize(&real).unwrap();
        let root_display = real.to_string_lossy().into_owned();
        let path = link.to_string_lossy().into_owned();
        assert!(confine(&root_display, &root_canon, &path).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn doc() -> RemoteDocument {
        let scope = AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "sess".into(),
            document_id: "doc".into(),
            grant_epoch: 1,
            space_ids: BTreeSet::new(),
        };
        RemoteDocument::new(&scope)
    }

    #[test]
    fn a_page_that_comes_back_polls_at_once_and_replaces_its_lost_poll() {
        let mut doc = doc();
        let lost = doc.claim_poll();
        let next = doc.claim_poll();
        assert_ne!(doc.poll, lost);
        assert_eq!(doc.poll, next);
    }

    fn add_root(doc: &mut RemoteDocument, id: &str) {
        doc.explorer_order.push_back(id.to_string());
        doc.explorer_roots.insert(
            id.to_string(),
            ExplorerRootRec {
                space_id: "sp-1".into(),
                canonical: PathBuf::from("/tmp"),
                display: "/tmp".into(),
            },
        );
    }

    #[test]
    fn evict_keeps_subscribed_roots() {
        let mut doc = doc();
        for i in 0..MAX_EXPLORER_ROOTS_PER_DOC {
            add_root(&mut doc, &format!("r{i}"));
        }
        doc.subscriptions.insert("explorer:r0:meta".into());
        doc.subscriptions.insert("explorer:r1".into());
        add_root(&mut doc, "extra");
        let mut order = std::mem::take(&mut doc.explorer_order);
        let evicted = evict_explorer_roots(&mut doc, &mut order);
        doc.explorer_order = order;
        assert_eq!(evicted, vec!["r2".to_string()]);
        assert!(doc.explorer_roots.contains_key("r0"));
        assert!(doc.explorer_roots.contains_key("r1"));
        assert!(!doc.explorer_roots.contains_key("r2"));
        assert!(doc.explorer_roots.contains_key("extra"));
        assert!(doc.explorer_roots.len() <= MAX_EXPLORER_ROOTS_PER_DOC);
    }

    #[test]
    fn evict_drops_unsubscribed_oldest_first() {
        let mut doc = doc();
        for i in 0..MAX_EXPLORER_ROOTS_PER_DOC {
            add_root(&mut doc, &format!("r{i}"));
        }
        add_root(&mut doc, "n1");
        add_root(&mut doc, "n2");
        let mut order = std::mem::take(&mut doc.explorer_order);
        let evicted = evict_explorer_roots(&mut doc, &mut order);
        assert_eq!(evicted, vec!["r0".to_string(), "r1".to_string()]);
        assert_eq!(order.len(), MAX_EXPLORER_ROOTS_PER_DOC);
    }

    #[test]
    fn unsubscribe_keeps_the_root_record() {
        // A remount re-subscribes `explorer:<id>[(:meta)]` without reopening;
        // unsubscribe only drops the topic, never the owned root.
        let mut doc = doc();
        add_root(&mut doc, "7");
        doc.subscriptions.insert("explorer:7".into());
        doc.subscriptions.insert("explorer:7:meta".into());
        doc.subscriptions.remove("explorer:7:meta");
        assert!(doc.explorer_roots.contains_key("7"));
        assert!(doc.subscriptions.contains("explorer:7"));
        doc.subscriptions.remove("explorer:7");
        assert!(doc.explorer_roots.contains_key("7"), "record survives unsubscribe");
        doc.subscriptions.insert("explorer:7:meta".into());
        assert!(legal_topic("explorer:7:meta"));
    }

    #[test]
    fn legal_topic_git_forms() {
        assert!(legal_topic("git:abc123"));
        assert!(legal_topic("git:abc123:files"));
        assert!(!legal_topic("git:"));
        assert!(!legal_topic("git::files"));
        assert!(!legal_topic("git:a:b"));
        assert!(!legal_topic("git:a/b"));
        assert_eq!(topic_kind("git:abc123"), "git");
        assert_eq!(topic_kind("git:abc123:files"), "git-files");
        assert_eq!(git_topic_repo("git:abc123:files"), "abc123");
        assert_eq!(git_topic_repo("git:abc123"), "abc123");
    }

    #[test]
    fn app_grant_opens_mutating_git_space_limits_hold() {
        use crate::modules::scm::repo_allowed_by_granted_roots;
        // Production confinement (used by scm_open for remote tokens): inside
        // granted root is allowed, outside is rejected, empty roots fail closed.
        let root = std::env::temp_dir().join("scoped-space-limit-test");
        std::fs::create_dir_all(&root).unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        let display = canon.to_string_lossy().to_string();
        let roots = vec![(display.clone(), canon.clone())];
        let inside = format!("{}/repo", display);
        assert!(repo_allowed_by_granted_roots(&roots, &inside));
        assert!(!repo_allowed_by_granted_roots(&roots, "/definitely/not/granted"));
        let empty: Vec<(String, std::path::PathBuf)> = vec![];
        assert!(!repo_allowed_by_granted_roots(&empty, &inside));
        // confine itself rejects escape outside a granted root.
        assert!(confine(&display, &canon, "/definitely/not/granted").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn confine_checks_nearest_existing_ancestor_for_missing_file() {
        let root = tempfile::tempdir().unwrap();
        let root_canon = std::fs::canonicalize(root.path()).unwrap();
        let display = root_canon.to_string_lossy().into_owned();
        // Missing file under a real parent passes.
        let missing = root_canon.join("src").join("gone.rs");
        std::fs::create_dir_all(root_canon.join("src")).unwrap();
        assert!(confine(&display, &root_canon, missing.to_str().unwrap()).is_ok());
        // Missing file whose existing ancestor is a symlink escaping is refused.
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let link = root_canon.join("escape");
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            let bad = link.join("new.txt");
            assert!(confine(&display, &root_canon, bad.to_str().unwrap()).is_err());
        }
    }

    #[test]
    fn base_parses_decimal_string_rev() {
        let (boot, rev) = parse_base(&serde_json::json!({"bootId":"B","rev":"12"})).unwrap();
        assert_eq!(boot, "B");
        assert_eq!(rev, 12);
        assert!(parse_base(&serde_json::json!({"bootId":"B","rev":"x"})).is_err());
    }
}

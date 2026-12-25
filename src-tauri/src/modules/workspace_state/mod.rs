use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

use tauri::{AppHandle, Manager, Webview};
use tyller_state::settings_store::SettingsStore;
use tyller_state::workspace::close::{CloseOutcome, ClosePlan, ClosePolicy, CloseTarget};
use tyller_state::workspace::pane::PaneAction;
use tyller_state::workspace::persistence::{self, BootOptions, WORKSPACE_STORE_NAME};
use tyller_state::workspace::{
    BootId, DurableSpaceId, HostId, LifecycleError, OpenTab, PaneKey, PaneProjection, PaneStatus,
    SessionId,
    SpaceMeta, Stamp, TabId, TabKind, Target, Workspace,
    WorkspaceCommand, WorkspaceEnv,
};

use crate::modules::web_remote::access::{AccessError, AccessScope};
use crate::modules::web_remote::tabs::{
    RemotePane, RemoteTab, RemoteTabEntry, RemoteWorkspace,
};
use crate::modules::pty::hosted_client::{HostedShells, HOSTED_HOST};
use crate::modules::{fs, pty::PtyState, state_stream::StateStream, workspace};
use crate::{LaunchInbox, LaunchOwner};

const DEBOUNCE: Duration = Duration::from_secs(3);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(30);

struct Session {
    model: Workspace,
    path: PathBuf,
    pending_plans: std::collections::HashMap<String, ClosePlan>,
    generation: u64,
    saved: u64,
    deadline: Instant,
    scheduled: bool,
    /// Revision stamp, separate from `generation`/`saved` (autosave
    /// counters). Bumped once per accepted changed transaction; never on
    /// reads, no-ops, rejects, or flush.
    stamp: Stamp,
    /// Lowest stamp an open-view spawn may still base on after an
    /// orchestration toggle; None means no grace range.
    pty_base: Option<Stamp>,
}

struct Inner {
    session: Mutex<Option<Session>>,
    last_write: Mutex<Option<Vec<u8>>>,
    /// Id and root of every Space in the saved file.
    saved_spaces: Mutex<Vec<(String, String)>>,
    invalidation: watch::Sender<u64>,
}

impl Default for Inner {
    fn default() -> Self {
        let (invalidation, _rx) = watch::channel(0u64);
        Self {
            session: Mutex::new(None),
            last_write: Mutex::new(None),
            saved_spaces: Mutex::default(),
            invalidation,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct WorkspaceService(Arc<Inner>);

fn env_key(env: &WorkspaceEnv) -> RemoteWorkspace {
    match env {
        WorkspaceEnv::Local => RemoteWorkspace {
            key: "local".into(),
            label: "Local".into(),
        },
        WorkspaceEnv::Wsl { distro } => RemoteWorkspace {
            key: format!("wsl:{distro}"),
            label: format!("WSL: {distro}"),
        },
        WorkspaceEnv::Ssh { host } => RemoteWorkspace {
            key: format!("ssh:{host}"),
            label: format!("SSH: {host}"),
        },
    }
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

impl Session {
    fn publish(&mut self, stream: &StateStream, ids: &[String]) -> bool {
        let mut view = self.model.view();
        view.stamp = Some(self.stamp.clone());
        let mut panes = Vec::new();
        for space in self.model.spaces().iter() {
            for tab in &space.tabs {
                let TabKind::Terminal(terminal) = &tab.kind else {
                    continue;
                };
                collect_pane_projections(
                    space.meta.id.as_str(),
                    tab.id,
                    &terminal.tree,
                    &mut panes,
                );
            }
        }
        view.panes = panes;
        let mut updates = vec![("workspace".into(), Some(serde_json::json!(view)))];
        updates.extend(ids.iter().map(|id| {
            (
                format!("space:{id}"),
                self.model
                    .space_view(id)
                    .map(|view| serde_json::json!(view)),
            )
        }));

        stream.replace_topics(updates)
    }
}

/// Canonical bytes of exactly what `publish` would emit (workspace view
/// without stamp, pane projections, every space view),
/// so split/resize/cwd-only changes are not missed by the stamp gate.
/// Delta topics are derived from this at publish time; comparing here
/// keeps overflow pre-check before any mutation.
fn view_bytes(model: &Workspace) -> Vec<u8> {
    let mut view = model.view();
    view.stamp = None;
    let mut panes = Vec::new();
    for space in model.spaces().iter() {
        for tab in &space.tabs {
            let TabKind::Terminal(terminal) = &tab.kind else { continue };
            collect_pane_projections(space.meta.id.as_str(), tab.id, &terminal.tree, &mut panes);
        }
    }
    view.panes = panes;
    let spaces: Vec<_> = model.spaces().iter().map(|s| s.meta.id.as_str()).collect();
    serde_json::to_vec(&(view, spaces.iter().map(|id| model.space_view(id)).collect::<Vec<_>>())).unwrap_or_default()
}

/// Sole writer for a leaf's durable `session:{agent,sessionId}` identity
/// (pty_id-keyed). Returns true when the identity changed.
fn set_leaf_session_in(model: &mut Workspace, pty_id: u32, value: Option<tyller_state::workspace::AgentSessionRef>) -> bool {
    fn walk(node: &mut tyller_state::workspace::PaneNode, pty_id: u32, value: &Option<tyller_state::workspace::AgentSessionRef>) -> bool {
        match node {
            tyller_state::workspace::PaneNode::Leaf { pty_id: pid, session, .. } if *pid == Some(pty_id) => {
                if session == value { return true }
                *session = value.clone();
                true
            }
            tyller_state::workspace::PaneNode::Leaf { .. } => false,
            tyller_state::workspace::PaneNode::Split { children, .. } => children.iter_mut().any(|c| walk(c, pty_id, value)),
        }
    }
    model.spaces_mut().iter_mut().flat_map(|s| &mut s.tabs).any(|tab| {
        if let TabKind::Terminal(term) = &mut tab.kind { walk(&mut term.tree, pty_id, &value) } else { false }
    })
}

/// Read a leaf's durable session id by pty_id (None when unwritten).
fn leaf_ref_in(
    model: &Workspace,
    pty_id: u32,
) -> Option<tyller_state::workspace::AgentSessionRef> {
    fn walk(
        node: &tyller_state::workspace::PaneNode,
        pty_id: u32,
    ) -> Option<tyller_state::workspace::AgentSessionRef> {
        match node {
            tyller_state::workspace::PaneNode::Leaf {
                pty_id: pid,
                session,
                ..
            } => (*pid == Some(pty_id)).then(|| session.clone()).flatten(),
            tyller_state::workspace::PaneNode::Split { children, .. } => {
                children.iter().find_map(|c| walk(c, pty_id))
            }
        }
    }
    model.spaces().iter().flat_map(|s| &s.tabs).find_map(|tab| match &tab.kind {
        TabKind::Terminal(term) => walk(&term.tree, pty_id),
        _ => None,
    })
}

fn leaf_session_id_in(model: &Workspace, pty_id: u32) -> Option<String> {
    fn walk(node: &tyller_state::workspace::PaneNode, pty_id: u32) -> Option<String> {
        match node {
            tyller_state::workspace::PaneNode::Leaf { pty_id: pid, session, .. } => (*pid == Some(pty_id)).then(|| session.as_ref().map(|s| s.session_id.clone())).flatten(),
            tyller_state::workspace::PaneNode::Split { children, .. } => children.iter().find_map(|c| walk(c, pty_id)),
        }
    }
    model.spaces().iter().flat_map(|s| &s.tabs).find_map(|tab| match &tab.kind {
        TabKind::Terminal(term) => walk(&term.tree, pty_id),
        _ => None,
    })
}

impl Session {
    fn commit_publish(
        &mut self,
        stream: &StateStream,
        ids: &[String],
        before: &[u8],
    ) -> Result<bool, String> {
        let changed = view_bytes(&self.model) != before;
        if !changed {
            return Ok(false);
        }
        // overflow check before mutation of stamp: bumped() errors on max
        let _next = self
            .stamp
            .bumped()
            .map_err(|e| LifecycleError::invalid(e.message).to_string())?;
        bump_stamp(self)?;
        self.publish(stream, ids);
        Ok(true)
    }

    fn commit_orchestration(
        &mut self,
        stream: &StateStream,
        ids: &[String],
        before: &[u8],
    ) -> Result<bool, String> {
        // Only toggles preserve the terminal's spawn context. Every other
        // change invalidates this range via bump_stamp.
        let earliest = self.pty_base.as_ref().unwrap_or(&self.stamp).clone();
        let changed = self.commit_publish(stream, ids, before)?;
        if changed {
            self.pty_base = Some(earliest);
        }
        Ok(changed)
    }
}

fn write_workspace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("missing workspace directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    fs::file::write_atomic(path, bytes).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    {
        // The store's app-data directory may itself have just been created.
        // Sync both entries on every write so failed syncs remain retryable.
        sync_directory(parent).map_err(|e| e.to_string())?;
        if let Some(ancestor) = parent.parent() {
            sync_directory(ancestor).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn sync_directory(path: &Path) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

impl WorkspaceService {
    pub(crate) fn subscribe_invalidation(&self) -> watch::Receiver<u64> {
        self.0.invalidation.subscribe()
    }

    pub(crate) fn notify_invalidated(&self) {
        self.0.invalidation.send_modify(|version| *version += 1);
    }

    /// Sanitized space meta for remote projections: no SSH host labels,
    /// returnTo or legacy host metadata. The menu needs the current view.
    fn scoped_space_json(meta: &SpaceMeta) -> serde_json::Value {
        let mut env = serde_json::to_value(&meta.env).unwrap_or(serde_json::json!({"kind":"local"}));
        if meta.env.is_ssh() {
            // Omit host label; kind alone carries the remote nature.
            env = serde_json::json!({"kind":"ssh"});
        }
        let mut out = serde_json::json!({
            "id": meta.id,
            "name": meta.name,
            "root": meta.root,
            "env": env,
            "createdAt": meta.created_at,
            "updatedAt": meta.updated_at,
        });
        if let Some(view) = &meta.view {
            out["view"] = serde_json::json!(view);
        }
        if let Some(color) = meta.color {
            out["color"] = serde_json::json!(color);
        }
        out
    }

    /// Scoped `workspace` topic projection. Selection is session-local:
    /// `selected_space` wins when granted+live, else the global active
    /// space when granted, else the first granted space; spaces shown in the
    /// page `label` go before all others. Never mutates the global activeId.
    pub(crate) fn remote_workspace_view(
        &self,
        scope: &AccessScope,
        devices: &super::web_remote::devices::DeviceStore,
        selected_space: Option<&str>,
        label: Option<&str>,
    ) -> Result<serde_json::Value, AccessError> {
        self.with_session_access(|session| {
            let stamp = session.stamp.clone();
            let allowed: Vec<&SpaceMeta> = session
                .model
                .spaces()
                .iter()
                .map(|space| &space.meta)
                .filter(|meta| scope.space_ids.contains(&meta.id))
                .collect();
            if allowed.is_empty() {
                return Err(AccessError::unassigned());
            }
            let pick = |spaces: &[&SpaceMeta]| {
                selected_space
                    .into_iter()
                    .chain(session.model.active_id())
                    .find(|id| spaces.iter().any(|m| m.id.as_str() == *id))
                    .or_else(|| spaces.first().map(|m| m.id.as_str()))
                    .map(str::to_string)
            };
            let hosted: Vec<&SpaceMeta> =
                allowed.iter().copied().filter(|m| Some(m.window()) == label).collect();
            let active_id = pick(&hosted).or_else(|| pick(&allowed));
            let allowed_ids: std::collections::HashSet<&str> =
                allowed.iter().map(|m| m.id.as_str()).collect();
            let space_mru: Vec<String> = session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.to_string())
                .filter(|id| allowed_ids.contains(id.as_str()))
                .collect();
            // Order MRU: active first, then model space order.
            let mut ordered_mru = space_mru;
            if let Some(active) = &active_id {
                ordered_mru.retain(|id| id != active);
                ordered_mru.insert(0, active.clone());
            }
            Ok(serde_json::json!({
                "spaces": allowed.iter().map(|meta| {
                    let mut value = Self::scoped_space_json(meta);
                    if let Some(grant) = devices.orchestration_grant(
                        &scope.device_id, scope.grant_epoch, &meta.id,
                    ).filter(|g| g.view || g.manage) {
                        value["orchestration"] = serde_json::json!(meta.orchestration.unwrap_or_default());
                        value["orchestrationManage"] = grant.manage.into();
                    }
                    value
                }).collect::<Vec<_>>(),
                "activeId": active_id,
                "spaceMru": ordered_mru,
                "stamp": stamp,
            }))
        })
    }

    /// Scoped `space:<id>` topic projection: the tabs [`remote_visible`]
    /// lets `/app/` see, session-local focused tab when supplied.
    pub(crate) fn remote_space_view(
        &self,
        scope: &AccessScope,
        space_id: &str,
        focused_tab: Option<u32>,
    ) -> Result<serde_json::Value, AccessError> {
        self.remote_page_view(scope, space_id, focused_tab, &[])
    }

    /// [`Self::remote_space_view`] for a page that showed the tabs in `shown`, the last
    /// one first. When its tab is gone, the main tab that comes up next does so with the
    /// sub tab this page had there, not the one of the desktop.
    pub(crate) fn remote_page_view(
        &self,
        scope: &AccessScope,
        space_id: &str,
        focused_tab: Option<u32>,
        shown: &[u32],
    ) -> Result<serde_json::Value, AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("No such space."));
        }
        let result = self.with_session_access(|session| {
            let space = session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id.as_str() == space_id)
                .ok_or_else(|| AccessError::not_found("No such space."))?;
            let tabs: Vec<serde_json::Value> = space
                .tabs
                .iter()
                .filter(|tab| remote_visible(&tab.kind))
                .map(|tab| serde_json::json!(tab))
                .collect();
            let tab_ids: Vec<u32> = space
                .tabs
                .iter()
                .filter(|tab| remote_visible(&tab.kind))
                .map(|tab| tab.id)
                .collect();
            let active_tab_id = focused_tab.filter(|id| tab_ids.contains(id)).or_else(|| {
                let next = space
                    .active_tab_id
                    .filter(|id| tab_ids.contains(id))
                    .or_else(|| tab_ids.first().copied())?;
                let own = space.main_tab_members(next);
                let before = |id: &&u32| own.contains(id) && tab_ids.contains(id);
                Some(shown.iter().find(before).copied().unwrap_or(next))
            });
            let tab_mru: Vec<u32> = {
                let mut mru: Vec<u32> = space
                    .tab_mru
                    .iter()
                    .copied()
                    .filter(|id| tab_ids.contains(id))
                    .collect();
                for id in &tab_ids {
                    if !mru.contains(id) {
                        mru.push(*id);
                    }
                }
                mru
            };
            let mut view = serde_json::json!({
                "tabs": tabs,
                "activeTabId": active_tab_id,
                "tabMru": tab_mru,
            });
            let groups = space.groups(&tab_ids, active_tab_id);
            if !groups.is_empty() {
                view["tabGroups"] = serde_json::json!(groups);
            }
            Ok(view)
        });
        match result {
            Ok(value) => Ok(value),
            Err(error) => Err(error),
        }
    }

    /// Current workspace stamp for scoped base checks.
    pub(crate) fn remote_stamp(&self) -> Result<Stamp, AccessError> {
        self.with_session_access(|session| Ok(session.stamp.clone()))
    }

    /// Live metadata for one granted space (explorer confinement anchor).
    pub(crate) fn remote_space_meta(
        &self,
        space_id: &str,
    ) -> Result<Option<SpaceMeta>, AccessError> {
        self.with_session_access(|session| {
            Ok(session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id.as_str() == space_id)
                .map(|space| space.meta.clone()))
        })
    }

    pub(crate) fn remote_inventory(&self) -> Result<Vec<SpaceMeta>, String> {
        self.with_session(|session| {
            Ok(session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.clone())
                .collect())
        })
    }

    /// Scoped monitor snapshot: real space names/colors, env, tab titles,
    /// modes, cwd and pane projections in one workspace-lock capture.
    pub(crate) fn remote_snapshot(
        &self,
        scope: &AccessScope,
    ) -> Result<(Stamp, Vec<RemoteTabEntry>, HashSet<TabId>), AccessError> {
        self.with_session(|session| {
            session
                .model
                .ensure_pane_ids()
                .map_err(|e| format!("{e:?}"))?;
            let mut entries = Vec::new();
            let mut private_tabs = HashSet::new();
            for space in session.model.spaces() {
                if !scope.space_ids.contains(&space.meta.id) {
                    continue;
                }
                let workspace = env_key(&space.meta.env);
                for tab in &space.tabs {
                    let (kind, title, mode, cwd, panes) = match &tab.kind {
                        // Private tabs show here too, as in React (owner, 2026-12-17).
                        TabKind::Terminal(terminal) => {
                            if terminal.private {
                                private_tabs.insert(tab.id);
                            }
                            let mut panes = Vec::new();
                            collect_remote_panes(
                                &terminal.tree,
                                terminal.active_leaf_id,
                                &terminal.cwd,
                                &space.meta.root,
                                &mut panes,
                            );
                            let active_cwd = panes
                                .iter()
                                .find(|(active, _, _)| *active)
                                .and_then(|(_, cwd, _)| cwd.clone())
                                .or_else(|| terminal.cwd.clone())
                                .or_else(|| space.meta.root.clone());
                            let panes = panes
                                .into_iter()
                                .map(|(active, _, pane)| RemotePane {
                                    leaf_id: pane.leaf_id,
                                    pty_id: pane.pty_id,
                                    ended: false,
                                    active,
                                })
                                .collect();
                            (
                                "terminal",
                                tab.title.clone(),
                                Some(if terminal.blocks {
                                    "blocks".to_string()
                                } else {
                                    "terminal".to_string()
                                }),
                                active_cwd,
                                panes,
                            )
                        }
                        TabKind::Editor { .. } => (
                            "editor",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::Preview { .. } => (
                            "preview",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::Markdown { .. } => (
                            "markdown",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::GitDiff { .. } => (
                            "git-diff",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::GitHistory { .. } => (
                            "git-history",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::Review { .. } => (
                            "review",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::GitCommitFile { .. } => (
                            "git-commit-file",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                    };
                    entries.push(RemoteTabEntry {
                        window: space.meta.window().into(),
                        tab: RemoteTab {
                            id: tab.id,
                            title,
                            kind: kind.into(),
                            space_id: Some(space.meta.id.clone()),
                            workspace: Some(workspace.clone()),
                            space_name: Some(space.meta.name.clone()),
                            space_color: space.meta.color,
                            cwd,
                            mode,
                            panes,
                            agent: None,
                        },
                    });
                }
            }
            entries.sort_by(|left, right| {
                left.tab
                    .space_id
                    .cmp(&right.tab.space_id)
                    .then(left.tab.id.cmp(&right.tab.id))
            });
            Ok((session.stamp.clone(), entries, private_tabs))
        })
        .map_err(|error| {
            if error == "workspace has not booted" {
                AccessError::workspace_unavailable(&error)
            } else {
                AccessError::new("workspace_unavailable", &error)
            }
        })
    }

    pub(crate) fn remote_open_tab(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        space_id: &str,
        mode: &str,
        shell: Option<String>,
        expected_stamp: &Stamp,
    ) -> Result<u32, AccessError> {
        if mode != "terminal" && mode != "blocks" && mode != "private" {
            return Err(AccessError::invalid_request("Unknown tab mode."));
        }
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("No such workspace."));
        }
        let service = self.clone();
        self.with_session_access(|session| {
            // Device/grant validated by caller BEFORE this lock; membership checked here on locked model.
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let space = session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .ok_or_else(|| AccessError::not_found("No such workspace."))?;
            let cwd = space.meta.root.clone();
            let before = view_bytes(&session.model);
            let result = session
                .model
                .apply(
                    WorkspaceCommand::OpenTab {
                        space_id: space_id.to_string(),
                        activate: false,
                        tab: OpenTab::Terminal {
                            cwd,
                            blocks: mode == "blocks",
                            private: mode == "private",
                            shell,
                        },
                    },
                    now(),
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &format!("{e:?}")))?;
            let tab_id = result
                .ok_or_else(|| AccessError::new("workspace_unavailable", "Tab was not created"))?;
            if session
                .commit_publish(
                    &app.state::<StateStream>(),
                    &[space_id.to_string()],
                    &before,
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(tab_id)
        })
    }

    pub(crate) fn remote_close_tab<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        scope: &AccessScope,
        space_id: Option<&str>,
        tab_id: u32,
        expected_stamp: &Stamp,
        confirmed: bool,
    ) -> Result<(), AccessError> {
        let target = CloseTarget::Tab { tab_id };
        self.remote_close(app, scope, space_id, tab_id, target, expected_stamp, confirmed)
    }

    /// Closes `target`, which is `tab_id` or the main tab that holds it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn remote_close<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        scope: &AccessScope,
        space_id: Option<&str>,
        tab_id: u32,
        target: CloseTarget,
        expected_stamp: &Stamp,
        confirmed: bool,
    ) -> Result<(), AccessError> {
        let service = self.clone();
        let ptys = app.state::<PtyState>();
        let policy = app.state::<SettingsStore>().read_settings(|settings| ClosePolicy {
            confirm_running_terminal: settings.confirm_close_running_terminal,
        });
        let dispose = self
            .with_session_access(|session| {
                if &session.stamp != expected_stamp {
                    return Err(AccessError::stale_revision("Workspace changed."));
                }
                let actual_space = session
                    .model
                    .space_for_tab(tab_id)
                    .map(|space| space.meta.id.clone())
                    .ok_or_else(|| remote_spaces::missing_tab(&session.model, tab_id))?;
                if let Some(requested) = space_id {
                    if requested != actual_space {
                        return Err(remote_spaces::missing_tab(&session.model, tab_id));
                    }
                }
                if !scope.space_ids.contains(&actual_space) {
                    return Err(remote_spaces::missing_tab(&session.model, tab_id));
                }
                let plan = session
                    .model
                    .close_plan(target, policy, |leaf| {
                        ptys.pane_has_process("main", leaf)
                    })
                    .map_err(|e| match e {
                        tyller_state::workspace::WorkspaceError::UnknownTab
                        | tyller_state::workspace::WorkspaceError::UnknownSpace => {
                            AccessError::tab_gone()
                        }
                        tyller_state::workspace::WorkspaceError::LastTab => {
                            AccessError::denied("Closing the last tab would close the window.")
                        }
                        other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
                    })?;
                if plan.requires_confirmation() && !confirmed {
                    return Err(AccessError::confirmation_required(
                        "The tab needs local confirmation to close.",
                    ));
                }
                if plan.close_window {
                    return Err(AccessError::denied(
                        "Closing the window is not allowed remotely.",
                    ));
                }
                let before = view_bytes(&session.model);
                let outcome = session
                    .model
                    .apply_close(plan, policy, |leaf| ptys.pane_has_process("main", leaf))
                    .map_err(|e| AccessError::new("workspace_unavailable", &format!("{e:?}")))?;
                if outcome.close_window {
                    return Err(AccessError::denied(
                        "Closing the window is not allowed remotely.",
                    ));
                }
                if session
                    .commit_publish(
                        &app.state::<StateStream>(),
                        &outcome.affected_space_ids,
                        &before,
                    )
                    .map_err(|e| AccessError::new("workspace_unavailable", &e))?
                {
                    service.changed(session);
                }
                Ok(outcome.dispose_leaf_ids)
            })?;
        for leaf in dispose {
            ptys.stop_leaf("main", leaf);
        }
        Ok(())
    }

    fn with_session<T>(
        &self,
        action: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut slot = self.0.session.lock().unwrap();
        action(slot.as_mut().ok_or("workspace has not booted")?)
    }

    fn with_session_access<T>(
        &self,
        action: impl FnOnce(&mut Session) -> Result<T, AccessError>,
    ) -> Result<T, AccessError> {
        let mut slot = self.0.session.lock().unwrap();
        let session = slot
            .as_mut()
            .ok_or_else(|| AccessError::workspace_unavailable("workspace has not booted"))?;
        action(session)
    }

    /// Persisted layout change: schedule a flush and invalidate stale
    /// projections (single bump for this transaction). `no_bump` marks
    /// autosave bookkeeping without a model change.
    fn changed(&self, session: &mut Session) {
        self.notify_invalidated();
        session.generation += 1;
        session.deadline = Instant::now() + DEBOUNCE;
        if session.scheduled {
            return;
        }
        session.scheduled = true;
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut retry = FIRST_RETRY;
            loop {
                let session_service = service.clone();
                let delay = fs::blocking(move || {
                    session_service.with_session(|session| {
                        if session.saved == session.generation {
                            session.scheduled = false;
                            return Ok(None);
                        }
                        Ok(Some(
                            session.deadline.saturating_duration_since(Instant::now()),
                        ))
                    })
                })
                .await;
                match delay {
                    Ok(None) => return,
                    Ok(Some(delay)) if delay.is_zero() => {
                        let writer = service.clone();
                        match fs::blocking(move || writer.flush()).await {
                            Ok(()) => retry = FIRST_RETRY,
                            Err(e) => {
                                log::error!("Could not save workspace: {e}");
                                tokio::time::sleep(retry).await;
                                retry = (retry * 2).min(MAX_RETRY);
                            }
                        }
                    }
                    Ok(Some(delay)) => tokio::time::sleep(delay).await,
                    Err(e) => {
                        log::error!("Could not check workspace autosave: {e}");
                        tokio::time::sleep(retry).await;
                        retry = (retry * 2).min(MAX_RETRY);
                    }
                }
            }
        });
    }

    pub(crate) fn flush(&self) -> Result<(), String> {
        let mut last_write = self.0.last_write.lock().unwrap();
        let (path, generation, bytes, active_tabs, spaces) = {
            let slot = self.0.session.lock().unwrap();
            let Some(session) = slot.as_ref() else {
                return Ok(());
            };
            if session.saved == session.generation {
                return Ok(());
            }
            (
                session.path.clone(),
                session.generation,
                persistence::save_workspace(&session.model).map_err(|e| e.to_string())?,
                persistence::active_tab_ids(&session.model),
                space_roots(&session.model),
            )
        };
        if last_write.as_ref() != Some(&bytes) {
            write_workspace(&path, &bytes)?;
            *last_write = Some(bytes);
        }
        // Only now is a deleted Space gone for good, so its files may go too.
        let before = std::mem::replace(&mut *self.0.saved_spaces.lock().unwrap(), spaces.clone());
        for (id, root) in before {
            if !spaces.iter().any(|(kept, _)| *kept == id) {
                worker_host::remove_space_files(&path, &id, &root);
            }
        }
        self.with_session(|session| {
            session.saved = generation;
            persistence::record_saved_active_tab_ids(&mut session.model, active_tabs);
            Ok(())
        })
    }
}

fn space_roots(model: &Workspace) -> Vec<(String, String)> {
    model
        .spaces()
        .iter()
        .map(|space| (space.meta.id.clone(), space.meta.root.clone().unwrap_or_default()))
        .collect()
}

fn terminal_leaf(
    model: &Workspace,
    tab: TabId,
    leaf: u32,
) -> Option<(
    &tyller_state::workspace::TerminalTab,
    &tyller_state::workspace::SpaceMeta,
)> {
    let space = model.space_for_tab(tab)?;
    let tab = space.tabs.iter().find(|candidate| candidate.id == tab)?;
    match &tab.kind {
        TabKind::Terminal(terminal) if terminal.tree.has_leaf(leaf) => {
            Some((terminal, &space.meta))
        }
        _ => None,
    }
}

impl WorkspaceService {
    pub(crate) fn with_space_window(&self, id: &str, label: &str, action: impl FnOnce()) -> Result<(), LifecycleError> {
        self.with_session(|session| {
            if !session.model.spaces().iter().any(|s| s.meta.id == id && s.meta.terminal_window() == label) {
                return Err("space belongs to another window".into());
            }
            action();
            Ok(())
        }).map_err(LifecycleError::forbidden)
    }
}

pub(crate) fn with_terminal_leaf<T>(
    app: &AppHandle,
    label: &str,
    tab: TabId,
    leaf: u32,
    environment: &crate::modules::workspace::WorkspaceEnv,
    action: impl FnOnce(bool) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<WorkspaceService>().with_session(|session| {
        let (terminal, _meta) = terminal_leaf(&session.model, tab, leaf)
            .filter(|(_, meta)| meta.terminal_window() == label && &meta.env == environment)
            .ok_or("workspace terminal is no longer available")?;
        action(terminal.private)
    })
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct ControlContext {
    pub(crate) window_id: String,
    pub(crate) space_id: String,
    pub(crate) tab_id: Option<TabId>,
    pane_id: Option<u32>,
    source: &'static str,
}

fn resolve_control_context(model: &Workspace, caller: Option<u32>) -> Option<ControlContext> {
    if let Some(leaf) = caller {
        for space in model.spaces() {
            if let Some(tab) = space.tabs.iter().find(|tab| {
                matches!(&tab.kind, TabKind::Terminal(terminal) if terminal.tree.has_leaf(leaf))
            }) {
                return Some(ControlContext {
                    window_id: space.meta.terminal_window().to_owned(),
                    space_id: space.meta.id.clone(),
                    tab_id: Some(tab.id),
                    pane_id: Some(leaf),
                    source: "caller",
                });
            }
        }
    }

    let id = model.active_id()?;
    let space = model.spaces().iter().find(|space| space.meta.id == id)?;
    let tab = space
        .tabs
        .iter()
        .find(|tab| Some(tab.id) == space.active_tab_id);
    Some(ControlContext {
        window_id: space.meta.terminal_window().to_owned(),
        space_id: id.to_owned(),
        tab_id: tab.map(|tab| tab.id),
        pane_id: tab.and_then(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => Some(terminal.active_leaf_id),
            _ => None,
        }),
        source: "active",
    })
}

mod public_context;
pub(crate) use public_context::public_context;

pub(crate) fn control_context(
    app: &AppHandle,
    caller: Option<u32>,
) -> Result<ControlContext, String> {
    app.state::<WorkspaceService>().with_session(|session| {
        resolve_control_context(&session.model, caller)
            .ok_or_else(|| "workspace has no active space".to_owned())
    })
}

fn close_policy(app: &AppHandle) -> ClosePolicy {
    app.state::<SettingsStore>()
        .read_settings(|settings| ClosePolicy {
            confirm_running_terminal: settings.confirm_close_running_terminal,
        })
}

/// Settings receives no terminal, root, environment or editor metadata.
#[tauri::command]
pub(crate) fn orchestration_settings_snapshot(webview: Webview) -> Result<serde_json::Value, String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview.app_handle().state::<WorkspaceService>().with_session(|s| {
        let spaces = s.model.spaces().iter().map(|space| {
            serde_json::json!({
                "id": space.meta.id, "name": space.meta.name,
                "mcpRoot": if space.meta.env.is_local() && !s.model.is_remote_preserved(&space.meta.id) { space.meta.root.as_deref() } else {None},
                "orchestrationManage": true,
                "orchestration": space.meta.orchestration.unwrap_or_default(),
            })
        }).collect::<Vec<_>>();
        Ok(serde_json::json!({"spaces": spaces, "stamp": s.stamp, "activeId": s.model.active_id()}))
    })
}

pub(crate) fn settings_project(webview: &Webview, root: &str) -> Result<(), String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview.app_handle().state::<WorkspaceService>().with_session(|s| {
        if s.model.spaces().iter().any(|space| {
            space.meta.env.is_local() && !s.model.is_remote_preserved(&space.meta.id)
                && space.meta.root.as_deref() == Some(root)
        }) { Ok(()) } else { Err("Workspace no longer available".into()) }
    })
}

fn workspace_app(webview: &Webview) -> Result<AppHandle, String> {
    if webview.label() != "main" && crate::space_id_from_label(webview.label()).is_none() {
        return Err("workspace actions require a desktop workspace window".into());
    }
    Ok(webview.app_handle().clone())
}

fn open_files(model: &mut Workspace, files: &[String]) -> Result<(), String> {
    let space_id = model
        .active_id()
        .ok_or("workspace has no active space")?
        .to_string();
    for path in files {
        model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: space_id.clone(),
                    activate: true,
                    tab: OpenTab::launch_file(path.clone()),
                },
                now(),
            )
            .map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

/// A saved space root is a user-chosen trusted root: explorers and SCM must
/// reopen it after a restart without the user re-picking the folder. Remote
/// (SSH) roots are never local paths, so they stay untrusted.
///
/// Legacy roots stored as a symlink alias are migrated once to their canonical
/// target here, so a later retarget of that alias no longer widens access.
fn authorize_saved_space_roots(
    registry: &workspace::WorkspaceRegistry,
    model: &mut Workspace,
) -> Vec<String> {
    // A migration marker in the retained state file makes the one-time alias
    // migration run exactly once. After that, a root that no longer spells its
    // canonical form is left untouched and unauthorized, so `trusted_root`
    // rejects a retargeted alias.
    let migrated = model.root_migration_done();
    let remote_preserved: std::collections::HashSet<String> = model
        .spaces()
        .iter()
        .filter(|space| model.is_remote_preserved_space(&space.meta.id, &space.meta.env))
        .map(|space| space.meta.id.clone())
        .collect();

    let mut changed = Vec::new();
    if !migrated {
        for space in model.spaces_mut() {
            if remote_preserved.contains(&space.meta.id) {
                continue;
            }
            if !space.meta.env.is_local() {
                continue;
            }
            if let Some(root) = space.meta.root.clone() {
                if let Ok(canon_path) = std::fs::canonicalize(&root) {
                    let canon = fs::to_canon(&canon_path);
                    if canon != root {
                        changed.push(space.meta.id.clone());
                    }
                    space.meta.root = Some(canon);
                }
            }
        }
    }

    let spaces: Vec<(String, Option<String>, tyller_state::workspace::WorkspaceEnv)> = model
        .spaces()
        .iter()
        .map(|space| (space.meta.id.clone(), space.meta.root.clone(), space.meta.env.clone()))
        .collect();
    for (id, root, env) in spaces {
        if remote_preserved.contains(&id) {
            continue;
        }
        let Some(root) = root else { continue };
        if env.is_ssh() {
            // SSH roots are server paths, not host paths.
            continue;
        }
        if env.is_local() {
            // Only authorize a root that still spells its canonical form. A
            // retargeted alias (or any other non-canonical root) stays
            // unauthorized and is rejected later by `trusted_root`.
            let Ok(canon_path) = std::fs::canonicalize(&root) else {
                continue;
            };
            if fs::to_canon(&canon_path) != root {
                continue;
            }
        }
        // WSL roots are not local canonical host paths, but they are still
        // trusted space roots and must remain authorized after restart.
        let _ = registry.authorize(workspace::resolve_path(&root, &workspace::core_env(&env)));
    }

    model.mark_root_migration_done();
    changed
}

/// Revoke remote device grants for the spaces whose root changed during the
/// one-time alias migration. Devices keep their other grants; only the
/// affected space IDs are removed.
pub fn revoke_remote_space_grants(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    space_ids: &[String],
) {
    for space_id in space_ids {
        for device in devices.inventory() {
            let mut ids = device.space_ids.clone();
            if ids.remove(space_id) {
                let _ = devices.set_space_ids(&device.id, ids);
            }
        }
    }
}

fn boot(app: &AppHandle) -> Result<(), String> {
    let service = app.state::<WorkspaceService>();
    let mut slot = service.0.session.lock().unwrap();
    if slot.is_some() {
        return Ok(());
    }
    let path = app.path().resolve(WORKSPACE_STORE_NAME, tauri::path::BaseDirectory::AppData)
        .map_err(|e| e.to_string())?;
    let path = dunce::simplified(&path).to_path_buf();
    let mut model = match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => {
            let model = persistence::load_workspace(&bytes).map_err(|e| e.to_string())?;
            if persistence::needs_migration_bytes(&bytes) {
                // First conversion: exclusive verified backup of the
                // original bytes before any converted write can happen.
                persistence::ensure_backup(&path, &bytes).map_err(|e| e.to_string())?;
            }
            model
        }
        Ok(_) => return Err("workspace store is empty; preserving the file".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Workspace::default(),
        Err(e) => return Err(e.to_string()),
    };
    model.reset_window_views();
    let default_env = app.state::<SettingsStore>().read_settings(|settings| {
        settings
            .default_workspace_env
            .strip_prefix("wsl:")
            .filter(|distro| !distro.is_empty())
            .map(|distro| WorkspaceEnv::Wsl {
                distro: distro.to_owned(),
            })
            .unwrap_or_default()
    });
    let env = model
        .spaces()
        .iter()
        .find(|s| Some(s.meta.id.as_str()) == model.active_id())
        .map_or(&default_env, |s| &s.meta.env);
    let home = dirs::home_dir().as_deref().map(fs::to_canon);
    let restored_home = match env {
        WorkspaceEnv::Local => home.clone(),
        WorkspaceEnv::Wsl { distro } => workspace::wsl_home(distro.clone()).ok(),
        WorkspaceEnv::Ssh { .. } => None,
    };
    let registry = app.state::<workspace::WorkspaceRegistry>();
    if let Some(restored_home) = &restored_home {
        let _ = registry.authorize(workspace::resolve_path(restored_home, &workspace::core_env(env)));
    }
    let launch_dir = Some(fs::to_canon(workspace::resolve_launch_dir()));
    {
        let inbox = app.state::<Mutex<LaunchInbox>>();
        let mut inbox = inbox.lock().unwrap();
        persistence::boot_workspace(
            &mut model,
            BootOptions {
                explicit_launch_dir: inbox.pending.dir.clone(),
                launch_dir,
                home,
                restored_home,
                default_env,
                now: now(),
            },
        )
        .map_err(|e| format!("{e:?}"))?;
        open_files(&mut model, &inbox.pending.files)?;
        inbox.owner = LaunchOwner::Native;
        inbox.pending = Default::default();
    }
    // Local shells die with the previous process: drop their durable target
    // identities so the pane becomes `New` and reopens a fresh shell in the
    // saved cwd. Hosted targets are kept while the host holds their shell.
    // With background terminals off the host is not even started: asking it
    // would launch it, and the panes open in the app.
    let hosted = crate::modules::pty::hosted_client::enabled()
        .then(crate::modules::pty::hosted_client::open_shells)
        .and_then(|shells| {
            shells
                .inspect_err(|error| log::warn!("terminal host unavailable at boot: {error}"))
                .ok()
        });
    clear_local_pane_targets(&mut model, hosted.as_ref());
    for (env, cwd) in persistence::restored_cwds(&model) {
        let _ = registry.authorize(workspace::resolve_path(&cwd, &workspace::core_env(&env)));
    }
    let changed_space_roots = authorize_saved_space_roots(&registry, &mut model);
    if let Some(remote) = app.try_state::<crate::modules::web_remote::WebRemoteState>() {
        revoke_remote_space_grants(&remote.devices(), &changed_space_roots);
    }
    let ids = model
        .spaces()
        .iter()
        .map(|s| s.meta.id.clone())
        .collect::<Vec<_>>();
    *service.0.saved_spaces.lock().unwrap() = space_roots(&model);
    let session = slot.insert(Session {
        model,
        path,
        generation: 0,
        saved: 0,
        pending_plans: Default::default(),
        deadline: Instant::now(),
        scheduled: false,
        stamp: Stamp::new(new_boot_id()),
        pty_base: None,
    });
    session.publish(&app.state::<StateStream>(), &ids);
    service.changed(session);
    let saved = if hosted.is_some() {
        hosted_leaves(&session.model)
    } else {
        Vec::new()
    };
    drop(slot);
    // Join every saved hosted shell now, so /app/ and every window see it
    // before a pane mounts.
    crate::modules::pty::adopt_saved(app, saved);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn open_pending(app: &AppHandle) -> Result<(), String> {
    let service = app.state::<WorkspaceService>();
    service.with_session(|s| {
        let state = app.state::<Mutex<LaunchInbox>>();
        let mut inbox = state.lock().unwrap();
        if inbox.pending.files.is_empty() {
            return Ok(());
        }
        open_files(&mut s.model, &inbox.pending.files)?;
        inbox.pending = Default::default();
        let id = s
            .model
            .active_id()
            .expect("boot selected a space")
            .to_string();
        let before = view_bytes(&s.model);
        if s.commit_publish(&app.state::<StateStream>(), &[id], &before)? {
            service.changed(s);
        }
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_boot(webview: Webview) -> Result<(), String> {
    if webview.label() != "main" { return Err("only main can boot the workspace".into()); }
    let app = webview.app_handle().clone();
    fs::blocking(move || boot(&app)).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_command(
    webview: Webview,
    command: WorkspaceCommand,
    base: Stamp,
) -> Result<Option<TabId>, String> {
    let label = webview.label().to_owned();
    let orchestration = matches!(command, WorkspaceCommand::SetOrchestration { .. });
    let app = if label == "settings" && orchestration {
        webview.app_handle().clone()
    } else {
        workspace_app(&webview)?
    };
    fs::blocking(move || {
        let service = app.state::<WorkspaceService>();
        service.with_session(|s| {
            // A resize may advance the view stamp. Toggle uses its own CAS within a boot.
            if !orchestration || s.stamp.boot_id != base.boot_id {
                check_base(&s.stamp, &base)?;
            }
            let mut affected = s.model.affected_spaces(&command);
            let create = matches!(command, WorkspaceCommand::CreateSpace { .. });
            let moved_from = match &command {
                WorkspaceCommand::MoveTab { tab_id, .. } | WorkspaceCommand::PlaceTab { tab_id, .. } =>
                    s.model.space_for_tab(*tab_id).map(|space| (*tab_id, space.meta.id.clone())),
                _ => None,
            };
            // Store a canonical root for locally-created spaces, so a symlink
            // alias picked in the UI cannot be retargeted later.
            let command = match command {
                WorkspaceCommand::CreateSpace { name, root, env }
                    if env.is_local() =>
                {
                    let root = root.map(|r| {
                        std::fs::canonicalize(&r)
                            .map(|p| crate::modules::fs::to_canon(&p))
                            .unwrap_or(r)
                    });
                    WorkspaceCommand::CreateSpace { name, root, env }
                }
                WorkspaceCommand::SetSpaceRoot { space_id, root } => {
                    let root = root.map(|r| {
                        std::fs::canonicalize(&r)
                            .map(|p| crate::modules::fs::to_canon(&p))
                            .unwrap_or(r)
                    });
                    WorkspaceCommand::SetSpaceRoot { space_id, root }
                }
                other => other,
            };
            let before = view_bytes(&s.model);
            let result = if label == "settings" && orchestration {
                s.model.apply(command, now())
            } else {
                s.model.apply_in_window(&label, command, now())
            }.map_err(|e| format!("{e:?}"))?;
            if let Some((tab_id, from)) = moved_from {
                if let Some(space) = s.model.space_for_tab(tab_id).filter(|s| s.meta.id != from) {
                    move_pane_records(&app, space, &from, Some(tab_id));
                }
            }
            if create {
                affected.extend(s.model.active_id().map(str::to_owned));
            }
            if orchestration {
                if s.commit_orchestration(&app.state::<StateStream>(), &affected, &before)? {
                    service.changed(s);
                }
            } else if s.commit_publish(&app.state::<StateStream>(), &affected, &before)? {
                service.changed(s);
            }
            Ok(result)
        })
    })
    .await
}

/// Shows a space in another window. If the target window never appears,
/// the space returns to main (same as React `spaces_set_view`).
#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_set_space_view(
    webview: Webview,
    space_id: String,
    label: String,
    base: Stamp,
) -> Result<u32, String> {
    let app = workspace_app(&webview)?;
    if webview.label() != "main" || (label != "main" && label != crate::space_window_label(&space_id)) {
        return Err("invalid window label".into());
    }
    let service = app.state::<WorkspaceService>();
    let count = service.with_session(|s| {
        check_base(&s.stamp, &base)?;
        service.transfer(&app, s, &space_id, &label, true)
    })?;
    if label != "main" {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if app.get_webview_window(&label).is_none() {
                app.state::<WorkspaceService>().reset_space_views_of(&app, &label);
            }
        });
    }
    Ok(count)
}

impl WorkspaceService {
    pub(crate) fn remote_transfer(&self, app: &AppHandle, scope: &AccessScope, id: &str, label: &str, base: &Stamp) -> Result<(), AccessError> {
        self.with_session_access(|s| {
            if !scope.space_ids.contains(id) {
                return Err(AccessError::denied("space not granted"));
            }
            if &s.stamp != base {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            self.transfer(app, s, id, label, false)
                .map(|_| ()).map_err(|e| AccessError::invalid_request(&e))
        })
    }

    fn transfer(&self, app: &AppHandle, s: &mut Session, id: &str, label: &str, activate: bool) -> Result<u32, String> {
        let before = view_bytes(&s.model);
        let (ids, stayed) = s.model.transfer_space(id, label, activate, now())
            .map_err(|e| format!("{e:?}"))?;
        if stayed > 0 {
            if let Some(fallback) = s.model.spaces().iter().find(|s| Some(&s.meta.id) == ids.get(1)) {
                move_pane_records(app, fallback, id, None);
            }
        }
        if s.commit_publish(&app.state::<StateStream>(), &ids, &before)? {
            self.changed(s);
        }
        Ok(stayed)
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_switch_environment(
    webview: Webview,
    space_id: String,
    env: WorkspaceEnv,
    base: Stamp,
) -> Result<Vec<u32>, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        let service = app.state::<WorkspaceService>();
        let changing = service.with_session(|s| {
            check_base(&s.stamp, &base)?;
            if s.model.active_for_window(webview.label()) != Some(space_id.as_str()) {
                return Err("space is not active in this window".into());
            }
            s.model
                .environment_change_needed(&space_id, &env)
                .map_err(|e| format!("{e:?}"))
        })?;
        if !changing {
            return Ok(Vec::new());
        }
        let home = match &env {
            WorkspaceEnv::Local => dirs::home_dir()
                .as_deref()
                .map(fs::to_canon)
                .ok_or("could not resolve home directory")?,
            WorkspaceEnv::Wsl { distro } => workspace::wsl_home(distro.clone())?,
            WorkspaceEnv::Ssh { .. } => return Err("SSH workspaces resolve their home on the remote host".into()),
        };
        service.with_session(|s| {
            check_base(&s.stamp, &base)?;
            let before = view_bytes(&s.model);
            let disposed = s
                .model
                .switch_environment(&space_id, env.clone(), home.clone(), now())
                .map_err(|e| format!("{e:?}"))?;
            let _ = app
                .state::<workspace::WorkspaceRegistry>()
                .authorize(workspace::resolve_path(&home, &workspace::core_env(&env)));
            let ids = s
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.clone())
                .collect::<Vec<_>>();
            if s.commit_publish(&app.state::<StateStream>(), &ids, &before)? {
                service.changed(s);
            }
            Ok(disposed)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_pane(
    webview: Webview,
    tab_id: TabId,
    action: PaneAction,
    base: Stamp,
) -> Result<Option<u32>, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        if let PaneAction::SetCwd { leaf_id, .. } = &action {
            if app.state::<PtyState>().records_cwd(*leaf_id) {
                return Ok(None);
            }
        }
        let service = app.state::<WorkspaceService>();
        service.with_session(|s| {
            check_base(&s.stamp, &base)?;
            service.apply_pane(s, &app.state::<StateStream>(), tab_id, action)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_close_plan(
    webview: Webview,
    target: CloseTarget,
) -> Result<ClosePlan, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        let policy = close_policy(&app);
        let ptys = app.state::<PtyState>();
        app.state::<WorkspaceService>().with_session(|s| {
            if let CloseTarget::ExitedLeaf { leaf_id } = &target {
                if worker_host::keeps_exited_tab(&app, &s.model, *leaf_id) {
                    // The page takes this for an exit with nothing to close.
                    return Err("InvalidValue".into());
                }
            }
            let mut plan = match (webview.label().strip_prefix("space-"), &target) {
                (Some(id), CloseTarget::Window) => s.model.focus_window_plan(id),
                _ => s.model.close_plan(target, policy, |leaf| ptys.pane_has_process("main", leaf))
                    .map_err(|e| format!("{e:?}"))?,
            };
            plan.base = Some(s.stamp.clone());
            s.pending_plans.insert(webview.label().to_owned(), plan.clone());
            Ok(plan)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_close(
    webview: Webview,
    confirmed: ClosePlan,
) -> Result<CloseOutcome, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        let policy = close_policy(&app);
        let ptys = app.state::<PtyState>();
        let service = app.state::<WorkspaceService>();
        service.with_session(|s| {
            if s.pending_plans.get(webview.label()) != Some(&confirmed) {
                return Err("StaleClosePlan".into());
            }
            if let Some(plan_base) = &confirmed.base {
                check_base(&s.stamp, plan_base).map_err(|_| "StaleClosePlan")?;
            }
            s.pending_plans.remove(webview.label());
            let before = view_bytes(&s.model);
            if let (Some(id), CloseTarget::Window) = (webview.label().strip_prefix("space-"), &confirmed.target) {
                let result = s.model.close_focus_window(id, &confirmed).map_err(|e| format!("{e:?}"))?;
                if s.commit_publish(&app.state::<StateStream>(), &result.affected_space_ids, &before)? {
                    service.changed(s);
                }
                for leaf in &result.dispose_leaf_ids {
                    ptys.stop_leaf("main", *leaf);
                }
                return Ok(result);
            }
            let last_exit = matches!(confirmed.target, CloseTarget::ExitedLeaf { .. })
                && confirmed.close_tab_ids.len() == 1
                && s.model.space_for_tab(confirmed.close_tab_ids[0]).is_some_and(|space|
                    webview.label().starts_with("space-") && space.meta.window() == webview.label() && space.tabs.len() == 1);
            let mut result = s
                .model
                .apply_close(confirmed, policy, |leaf| {
                    ptys.pane_has_process("main", leaf)
                })
                .map_err(|e| format!("{e:?}"))?;
            if !result.close_window
                && s.commit_publish(
                    &app.state::<StateStream>(),
                    &result.affected_space_ids,
                    &before,
                )?
            {
                service.changed(s);
            }
            // The page only detaches its view. A quit lists no panes, so background terminals stay.
            for leaf in &result.dispose_leaf_ids {
                ptys.stop_leaf("main", *leaf);
            }
            result.close_window |= last_exit;
            Ok(result)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_flush(webview: Webview) -> Result<(), String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || app.state::<WorkspaceService>().flush()).await
}

fn new_boot_id() -> BootId {
    // No uuid dependency in the app crate: process-unique boot stamp.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    BootId(format!("boot-{}-{nanos}", std::process::id()))
}

fn check_base(stamp: &Stamp, base: &Stamp) -> Result<(), String> {
    if stamp == base {
        return Ok(());
    }
    let current = serde_json::to_string(stamp).unwrap_or_default();
    Err(format!(
        "RevisionConflict: stale base; current stamp is {current}"
    ))
}

fn bump_stamp(session: &mut Session) -> Result<(), String> {
    session.stamp = session
        .stamp
        .bumped()
        .map_err(|e| LifecycleError::invalid(e.message).to_string())?;
    session.pty_base = None;
    Ok(())
}

/// True when `base` is the current stamp, or lies in the canonical
/// [pty_base, current] range within the same boot.
fn accepts_pty_base(session: &Session, base: &Stamp) -> bool {
    if session.stamp == *base {
        return true;
    }
    let Some(pty_base) = &session.pty_base else {
        return false;
    };
    if pty_base.boot_id != session.stamp.boot_id || base.boot_id != session.stamp.boot_id {
        return false;
    }
    let Ok(base_rev) = base.parse_rev() else {
        return false;
    };
    let Ok(low) = pty_base.parse_rev() else {
        return false;
    };
    let Ok(high) = session.stamp.parse_rev() else {
        return false;
    };
    low <= base_rev && base_rev <= high
}

impl WorkspaceService {
    /// Project every durable pane to its current target status. `new`
    /// permits spawn; a partially-hinted legacy leaf is `disconnected`
    /// until a live backend verifies it via `record_target`.
    pub(crate) fn pane_snapshot(&self) -> Result<(Stamp, Vec<PaneProjection>), LifecycleError> {
        self.project_panes(None)
    }

    pub(crate) fn pane_snapshot_for_open(
        &self,
        base: &Stamp,
    ) -> Result<(Stamp, Vec<PaneProjection>), LifecycleError> {
        self.project_panes(Some(base))
    }

    fn project_panes(
        &self,
        open_base: Option<&Stamp>,
    ) -> Result<(Stamp, Vec<PaneProjection>), LifecycleError> {
        self.with_session(|session| {
            if open_base.is_some_and(|base| !accepts_pty_base(session, base)) {
                return Ok(Err(LifecycleError::conflict(session.stamp.clone())));
            }
            session
                .model
                .ensure_pane_ids()
                .map_err(|e| format!("{e:?}"))?;
            let mut projections = Vec::new();
            for space in session.model.spaces() {
                for tab in &space.tabs {
                    let TabKind::Terminal(terminal) = &tab.kind else {
                        continue;
                    };
                    collect_pane_projections(
                        space.meta.id.as_str(),
                        tab.id,
                        &terminal.tree,
                        &mut projections,
                    );
                }
            }
            Ok(Ok((session.stamp.clone(), projections)))
        })
        .map_err(LifecycleError::invalid)?
    }

    /// Record the live target for a pane after spawn/attach. Rejects
    /// replacing a different live target; no host IO happens under the
    /// workspace lock. Returns the new stamp (bumped once on change).
    pub(crate) fn record_target(
        &self,
        app: &AppHandle,
        base: Stamp,
        target: Target,
    ) -> Result<Stamp, LifecycleError> {
        let space_id = target.pane.space_id.0.clone();
        let out = self.with_session(|session| {
            match bind_target(session, &base, &target)? {
                TargetWrite::Changed => {
                    let _next = session.stamp.bumped().map_err(|e| LifecycleError::invalid(e.message).to_string())?;
                    bump_stamp(session)?;
                    // Publish before returning so projections never lag the
                    // mutation, then schedule persistence via changed().
                    session.publish(&app.state::<StateStream>(), std::slice::from_ref(&space_id));
                    self.changed(session);
                    Ok(session.stamp.clone())
                }
                TargetWrite::Unchanged => Ok(session.stamp.clone()),
                TargetWrite::NotFound => Err(format!(
                    "unknown pane {} in space {}",
                    target.pane.pane_id.0, target.pane.space_id.0
                )),
                TargetWrite::Conflict => {
                    let err = LifecycleError::stale(format!(
                        "pane {} already has a different live target",
                        target.pane.pane_id.0
                    ));
                    Err(err.to_string())
                }
            }
        });
        out.map_err(|e| {
            if e.starts_with("RevisionConflict") {
                LifecycleError::conflict(parse_stamp(&e).unwrap_or_else(|| base.clone()))
            } else {
                LifecycleError::invalid(e)
            }
        })
    }
}

impl WorkspaceService {
    /// Sole writer for durable leaf session identity; publishes and
    /// schedules persistence only when the identity actually changes.
    pub(crate) fn set_leaf_session(&self, app: &AppHandle, pty_id: u32, value: Option<tyller_state::workspace::AgentSessionRef>) -> bool {
        let service = self.clone();
        let mut changed_flag = false;
        let mut usage_changes = Vec::new();
        let _ = self.with_session(|session| {
            let before = view_bytes(&session.model);
            let changes = {
                let workers = app.state::<Mutex<worker_host::Workers>>();
                let workers = workers.lock().unwrap_or_else(|e| e.into_inner());
                let at = usage::change_time();
                usage::replace_leaf_session(&mut session.model, &session.path, pty_id, value, &workers, at)
            };
            let Some(changes) = changes else { return Ok(()); };
            usage_changes = changes;
            // Determine affected space for topic; publish all spaces' topics via space ids list
            changed_flag = true;
            let ids: Vec<String> = session.model.spaces().iter().map(|s| s.meta.id.clone()).collect();
            if session.commit_publish(&app.state::<StateStream>(), &ids, &before).unwrap_or(false) {
                service.changed(session);
            }
            Ok(())
        });
        usage::record_changes(usage_changes);
        changed_flag
    }

    /// One pane action as one transaction: revision, topics and autosave only
    /// when it changed something.
    fn apply_pane(
        &self,
        s: &mut Session,
        stream: &StateStream,
        tab_id: TabId,
        action: PaneAction,
    ) -> Result<Option<u32>, String> {
        if let PaneAction::SetCwd { leaf_id, cwd } = &action {
            if s.model.pane_cwd_matches(tab_id, *leaf_id, cwd) {
                return Ok(None);
            }
        }
        let space = s.model.space_for_tab(tab_id).ok_or("UnknownTab")?.meta.id.clone();
        let before = view_bytes(&s.model);
        let result = s.model.apply_pane(tab_id, action).map_err(|e| format!("{e:?}"))?;
        if s.commit_publish(stream, &[space], &before)? {
            self.changed(s);
        }
        Ok(result)
    }

    /// The folder a pane's shell reported in its output, whoever shows it.
    /// True when the pane has that folder now.
    pub(crate) fn record_pane_cwd(&self, stream: &StateStream, leaf_id: u32, cwd: &str) -> bool {
        self.with_session(|s| {
            let tab_id = s
                .model
                .spaces()
                .iter()
                .flat_map(|space| &space.tabs)
                .find(|tab| matches!(&tab.kind, TabKind::Terminal(t) if t.tree.has_leaf(leaf_id)))
                .map(|tab| tab.id)
                .ok_or("UnknownPane")?;
            self.apply_pane(s, stream, tab_id, PaneAction::SetCwd { leaf_id, cwd: cwd.to_owned() })
        })
        .inspect_err(|error| log::debug!("pane {leaf_id} folder not recorded: {error}"))
        .is_ok()
    }

    /// The folder of a pane on this computer. `None` for a pane on a server or
    /// in WSL, and for one that is gone.
    pub(crate) fn local_pane_folder(&self, leaf_id: u32) -> Option<Option<String>> {
        self.with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .filter(|space| space.meta.env.is_local())
                .flat_map(|space| &space.tabs)
                .find_map(|tab| match &tab.kind {
                    TabKind::Terminal(t) if t.tree.has_leaf(leaf_id) => {
                        Some(t.tree.leaf_cwd(leaf_id).map(str::to_owned))
                    }
                    _ => None,
                }))
        })
        .ok()
        .flatten()
    }

    pub(crate) fn current_leaf_session(&self, pty_id: u32) -> Option<String> {
        self.with_session(|s| Ok(leaf_session_id_in(&s.model, pty_id))).ok().flatten()
    }

    /// The stored agent-session ref for the leaf currently bound to
    /// `pty_id`, if any. Used by the one-time resume on fresh spawn.
    pub(crate) fn leaf_session_ref(
        &self,
        pty_id: u32,
    ) -> Option<tyller_state::workspace::AgentSessionRef> {
        self.with_session(|session| Ok(leaf_ref_in(&session.model, pty_id)))
            .ok()
            .flatten()
    }

    /// (root, env) of a space, for a main-owned shell spawn.
    /// The Space a desktop window shows; Settings means the active one.
    pub(crate) fn shown_in(&self, label: &str) -> Result<String, String> {
        if let Some(id) = crate::space_id_from_label(label) {
            return Ok(id.to_string());
        }
        self.with_session(|s| {
            s.model.active_id().map(str::to_owned).ok_or_else(|| "No workspace is open.".into())
        })
    }

    /// Opens and shows a tab for a desktop window that is not its Space's own
    /// (Settings).
    pub(crate) fn open_tab_in(
        &self,
        app: &AppHandle,
        space_id: &str,
        tab: OpenTab,
    ) -> Result<TabId, String> {
        self.with_session(|s| {
            let before = view_bytes(&s.model);
            let command = WorkspaceCommand::OpenTab {
                space_id: space_id.to_string(),
                tab,
                activate: true,
            };
            let id = s.model.apply(command, now()).map_err(|e| format!("{e:?}"))?;
            if s.commit_publish(&app.state::<StateStream>(), &[space_id.to_string()], &before)? {
                self.changed(s);
            }
            id.ok_or_else(|| "No tab was opened.".into())
        })
    }

    pub(crate) fn space_root_env(
        &self,
        space_id: &str,
    ) -> Option<(Option<String>, WorkspaceEnv)> {
        self.with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .map(|space| (space.meta.root.clone(), space.meta.env.clone())))
        })
        .ok()
        .flatten()
    }

}

/// `granted_root` is the root the caller was allowed to use; without one the
/// folder is outside every Space and the tab is private.
pub(crate) struct ContinuedTerminal<'a> {
    pub space_id: &'a str,
    pub cwd: &'a Path,
    pub granted_root: Option<&'a Path>,
    pub identity: &'a tyller_state::workspace::AgentSessionRef,
}

impl WorkspaceService {
    /// Starts a past conversation in a new tab, or leaves no trace of it.
    pub(crate) fn open_continued_terminal(
        &self,
        app: &AppHandle,
        request: ContinuedTerminal<'_>,
        check_grant: impl Fn() -> Result<(), String>,
    ) -> Result<(TabId, u32), String> {
        let ptys = app.state::<PtyState>();
        let registry = app.state::<workspace::WorkspaceRegistry>();
        self.with_session(|session| {
            let opened = worker_tabs::admit_continued(
                session,
                &app.state::<StateStream>(),
                &request,
                worker_tabs::ContinueDeps {
                    check_grant: &check_grant,
                    authorized: &|path| registry.is_authorized(path),
                    spawn: &|window, tab, leaf| {
                        super::pty::worker::spawn_continued(
                            app, window, tab, leaf, request.cwd, request.identity,
                        )
                    },
                    record_target: &|target| ptys.record_workspace_target(target.clone()),
                    rollback: &|pty, target| super::pty::worker::rollback(&ptys, pty, target),
                },
            )?;
            self.changed(session);
            Ok(opened)
        })
    }
}

static SESSION_ENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Quit seam: true while the app is exiting. Set from `RunEvent::Exit`
/// before flushing; `agent_state` retains resumable leaf identities
/// while this is set.
pub(crate) fn session_ending() -> bool {
    SESSION_ENDING.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn mark_session_ending() {
    SESSION_ENDING.store(true, std::sync::atomic::Ordering::SeqCst);
}

fn parse_stamp(error: &str) -> Option<Stamp> {
    let start = error.find('{')?;
    serde_json::from_str(&error[start..]).ok()
}

fn collect_remote_panes(
    node: &tyller_state::workspace::PaneNode,
    active_leaf: u32,
    tab_cwd: &Option<String>,
    space_root: &Option<String>,
    out: &mut Vec<(bool, Option<String>, RemotePane)>,
) {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            id,
            cwd,
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let _ = pane_id;
            let has_target = host_id.is_some()
                && session_id.is_some()
                && pty_instance.is_some()
                && pty_id.is_some();
            let live_pty = if has_target { *pty_id } else { None };
            let leaf_cwd = cwd
                .clone()
                .or_else(|| tab_cwd.clone())
                .or_else(|| space_root.clone());
            let pane = RemotePane {
                leaf_id: *id,
                pty_id: live_pty,
                ended: false,
                active: *id == active_leaf,
            };
            out.push((*id == active_leaf, leaf_cwd, pane));
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                collect_remote_panes(child, active_leaf, tab_cwd, space_root, out);
            }
        }
    }
}

fn is_local_host(host_id: &Option<tyller_state::workspace::HostId>) -> bool {
    host_id
        .as_ref()
        .map(|host| host.as_str() == "local")
        .unwrap_or(false)
}

fn clear_local_pane_targets_in_tree(
    node: &mut tyller_state::workspace::PaneNode,
    hosted: Option<&HostedShells>,
) {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let hosted_shell = pty_id.and_then(crate::modules::pty::hosted_ids::wire_id).is_some()
                && pty_instance.is_some()
                && (host_id.is_none()
                    || host_id.as_ref().is_some_and(|h| crate::modules::pty::hosted_client::is_hosted(h.as_str())));
            if hosted_shell {
                let gone = hosted.is_some_and(|shells| {
                    pty_instance.as_ref().map(|p| p.as_str()) != Some(shells.instance.as_str())
                        || !pty_id.is_some_and(|id| shells.ids.contains(&id))
                });
                if gone {
                    // The host no longer holds it: reopen fresh in the saved cwd.
                    *host_id = None;
                    *session_id = None;
                    *pty_instance = None;
                    *pty_id = None;
                } else {
                    // Still held (or the host is unreachable, and a Retry
                    // joins it later). A React-era leaf saved only the
                    // instance and id: complete it into a hosted target.
                    *host_id = Some(HostId(HOSTED_HOST.to_string()));
                    if session_id.is_none() {
                        *session_id = pty_id.map(|id| SessionId(format!("host-{id}")));
                    }
                }
            } else if is_local_host(host_id) {
                *host_id = None;
                *session_id = None;
                *pty_instance = None;
                *pty_id = None;
            }
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                clear_local_pane_targets_in_tree(child, hosted);
            }
        }
    }
}

/// Local shells die with the previous process: their targets are cleared.
/// Hosted targets stay while the host (`hosted`, `None` when unreachable)
/// still holds their shell.
pub(crate) fn clear_local_pane_targets(model: &mut Workspace, hosted: Option<&HostedShells>) {
    for space in model.spaces_mut() {
        for tab in &mut space.tabs {
            if let TabKind::Terminal(terminal) = &mut tab.kind {
                clear_local_pane_targets_in_tree(&mut terminal.tree, hosted);
            }
        }
    }
}

/// A saved pane whose shell lives in the terminal host, and where it shows.
pub(crate) struct HostedLeaf {
    pub target: Target,
    pub tab_id: TabId,
    pub leaf_id: u32,
    pub blocks: bool,
    pub private: bool,
}

pub(crate) fn hosted_leaves(model: &Workspace) -> Vec<HostedLeaf> {
    let mut out = Vec::new();
    for space in model.spaces() {
        for tab in &space.tabs {
            let TabKind::Terminal(terminal) = &tab.kind else {
                continue;
            };
            let mut panes = Vec::new();
            collect_pane_projections(space.meta.id.as_str(), tab.id, &terminal.tree, &mut panes);
            out.extend(panes.into_iter().filter_map(|pane| {
                let target = pane.target?;
                crate::modules::pty::hosted_client::is_hosted(target.host_id.as_str()).then_some(HostedLeaf {
                    target,
                    tab_id: tab.id,
                    leaf_id: pane.leaf_id,
                    blocks: terminal.blocks,
                    private: terminal.private,
                })
            }));
        }
    }
    out
}

fn clear_target_into(node: &mut tyller_state::workspace::PaneNode, target: &Target) -> bool {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            if pane_id.as_ref() != Some(&target.pane.pane_id) || *pty_id != Some(target.pty_id) {
                return false;
            }
            *host_id = None;
            *session_id = None;
            *pty_instance = None;
            *pty_id = None;
            true
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            children.iter_mut().any(|child| clear_target_into(child, target))
        }
    }
}

/// Who is reattaching a detached shell: a desktop window or a granted browser.
#[derive(Clone, Copy)]
pub(crate) enum ReattachOrigin<'a> {
    Window(&'a str),
    Browser {
        space_id: &'a str,
        space_ids: &'a std::collections::BTreeSet<String>,
    },
}

#[derive(Debug)]
struct ReattachModelStep {
    tab_id: u32,
    space_id: String,
    leaf_id: u32,
    blocks: bool,
    target: Target,
}

/// Opens or focuses the tab for a reattached shell and returns it with its Space.
#[allow(clippy::too_many_arguments)]
fn reattach_model_step(
    model: &mut Workspace,
    origin: ReattachOrigin<'_>,
    saved: Option<&HostedLeaf>,
    app_id: u32,
    instance: &str,
    window_exists: impl Fn(&str) -> bool,
    now: f64,
) -> Result<ReattachModelStep, String> {
    if let Some(leaf) = saved {
        let space_id = leaf.target.pane.space_id.0.clone();
        let space = model
            .spaces()
            .iter()
            .find(|space| space.meta.id == space_id)
            .ok_or("saved terminal space no longer exists")?;
        let space_window = space.meta.terminal_window().to_owned();
        match origin {
            ReattachOrigin::Window(caller) => {
                if !window_exists(&space_window) {
                    return Err("the original terminal window is unavailable".into());
                }
                if caller != "settings" && caller != space_window {
                    return Err("the original terminal belongs to a different workspace window".into());
                }
            }
            ReattachOrigin::Browser { space_ids, .. } => {
                if !space_ids.contains(&space_id) {
                    return Err("terminal belongs to a space not granted to this device".into());
                }
                if !space.meta.env.is_local() {
                    return Err("a terminal of this computer opens only in a local space".into());
                }
            }
        }
        match origin {
            ReattachOrigin::Window(_) => {
                model
                    .apply_in_window(
                        &space_window,
                        WorkspaceCommand::SwitchSpace { space_id: space_id.clone() },
                        now,
                    )
                    .map_err(|error| format!("{error:?}"))?;
                model
                    .apply_in_window(
                        &space_window,
                        WorkspaceCommand::FocusTab { tab_id: leaf.tab_id },
                        now,
                    )
                    .map_err(|error| format!("{error:?}"))?;
            }
            ReattachOrigin::Browser { .. } => {
                model
                    .apply_for_browser(WorkspaceCommand::FocusTab { tab_id: leaf.tab_id }, now)
                    .map_err(|error| format!("{error:?}"))?;
            }
        }
        return Ok(ReattachModelStep {
            tab_id: leaf.tab_id,
            space_id,
            leaf_id: leaf.leaf_id,
            blocks: leaf.blocks,
            target: leaf.target.clone(),
        });
    }

    let space = match origin {
        ReattachOrigin::Window(caller) => {
            if let Some(space_id) = crate::space_id_from_label(caller) {
                model.spaces().iter().find(|space| space.meta.id == space_id)
            } else if caller == "main" {
                model
                    .active_id()
                    .and_then(|id| model.spaces().iter().find(|space| space.meta.id == id && space.meta.terminal_window() == "main"))
                    .or_else(|| model.spaces().iter().find(|space| space.meta.terminal_window() == "main"))
            } else {
                model.active_id().and_then(|id| model.spaces().iter().find(|space| space.meta.id == id))
            }
            .filter(|space| window_exists(space.meta.terminal_window()))
            .or_else(|| {
                model
                    .spaces()
                    .iter()
                    .find(|space| space.meta.terminal_window() == "main" && window_exists("main"))
            })
            .ok_or("no local workspace space is available to reattach this terminal")?
        }
        ReattachOrigin::Browser { space_id, space_ids } => {
            if !space_ids.contains(space_id) {
                return Err("space not granted".into());
            }
            model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .ok_or("no local workspace space is available to reattach this terminal")?
        }
    };
    let space_id = space.meta.id.clone();
    let root = space.meta.root.clone();
    let space_window = space.meta.terminal_window().to_owned();
    let local = space.meta.env.is_local();
    if let ReattachOrigin::Browser { .. } = origin {
        if !local {
            return Err("a terminal of this computer opens only in a local space".into());
        }
    }
    if let ReattachOrigin::Window(caller) = origin {
        if caller != "settings" && caller != space_window {
            return Err("the selected workspace belongs to a different window".into());
        }
    }
    let open = WorkspaceCommand::OpenTab {
        space_id: space_id.clone(),
        activate: true,
        tab: OpenTab::Terminal { cwd: root, blocks: false, private: false, shell: None },
    };
    let opened = match origin {
        ReattachOrigin::Window(_) => model.apply_in_window(&space_window, open, now),
        ReattachOrigin::Browser { .. } => model.apply_for_browser(open, now),
    };
    let tab_id = opened
        .map_err(|error| format!("{error:?}"))?
        .ok_or("workspace did not create a terminal tab")?;
    let mut panes = Vec::new();
    for tab in model.spaces().iter().flat_map(|space| &space.tabs).filter(|tab| tab.id == tab_id) {
        if let TabKind::Terminal(terminal) = &tab.kind {
            collect_pane_projections(&space_id, tab_id, &terminal.tree, &mut panes);
        }
    }
    let pane = panes.into_iter().next().ok_or("new terminal tab has no pane")?;
    let target = Target {
        pane: pane.pane,
        host_id: HostId(HOSTED_HOST.to_owned()),
        session_id: SessionId(format!("host-{app_id}")),
        pty_instance: tyller_state::workspace::PtyInstanceId(instance.to_owned()),
        pty_id: app_id,
    };
    match write_target(model, &target) {
        TargetWrite::Changed | TargetWrite::Unchanged => {}
        _ => return Err("new terminal pane could not claim the detached session".into()),
    }
    Ok(ReattachModelStep {
        tab_id,
        space_id,
        leaf_id: pane.leaf_id,
        blocks: false,
        target,
    })
}

impl WorkspaceService {
    /// Claims a host terminal and binds it to an existing original pane when
    /// one remains, otherwise creates a normal workspace tab targeting that
    /// same PTY. The workspace mutation is rolled back if the exclusive host
    /// attach fails, so no replacement shell is ever created.
    pub(crate) fn reattach_detached(
        &self,
        app: &AppHandle,
        ptys: &PtyState,
        caller: &str,
        wire_id: u64,
        started_ms: u64,
        instance: &str,
    ) -> Result<u32, String> {
        self.reattach_detached_inner(
            app,
            ptys,
            ReattachOrigin::Window(caller),
            wire_id,
            started_ms,
            instance,
        )
        .map(|(tab_id, _)| tab_id)
    }

    /// Browser reattach: the page's space and any saved pane space must be
    /// granted to the device, and the shell opens in the page's space.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reattach_detached_for_scope(
        &self,
        app: &AppHandle,
        ptys: &PtyState,
        scope: &AccessScope,
        space_id: &str,
        wire_id: u64,
        started_ms: u64,
        instance: &str,
    ) -> Result<(u32, String), String> {
        if !scope.space_ids.contains(space_id) {
            return Err("space not granted".into());
        }
        self.reattach_detached_inner(
            app,
            ptys,
            ReattachOrigin::Browser {
                space_id,
                space_ids: &scope.space_ids,
            },
            wire_id,
            started_ms,
            instance,
        )
    }

    fn reattach_detached_inner(
        &self,
        app: &AppHandle,
        ptys: &PtyState,
        origin: ReattachOrigin<'_>,
        wire_id: u64,
        started_ms: u64,
        instance: &str,
    ) -> Result<(u32, String), String> {
        let app_id = crate::modules::pty::hosted_ids::app_id(wire_id)?;
        let service = self.clone();
        self.with_session(|session| {
            let original = session.model.clone();
            let existing: Vec<_> = hosted_leaves(&session.model)
                .into_iter()
                .filter(|leaf| leaf.target.pty_id == app_id)
                .collect();
            if existing.len() > 1 {
                return Err("terminal ownership is ambiguous across workspace panes".into());
            }
            let saved = existing.into_iter().next();
            if let Some(leaf) = &saved {
                if leaf.private {
                    return Err("private terminal sessions cannot be listed or reattached here".into());
                }
                if leaf.target.pty_instance.as_str() != instance {
                    return Err("saved pane belongs to a different terminal host instance".into());
                }
            }
            let ReattachModelStep {
                tab_id,
                space_id: holding_space,
                leaf_id,
                blocks,
                target,
            } = reattach_model_step(
                &mut session.model,
                origin,
                saved.as_ref(),
                app_id,
                instance,
                |label| app.get_webview_window(label).is_some(),
                now(),
            )?;

            if let Err(error) = crate::modules::pty::hosted_client::attach_detached(
                ptys, app, "main", app_id, (Some(leaf_id), Some(tab_id)), blocks,
                (started_ms, instance),
            ) {
                session.model = original;
                return Err(error);
            }
            if let Err(error) = ptys.record_workspace_target(target.clone()) {
                ptys.forget_hosted_attachment(app_id, &target);
                session.model = original;
                return Err(error);
            }
            let before = view_bytes(&original);
            if let Err(error) = session.commit_publish(
                &app.state::<StateStream>(),
                std::slice::from_ref(&target.pane.space_id.0),
                &before,
            ) {
                ptys.forget_hosted_attachment(app_id, &target);
                session.model = original;
                return Err(error);
            }
            service.changed(session);
            Ok((tab_id, holding_space))
        })
    }

    pub(crate) fn protected_hosted_ids(&self) -> std::collections::HashSet<u64> {
        self.with_session(|session| Ok(hosted_leaves(&session.model).into_iter()
            .map(|leaf| u64::from(leaf.target.pty_id))
            .collect())).unwrap_or_default()
    }

    /// Where a saved hosted pane shows, to join its shell.
    pub(crate) fn hosted_leaf(&self, pane: &PaneKey) -> Option<HostedLeaf> {
        self.with_session(|session| Ok(hosted_leaves(&session.model)))
            .ok()?
            .into_iter()
            .find(|leaf| &leaf.target.pane == pane)
    }

    /// Resets every space shown in `label` back to main.
    pub(crate) fn reset_space_views_of(&self, app: &AppHandle, label: &str) {
        let ids = self.with_session(|session| {
            session.pending_plans.remove(label);
            let ids = session.model.reset_space_views_of(label);
            if !ids.is_empty() {
                bump_stamp(session).ok();
                session.publish(&app.state::<StateStream>(), &ids);
                self.changed(session);
            }
            Ok(ids)
        }).unwrap_or_default();
        let _ = ids;
    }

    /// Forgets a pane's target whose shell is gone, so the pane is `New` and
    /// opens a fresh shell.
    pub(crate) fn clear_target(&self, app: &AppHandle, target: &Target) -> Result<(), String> {
        let space_id = target.pane.space_id.0.clone();
        self.with_session(|session| {
            let mut cleared = false;
            for space in session.model.spaces_mut() {
                if space.meta.id != space_id {
                    continue;
                }
                for tab in &mut space.tabs {
                    if let TabKind::Terminal(terminal) = &mut tab.kind {
                        cleared |= clear_target_into(&mut terminal.tree, target);
                    }
                }
            }
            if cleared {
                bump_stamp(session)?;
                session.publish(&app.state::<StateStream>(), std::slice::from_ref(&space_id));
                self.changed(session);
            }
            Ok(())
        })
    }
}

fn move_pane_records<R: tauri::Runtime>(
    app: &AppHandle<R>,
    space: &tyller_state::workspace::Space,
    from: &str,
    tab_id: Option<u32>,
) {
    let ptys = app.state::<PtyState>();
    let mut panes = Vec::new();
    for tab in &space.tabs {
        if let TabKind::Terminal(term) = &tab.kind {
            if tab_id.map_or(term.private, |id| tab.id == id) {
                collect_pane_projections(&space.meta.id, tab.id, &term.tree, &mut panes);
            }
        }
    }
    for target in panes.into_iter().filter_map(|pane| pane.target) {
        ptys.move_pane(from, &target);
    }
}

fn collect_pane_projections(
    space_id: &str,
    tab_id: TabId,
    node: &tyller_state::workspace::PaneNode,
    out: &mut Vec<PaneProjection>,
) {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            id,
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let Some(pane_id) = pane_id else { return };
            let pane = PaneKey {
                space_id: DurableSpaceId(space_id.to_owned()),
                pane_id: pane_id.clone(),
            };
            let target = match (host_id, session_id, pty_instance, pty_id) {
                (Some(h), Some(s), Some(p), Some(id)) => Some(Target {
                    pane: pane.clone(),
                    host_id: h.clone(),
                    session_id: s.clone(),
                    pty_instance: p.clone(),
                    pty_id: *id,
                }),
                _ => None,
            };
            let status = if target.is_some() {
                PaneStatus::Available
            } else if host_id.is_some()
                || session_id.is_some()
                || pty_instance.is_some()
                || pty_id.is_some()
            {
                PaneStatus::Disconnected
            } else {
                PaneStatus::New
            };
            out.push(PaneProjection {
                pane,
                tab_id,
                leaf_id: *id,
                target,
                status,
            });
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                collect_pane_projections(space_id, tab_id, child, out);
            }
        }
    }
}

enum TargetWrite {
    Changed,
    Unchanged,
    NotFound,
    Conflict,
}

/// The shell starts without the lock, so a tab switch or a rename may come in
/// between. Only the pane itself decides whether the shell still belongs there.
fn bind_target(session: &mut Session, base: &Stamp, target: &Target) -> Result<TargetWrite, String> {
    if session.stamp.boot_id != base.boot_id {
        check_base(&session.stamp, base)?;
    }
    Ok(write_target(&mut session.model, target))
}

fn write_target(model: &mut Workspace, target: &Target) -> TargetWrite {
    for space in model.spaces_mut() {
        if space.meta.id != target.pane.space_id.0 {
            continue;
        }
        for tab in &mut space.tabs {
            let TabKind::Terminal(terminal) = &mut tab.kind else {
                continue;
            };
            match write_target_into(&mut terminal.tree, target) {
                TargetWrite::NotFound => continue,
                other => return other,
            }
        }
        return TargetWrite::NotFound;
    }
    TargetWrite::NotFound
}

fn write_target_into(node: &mut tyller_state::workspace::PaneNode, target: &Target) -> TargetWrite {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            if pane_id.as_ref() != Some(&target.pane.pane_id) {
                return TargetWrite::NotFound;
            }
            let existing = match (&*host_id, &*session_id, &*pty_instance, &*pty_id) {
                (Some(h), Some(s), Some(p), Some(id)) => Some(Target {
                    pane: target.pane.clone(),
                    host_id: h.clone(),
                    session_id: s.clone(),
                    pty_instance: p.clone(),
                    pty_id: *id,
                }),
                _ => None,
            };
            if let Some(existing) = &existing {
                if existing == target {
                    return TargetWrite::Unchanged;
                }
                return TargetWrite::Conflict;
            }
            *host_id = Some(target.host_id.clone());
            *session_id = Some(target.session_id.clone());
            *pty_instance = Some(target.pty_instance.clone());
            *pty_id = Some(target.pty_id);
            TargetWrite::Changed
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                match write_target_into(child, target) {
                    TargetWrite::NotFound => continue,
                    other => return other,
                }
            }
            TargetWrite::NotFound
        }
    }
}
#[cfg(test)]
pub(crate) fn install_test_session(service: &WorkspaceService, model: Workspace, path: PathBuf) {
    let mut slot = service.0.session.lock().unwrap();
    *slot = Some(Session {
        model,
        path,
        pending_plans: std::collections::HashMap::new(),
        generation: 1,
        saved: 0,
        deadline: Instant::now(),
        scheduled: false,
        stamp: Stamp::new(BootId("test-boot".into())),
        pty_base: None,
    });
}

#[cfg(test)]
#[path = "tests/service.rs"]
mod tests;

pub(crate) mod remote_spaces;

/// Tabs `/app/` sees: every terminal (private ones too, as in React), and
/// the editor, Markdown, preview, Git graph, AI diff and Git diff tabs it
/// may open itself (owner decisions 2026-12-17).
pub(crate) fn remote_visible(kind: &TabKind) -> bool {
    matches!(kind,
        TabKind::Terminal(_)
        | TabKind::Editor { .. }
        | TabKind::Markdown { .. }
        | TabKind::Preview { .. }
        | TabKind::GitHistory { .. }
        | TabKind::Review { .. }
        | TabKind::GitCommitFile { .. }
        | TabKind::GitDiff { .. }
    )
}

#[cfg(test)]
mod remote_visible_tests {
    use super::*;

    #[test]
    fn app_sees_the_tabs_it_may_open() {
        let editor = TabKind::Editor {
            path: "/w/a.rs".into(),
            dirty: false,
            preview: false,
            override_language: None,
        };
        assert!(remote_visible(&editor));
        // Private terminals too, as in React (owner, 2026-12-17).
        let private = TabKind::Terminal(tyller_state::workspace::TerminalTab {
            active_leaf_id: 1,
            tree: tyller_state::workspace::PaneNode::leaf(1, None),
            cwd: None,
            blocks: false,
            private: true,
            custom_title: None,
            shell: None,
        });
        assert!(remote_visible(&private));
        assert!(remote_visible(&TabKind::Preview { url: "http://localhost:3000".into() }));
        assert!(remote_visible(&TabKind::GitHistory { repo_root: "/w".into() }));
        assert!(remote_visible(&TabKind::Review { repo_root: "/w".into() }));
        assert!(remote_visible(&TabKind::GitDiff {
            path: "/w/a.rs".into(),
            repo_root: "/w".into(),
            mode: tyller_state::workspace::GitDiffMode::Worktree,
            original_path: None,
            preview: false,
        }));
    }
}

mod worker_tabs;
mod worker_roles;
mod skill_import;
mod team_store;
mod worker_request;
#[allow(dead_code)] // S4 wires the task list.
mod task_list;
pub(crate) mod worker_host;
pub(crate) mod usage;
pub(crate) mod cli_decision;

#[cfg(test)]
mod reattach_model_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn add_space(model: &mut Workspace, name: &str, env: WorkspaceEnv) -> String {
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: name.into(),
                    root: Some("/launch".into()),
                    env,
                },
                1.0,
            )
            .unwrap();
        model.active_id().unwrap().to_owned()
    }

    fn first_tab(model: &Workspace, space_id: &str) -> u32 {
        model
            .spaces()
            .iter()
            .find(|space| space.meta.id == space_id)
            .unwrap()
            .tabs[0]
            .id
    }

    fn hosted_leaf_at(model: &Workspace, space_id: &str, tab_id: u32) -> HostedLeaf {
        let mut panes = Vec::new();
        for tab in model.spaces().iter().flat_map(|space| &space.tabs).filter(|tab| tab.id == tab_id) {
            if let TabKind::Terminal(terminal) = &tab.kind {
                collect_pane_projections(space_id, tab_id, &terminal.tree, &mut panes);
            }
        }
        let pane = panes.into_iter().next().unwrap();
        HostedLeaf {
            target: Target {
                pane: pane.pane,
                host_id: HostId(HOSTED_HOST.to_owned()),
                session_id: SessionId("host-7".into()),
                pty_instance: tyller_state::workspace::PtyInstanceId("inst".into()),
                pty_id: 7,
            },
            tab_id,
            leaf_id: pane.leaf_id,
            blocks: false,
            private: false,
        }
    }

    #[test]
    fn browser_reattach_focuses_saved_pane_in_space_shown_by_page() {
        let mut model = Workspace::new();
        let a = add_space(&mut model, "A", WorkspaceEnv::Local);
        let tab = first_tab(&model, &a);
        let leaf = hosted_leaf_at(&model, &a, tab);
        let label = "remote-dev-tab";
        assert_eq!(model.host_main_spaces(label, |_| true).len(), 1);
        let before_active = model.active_id().map(str::to_owned);
        let ids = BTreeSet::from([a.clone()]);
        let step = reattach_model_step(
            &mut model,
            ReattachOrigin::Browser { space_id: &a, space_ids: &ids },
            Some(&leaf),
            7,
            "inst",
            |_| false,
            2.0,
        )
        .unwrap();
        assert_eq!(step.tab_id, tab);
        assert_eq!(step.space_id, a);
        assert_eq!(model.active_id().map(str::to_owned), before_active);
    }

    #[test]
    fn browser_reattach_in_main_space_keeps_active_space() {
        let mut model = Workspace::new();
        let a = add_space(&mut model, "A", WorkspaceEnv::Local);
        let b = add_space(&mut model, "B", WorkspaceEnv::Local);
        let ids = BTreeSet::from([a.clone(), b.clone()]);
        let step = reattach_model_step(
            &mut model,
            ReattachOrigin::Browser { space_id: &a, space_ids: &ids },
            None,
            7,
            "inst",
            |_| false,
            2.0,
        )
        .unwrap();
        assert_eq!(step.space_id, a);
        assert_eq!(model.space_for_tab(step.tab_id).unwrap().meta.id, a);
        assert_eq!(model.active_id(), Some(b.as_str()));
    }

    #[test]
    fn browser_reattach_refuses_ssh_space_without_changes() {
        let mut model = Workspace::new();
        let ssh = add_space(
            &mut model,
            "Remote",
            WorkspaceEnv::Ssh { host: tyller_state::workspace::SshHost::try_from("box").unwrap() },
        );
        let ids = BTreeSet::from([ssh.clone()]);
        let before = view_bytes(&model);
        let err = reattach_model_step(
            &mut model,
            ReattachOrigin::Browser { space_id: &ssh, space_ids: &ids },
            None,
            7,
            "inst",
            |_| false,
            2.0,
        )
        .unwrap_err();
        assert_eq!(err, "a terminal of this computer opens only in a local space");
        assert_eq!(view_bytes(&model), before);
    }

    #[test]
    fn desktop_reattach_switches_to_saved_pane_space() {
        let mut model = Workspace::new();
        let a = add_space(&mut model, "A", WorkspaceEnv::Local);
        let tab = first_tab(&model, &a);
        let leaf = hosted_leaf_at(&model, &a, tab);
        let b = add_space(&mut model, "B", WorkspaceEnv::Local);
        assert_eq!(model.active_id(), Some(b.as_str()));
        let step = reattach_model_step(
            &mut model,
            ReattachOrigin::Window("main"),
            Some(&leaf),
            7,
            "inst",
            |_| true,
            3.0,
        )
        .unwrap();
        assert_eq!(step.tab_id, tab);
        assert_eq!(step.space_id, a);
        assert_eq!(model.active_id(), Some(a.as_str()));
    }
}

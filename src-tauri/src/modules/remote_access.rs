//! Integrator-owned `AccessProvider` for web_remote (Solid scoped access).
//!
//! Builds scoped snapshots from `WorkspaceService::remote_snapshot` and live
//! `PtyState` sessions, verifies device/grant against the device store, keeps
//! a scope-specific versioned cache keyed by device and grant epoch, and
//! performs scoped tab mutations under the workspace mutation guard.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tauri::Manager;
use tokio::sync::watch;

use super::explorer;
use super::pty::PtyState;
use super::state_stream::{StateStream, TopicDemand};
use super::sysmon;
use super::web_remote::access::{AccessError, AccessProvider, AccessScope};
use super::web_remote::app::scoped;
use super::web_remote::tabs::TabSnapshot;
use super::web_remote::WebRemoteState;
use super::workspace::WorkspaceEnv;
use super::workspace_state::remote_spaces::{PageLooks, PageSpaces};
use super::workspace_state::WorkspaceService;

mod bell;
mod documents;
mod files;
mod folders;
mod grants;
mod hosted;
mod invoke;
mod resources;
mod spaces;
mod topics;
mod workspace_command;

use documents::*;
use files::*;
#[cfg(test)]
use folders::*;
pub(crate) use grants::*;
#[cfg(test)]
use hosted::*;
use invoke::*;
#[cfg(test)]
use resources::*;
use topics::*;

pub fn web_remote_state() -> WebRemoteState {
    WebRemoteState::default()
}

impl super::state_stream::RemoteDocuments for SolidAccess {
    fn owns(&self, label: &str, token: &str) -> bool {
        let docs = self.documents.lock().unwrap();
        let Some(doc) = docs.get(token) else {
            return false;
        };
        // Label must be this document's live relay label.
        scoped::relay_label(&self.app, &doc_scope(doc)).is_ok_and(|l| l == label)
    }
    fn touch(&self) {
        SolidAccess::touch(self);
    }
    fn touch_topic(&self, label: &str, topic: &str) {
        SolidAccess::touch_topic(self, label, topic);
    }
}

pub fn attach(app: &tauri::AppHandle) {
    let access = Arc::new(SolidAccess::new(app.clone()));
    let state = app.state::<WebRemoteState>();
    state.attach_access(access.clone());
    let docs_holder: Arc<dyn super::state_stream::RemoteDocuments> = access.clone();
    app.state::<super::state_stream::StateStream>()
        .attach_remote_docs(docs_holder);
    // Session teardown releases this document's explorer roots.
    let hook_target = access.clone();
    state.hook_sessions_on_retire(move |label: &str| hook_target.drop_by_label_public(label));
    // Watch workspace commits, PTY lifecycle and device revisions so monitor
    // streams and scoped commands wake immediately.
    let workspace = app.state::<WorkspaceService>().subscribe_invalidation();
    let pty = app.state::<PtyState>().subscribe_invalidation();
    let devices = state.devices().subscribe();
    let chat_app = app.clone();
    // Settings change outside the workspace model; a cheap fingerprint of
    // the global topics wakes /app/ polls when the desktop edits them.
    let settings_access = access.clone();
    let settings_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last: Option<u64> = None;
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        loop {
            tick.tick().await;
            let stream = settings_app.state::<StateStream>();
            use std::hash::{Hash as _, Hasher as _};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for topic in scoped::GLOBAL_APP_TOPICS {
                stream
                    .topic_value(topic)
                    .map(|value| value.to_string())
                    .hash(&mut hasher);
            }
            let print = hasher.finish();
            if last.is_some_and(|previous| previous != print) {
                settings_access.touch();
            }
            last = Some(print);
        }
    });
    tauri::async_runtime::spawn(async move {
        let mut workspace = workspace;
        let mut pty = pty;
        let mut devices = devices;
        loop {
            tokio::select! {
                changed = workspace.changed() => { if changed.is_err() { break; } }
                changed = pty.changed() => { if changed.is_err() { break; } }
                changed = devices.changed() => {
                    if changed.is_err() { break; }
                    let app = chat_app.clone();
                    let _ = crate::modules::fs::blocking(move || {
                        super::workspace_state::coordinator_bot::permissions_changed(&app);
                        Ok(())
                    }).await;
                }
            }
            access.touch();
        }
    });
}

struct CachedSnapshot {
    version: u64,
    stamp: tyller_state::workspace::Stamp,
    tabs: Vec<super::web_remote::tabs::RemoteTabEntry>,
}

pub struct SolidAccess {
    app: tauri::AppHandle,
    cache: Mutex<HashMap<(String, u64), CachedSnapshot>>,
    changes: watch::Sender<u64>,
    _changes_keepalive: watch::Receiver<u64>,
    documents: crate::modules::web_remote::app::scoped::DocumentMap,
    /// The space each page showed last, by relay label.
    seen_spaces: Mutex<HashMap<String, String>>,
    /// Relay labels already created, so cloning sessions reuse them.
    labels: Mutex<HashMap<String, String>>,
    /// Scoped resource snapshot throttle (per device sample, per space walk).
    resources: Arc<Mutex<ResourceCache>>,
}

/// Per-device system samples (>=5 s apart) and per-space folder walks
/// (>=60 s apart, one walk in flight, detached). `sampledAt` is ms since epoch.
#[derive(Default)]
struct ResourceCache {
    samples: HashMap<String, (super::sysmon::ResourceUsage, u64)>,
    walks: HashMap<String, FolderWalk>,
}

struct FolderWalk {
    started: std::time::Instant,
    done: bool,
    bytes: Option<u64>,
    truncated: bool,
}

/// 5 s between real system samples; inside the window the cached one is reused.
const RESOURCE_SAMPLE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);
/// 60 s between folder walks for the same space.
const RESOURCE_WALK_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
/// Largest file `fs_read_file_scoped` returns.
const MAX_SCOPED_READ: u64 = 2 * 1024 * 1024;

impl SolidAccess {
    fn new(app: tauri::AppHandle) -> Self {
        let (changes, keepalive) = watch::channel(0u64);
        Self {
            app,
            cache: Mutex::new(HashMap::new()),
            changes,
            _changes_keepalive: keepalive,
            documents: Mutex::new(HashMap::new()),
            seen_spaces: Mutex::new(HashMap::new()),
            labels: Mutex::new(HashMap::new()),
            resources: Arc::new(Mutex::new(ResourceCache::default())),
        }
    }

    fn workspace_service(&self) -> tauri::State<'_, WorkspaceService> {
        self.app.state::<WorkspaceService>()
    }

    fn relay_label_of(&self, scope: &AccessScope) -> Result<String, AccessError> {
        scoped::relay_label(&self.app, scope)
    }
}

/// Cap on one directory listing; `truncated` says the rest was dropped.
#[cfg(test)]
const MAX_DIR_ENTRIES: usize = 500;

impl AccessProvider for SolidAccess {
    fn current(&self, scope: &AccessScope) -> bool {
        self.scope_error(scope).is_none()
    }

    fn refusal(&self, scope: &AccessScope) -> Option<AccessError> {
        self.scope_error(scope)
            .map(|error| match error.code.as_str() {
                "workspace_unavailable" => error,
                _ => AccessError::unassigned(),
            })
    }

    fn boot_id(&self) -> Option<String> {
        let stamp = self.workspace_service().remote_stamp().ok()?;
        Some(stamp.boot_id.as_str().to_string())
    }

    fn snapshot(&self, scope: &AccessScope) -> Result<TabSnapshot, AccessError> {
        Ok(self.cached_snapshot(scope)?.0)
    }

    fn image_target(&self, scope: &AccessScope, id: u32) -> Option<(WorkspaceEnv, String)> {
        let snapshot = self.snapshot(scope).ok()?;
        let tab = snapshot
            .tabs
            .iter()
            .find(|entry| entry.tab.panes.iter().any(|pane| pane.pty_id == Some(id)))?;
        let (_, env) = self
            .workspace_service()
            .space_root_env(tab.tab.space_id.as_deref()?)?;
        let session = self.app.state::<PtyState>().session_handle(id)?;
        Some((env, session.shell_program.clone()))
    }

    fn authorize_pty(&self, scope: &AccessScope, pty_id: u32) -> Result<(), AccessError> {
        let snapshot = self.snapshot(scope)?;
        let listed_leaf = snapshot
            .tabs
            .iter()
            .flat_map(|entry| entry.tab.panes.iter())
            .find(|pane| pane.pty_id == Some(pty_id))
            .map(|pane| pane.leaf_id);
        let Some(leaf_id) = listed_leaf else {
            return Err(AccessError::not_found("No such terminal."));
        };
        let pty = self.app.state::<PtyState>();
        // Pin the generation: the live session must be the very one the
        // pane was created with (owner "main", same pane leaf, and the
        // recorded target's numeric id + instance). A recycled numeric
        // PTY id bound to a different pane/instance is rejected.
        let live = pty.session_handle(pty_id).is_some_and(|session| {
            session.owner.as_ref() == "main" && session.pane_id == Some(leaf_id)
        }) && pty.owner_panes().iter().any(|pane| {
            let session_ok = pty
                .session_handle(pty_id)
                .is_some_and(|session| session.pane_id == Some(leaf_id));
            session_ok
                && pty.owner_target(pane).is_some_and(|target| {
                    target.pane.pane_id.0 == pane.pane_id.0 && target_names_pty(&target, pty_id)
                })
        });
        if !live {
            return Err(AccessError::not_found("No such terminal."));
        }
        Ok(())
    }

    fn granted_space_roots_for_token(&self, token: &str) -> Vec<(String, std::path::PathBuf)> {
        self.granted_space_roots_for_token(token)
    }

    fn granted_space_roots(&self, scope: &AccessScope) -> Vec<std::path::PathBuf> {
        let mut roots = Vec::new();
        for space_id in &scope.space_ids {
            let Some((root, env)) = self.workspace_service().space_root_env(space_id) else {
                continue;
            };
            let Some(root) = root else {
                continue;
            };
            if !matches!(env, WorkspaceEnv::Local) {
                continue;
            }
            let Ok(canon) = std::fs::canonicalize(&root) else {
                continue;
            };
            roots.push(canon);
        }
        roots
    }

    fn granted_ssh_space_roots(&self, scope: &AccessScope) -> Vec<(String, String)> {
        ssh_space_roots_for_scope(&self.workspace_service(), scope)
    }

    fn all_space_ids(&self) -> BTreeSet<String> {
        self.workspace_service()
            .remote_inventory()
            .map(|spaces| spaces.into_iter().map(|space| space.id).collect())
            .unwrap_or_default()
    }

    fn open_shell_tab(
        &self,
        scope: &AccessScope,
        space_id: &str,
        shell: &str,
        expected_version: u64,
    ) -> Result<u32, AccessError> {
        if !super::pty::pty_list_shells()
            .iter()
            .any(|s| s.path == shell)
        {
            return Err(AccessError::invalid_request("Unknown shell."));
        }
        let (snapshot, stamp) = self.cached_snapshot(scope)?;
        if expected_version != snapshot.version {
            return Err(AccessError::stale_revision("Tab snapshot is stale."));
        }
        self.check_device(scope)?;
        self.use_shown_tab(scope, space_id)?;
        let workspace = self.app.state::<WorkspaceService>();
        let tab_id = workspace.remote_open_tab(
            &self.app,
            scope,
            space_id,
            "terminal",
            Some(shell.to_string()),
            &stamp,
        )?;
        self.open_vacant_leaves(
            &workspace,
            space_id,
            tab_id,
            false,
            None,
            (Some(shell.to_string()), None),
        );
        Ok(tab_id)
    }

    fn launch_agents(
        &self,
        scope: &AccessScope,
        space_id: &str,
        title: &str,
        instances: u8,
        command: &str,
        expected_version: u64,
    ) -> Result<u32, AccessError> {
        let command = agent_command(command)?;
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 64 || title.chars().any(char::is_control) {
            return Err(AccessError::invalid_request("Invalid agent title."));
        }
        let (snapshot, stamp) = self.cached_snapshot(scope)?;
        if expected_version != snapshot.version {
            return Err(AccessError::stale_revision("Tab snapshot is stale."));
        }
        self.check_device(scope)?;
        self.use_shown_tab(scope, space_id)?;
        let workspace = self.app.state::<WorkspaceService>();
        let tab_id = workspace
            .remote_open_agent_group(&self.app, scope, space_id, title, instances, &stamp)?;
        self.open_vacant_leaves(
            &workspace,
            space_id,
            tab_id,
            false,
            Some(command),
            (None, None),
        );
        Ok(tab_id)
    }

    fn tab_action(
        &self,
        scope: &AccessScope,
        action: &str,
        space_id: Option<&str>,
        tab_id: Option<u32>,
        mode: &str,
        expected_version: u64,
        confirmed: bool,
    ) -> Result<Option<u32>, AccessError> {
        let (snapshot, stamp) = self.cached_snapshot(scope)?;
        if expected_version != snapshot.version {
            return Err(AccessError::stale_revision("Tab snapshot is stale."));
        }
        let workspace = self.app.state::<WorkspaceService>();
        match action {
            "new" => {
                let space_id =
                    space_id.ok_or_else(|| AccessError::invalid_request("Missing spaceId."))?;
                self.check_device(scope)?;
                self.use_shown_tab(scope, space_id)?;
                let tab_id =
                    workspace.remote_open_tab(&self.app, scope, space_id, mode, None, &stamp)?;
                // Newly created vacant leaf: one main-owned open at 80x24.
                // pty_open_view records the target and notifies subscribers
                // (record_target publishes); disconnected panes never spawn.
                self.open_vacant_leaf(&workspace, space_id, tab_id, mode == "blocks");
                Ok(Some(tab_id))
            }
            "close" => {
                self.check_device(scope)?;
                let tab_id =
                    tab_id.ok_or_else(|| AccessError::invalid_request("Missing tabId."))?;
                if mode == "group" {
                    let all = tyller_state::workspace::close::CloseTarget::Group { tab_id };
                    return workspace
                        .remote_close(&self.app, scope, space_id, tab_id, all, &stamp, confirmed)
                        .map(|_| None);
                }
                workspace
                    .remote_close_tab(&self.app, scope, space_id, tab_id, &stamp, confirmed)
                    .map(|_| None)
            }
            _ => Err(AccessError::invalid_request("Unknown tab action.")),
        }
    }

    fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn app_invoke<'a>(
        &'a self,
        scope: AccessScope,
        cmd: String,
        args: serde_json::Value,
    ) -> Pin<Box<dyn Future<Output = Result<serde_json::Value, AccessError>> + Send + 'a>> {
        Box::pin(async move { self.invoke_scoped(&scope, &cmd, &args).await })
    }
}

/// The start command an agent group types into its shells: one line, as
/// the desktop launcher's `validateAgentLaunchCommand` allows.
fn agent_command(command: &str) -> Result<String, AccessError> {
    let command = command.trim();
    if command.is_empty() || command.chars().count() > 256 || command.chars().any(char::is_control)
    {
        return Err(AccessError::invalid_request("Invalid agent command."));
    }
    Ok(command.to_string())
}

/// Scoped snapshot helper.
pub fn scoped_snapshot(
    app: &tauri::AppHandle,
    scope: &AccessScope,
) -> Result<TabSnapshot, AccessError> {
    app.state::<WebRemoteState>().access().snapshot(scope)
}

pub fn spaces_for_scope(spaces: &[String]) -> BTreeSet<String> {
    spaces.iter().cloned().collect()
}

pub(crate) fn null_on_topic_error(topic: &str) -> bool {
    topic.starts_with("explorer:") || topic.starts_with("git:")
}

#[cfg(test)]
mod tests;

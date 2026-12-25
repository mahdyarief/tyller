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
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use tauri::Manager;
use tokio::sync::watch;

use super::explorer;
use super::pty::PtyState;
use super::sysmon;
use super::state_stream::{StateStream, TopicDemand};
use super::web_remote::access::{AccessError, AccessProvider, AccessScope};
use super::web_remote::app::scoped;
use super::workspace::WorkspaceEnv;
use super::web_remote::tabs::TabSnapshot;
use super::web_remote::WebRemoteState;
use super::workspace_state::remote_spaces::{PageLooks, PageSpaces};
use super::workspace_state::WorkspaceService;

fn authorize_space_view(scope: &AccessScope, app_grant: bool, caller: &str, id: &str, label: &str) -> Result<(), AccessError> {
    if !app_grant || !scope.space_ids.contains(id) || (label != "main" && label != caller) {
        return Err(AccessError::denied("space or target window not granted"));
    }
    Ok(())
}

pub fn web_remote_state() -> WebRemoteState {
    WebRemoteState::default()
}

fn bump_docs_for_topic(docs: &mut std::collections::HashMap<String, scoped::RemoteDocument>, topic: &str) -> bool {
    let mut touched = false;
    for doc in docs.values_mut() {
        if doc.subscriptions.contains(topic) {
            doc.bump();
            touched = true;
        }
    }
    touched
}

/// Selects the Space and tab in the documents bound to `scope`, as `openTab` does.
fn select_docs_for_scope(
    docs: &mut HashMap<String, scoped::RemoteDocument>,
    scope: &AccessScope,
    space_id: &str,
    tab_id: u32,
) -> Result<(), AccessError> {
    let tokens: Vec<String> = docs
        .iter()
        .filter(|(_, doc)| doc.matches_scope(scope))
        .map(|(token, _)| token.clone())
        .collect();
    if tokens.is_empty() {
        return Err(scoped::stream_expired("scoped document expired"));
    }
    for token in &tokens {
        if let Some(doc) = docs.get_mut(token) {
            doc.selected_space = Some(space_id.to_string());
            doc.focus_tab(tab_id);
            doc.needs_snapshot = true;
            doc.bump();
        }
    }
    Ok(())
}

/// The Space that has this tab: the one shown, else another granted one.
fn space_with_tab<'a>(
    shown: &'a str,
    granted: impl IntoIterator<Item = &'a String>,
    tab_id: u32,
    view: impl Fn(&str) -> Result<serde_json::Value, AccessError>,
) -> Result<Option<(&'a str, serde_json::Value)>, AccessError> {
    let has_tab = |view: &serde_json::Value| {
        view["tabs"]
            .as_array()
            .is_some_and(|tabs| tabs.iter().any(|tab| tab["id"].as_u64() == Some(tab_id.into())))
    };
    let first = view(shown)?;
    if has_tab(&first) {
        return Ok(Some((shown, first)));
    }
    Ok(granted
        .into_iter()
        .filter(|id| id.as_str() != shown)
        .filter_map(|id| Some((id.as_str(), view(id).ok()?)))
        .find(|(_, view)| has_tab(view)))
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

fn doc_scope(doc: &scoped::RemoteDocument) -> AccessScope {
    AccessScope {
        device_id: doc.device_id.clone(),
        tab: String::new(),
        session_id: doc.session_id.clone(),
        document_id: doc.document_id.clone(),
        grant_epoch: doc.grant_epoch,
        space_ids: Default::default(),
    }
}

pub fn attach(app: &tauri::AppHandle) {
    let access = Arc::new(SolidAccess::new(app.clone()));
    let state = app.state::<WebRemoteState>();
    state.attach_access(access.clone());
    let docs_holder: Arc<dyn super::state_stream::RemoteDocuments> = access.clone();
    app.state::<super::state_stream::StateStream>().attach_remote_docs(docs_holder);
    // Session teardown releases this document's explorer roots.
    let hook_target = access.clone();
    state.hook_sessions_on_retire(move |label: &str| hook_target.drop_by_label_public(label));
    // Watch workspace commits, PTY lifecycle and device revisions so monitor
    // streams and scoped commands wake immediately.
    let workspace = app.state::<WorkspaceService>().subscribe_invalidation();
    let pty = app.state::<PtyState>().subscribe_invalidation();
    let devices = state.devices().subscribe();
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
                changed = devices.changed() => { if changed.is_err() { break; } }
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

    /// One main-owned `pty_open_view` for a just-created vacant leaf.
    /// Finds the leaf's pane in the current snapshot; `pty_open_view`
    /// re-validates stamp + `New` status + owner before spawning, so a
    /// leaf that gained an owner meanwhile is left untouched.
    fn open_vacant_leaf(
        &self,
        workspace: &WorkspaceService,
        space_id: &str,
        tab_id: u32,
        blocks: bool,
    ) {
        self.open_vacant_leaves(workspace, space_id, tab_id, blocks, None, (None, None));
    }

    /// Opens every new pane of `tab_id` at 80x24 and, for an agent group,
    /// types `command` into each shell once it is open.
    fn open_vacant_leaves(
        &self,
        workspace: &WorkspaceService,
        space_id: &str,
        tab_id: u32,
        blocks: bool,
        command: Option<String>,
        (shell, cwd_override): (Option<String>, Option<String>),
    ) {
        let app = self.app.clone();
        let space_id = space_id.to_string();
        let (space_cwd, env) = workspace.space_root_env(&space_id).unwrap_or_default();
        let cwd = cwd_override.or(space_cwd);
        tauri::async_runtime::spawn(async move {
            let service = app.state::<WorkspaceService>();
            let Ok(Some(meta)) = service.remote_space_meta(&space_id) else { return };
            let Some(window) = app.get_webview_window(meta.terminal_window()) else { return };
            let mut tried = Vec::new();
            // One pane at a time: each open publishes a new stamp.
            loop {
                let Ok((stamp, panes)) = service.pane_snapshot() else {
                    return;
                };
                let Some(proj) = panes.iter().find(|p| {
                    p.tab_id == tab_id
                        && p.pane.space_id.as_str() == space_id
                        && p.status == tyller_state::workspace::PaneStatus::New
                        && !tried.contains(&p.pane)
                }) else {
                    return;
                };
                tried.push(proj.pane.clone());
                let request = super::pty::OpenViewRequest {
                    base: stamp,
                    pane: proj.pane.clone(),
                    cols: 80,
                    rows: 24,
                    cwd: cwd.clone(),
                    workspace: Some(env.clone()),
                    blocks: Some(blocks),
                    shell: shell.clone(),
                    // Web reads raw replay. Keep a native model from the first
                    // byte so a desktop taking over this space can render it.
                    presentation: Some(super::pty::PtyOpenPresentation::Options {
                        class: super::pty::PresentationClass::Hidden,
                        native_vt: cfg!(feature = "native-vt"),
                    }),
                    colors: None,
                };
                let state = app.state::<PtyState>();
                let Ok(attached) =
                    super::pty::pty_open_view(window.as_ref().clone(), state, request).await
                else {
                    continue;
                };
                if let Some(command) = &command {
                    // The shell reads it as type-ahead once its prompt is up.
                    let state = app.state::<PtyState>();
                    let bytes = format!("{command}\r").into_bytes();
                    if let Err(error) =
                        super::pty::write_session(&state, attached.target.pty_id, bytes).await
                    {
                        log::warn!(
                            "agent launch into pty {} failed: {error}",
                            attached.target.pty_id
                        );
                    }
                }
            }
        });
    }

    pub(crate) fn granted_space_roots_for_token(&self, token: &str) -> Vec<(String, std::path::PathBuf)> {
        let docs = self.documents.lock().unwrap();
        let Some(doc) = docs.get(token) else { return Vec::new(); };
        let device_id = doc.device_id.clone();
        let grant_epoch = doc.grant_epoch;
        drop(docs);
            let store = self.app.state::<WebRemoteState>().devices();
    let device = store
            .inventory()
            .into_iter()
            .find(|d| d.id == device_id && d.grant_epoch == grant_epoch);
        let Some(device) = device else { return Vec::new(); };
        let mut roots = Vec::new();
        for sid in &device.space_ids {
            if let Ok(Some(meta)) = self.workspace_service().remote_space_meta(sid) {
                if meta.env.is_local() {
                    if let Some(root) = meta.root {
                        let registry = self.app.state::<super::workspace::WorkspaceRegistry>();
                        if let Ok(canon) = trusted_root(&registry, &root) {
                            roots.push((root, canon));
                        }
                    }
                }
            }
        }
        roots
    }

    pub(crate) fn touch(&self) {
        self.changes.send_modify(|version| *version += 1);
        if let Ok(mut docs) = self.documents.lock() {
            for doc in docs.values_mut() {
                doc.bump();
                doc.needs_snapshot = true;
            }
        }
    }

    /// Wake only docs subscribed to `topic`. Other docs keep their rev unchanged
    /// so their poll loops continue waiting.
    pub(crate) fn touch_topic(&self, _label: &str, topic: &str) {
        // Only publish the filtered CLI decisions derived from agent entities.
        if topic == "agents" {
            if let Ok(mut docs) = self.documents.lock() {
                bump_docs_for_topic(&mut docs, "cli-decisions");
            }
            self.changes.send_modify(|version| *version += 1);
            return;
        }
        let touched = if let Ok(mut docs) = self.documents.lock() {
            bump_docs_for_topic(&mut docs, topic)
        } else {
            false
        };
        if touched {
            self.changes.send_modify(|version| *version += 1);
        }
    }

    fn scope_error(&self, scope: &AccessScope) -> Option<AccessError> {
        let store = self.app.state::<WebRemoteState>().devices();
        if let Some(code) = store.scope_error(&scope.device_id, scope.grant_epoch, &scope.space_ids) {
            let message = match code {
                "unassigned" => "No spaces assigned",
                "unauthenticated" => "Pair this device first.",
                _ => "This device's grant changed.",
            };
            return Some(AccessError::new(code, message));
        }
        let live = match self.app.state::<WorkspaceService>().remote_inventory() {
            Ok(spaces) => spaces,
            Err(_) => {
                return Some(AccessError::workspace_unavailable(
                    "Workspace is unavailable.",
                ))
            }
        };
        let has_live = live
            .iter()
            .any(|space| scope.space_ids.contains(&space.id));
        if !has_live {
            return Some(AccessError::unassigned());
        }
        None
    }

    fn check_scope(&self, scope: &AccessScope) -> Result<(), AccessError> {
        match self.scope_error(scope) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Device epoch/grant only — no workspace lock. Safe to call before entering `session.lock`.
    fn check_device(&self, scope: &AccessScope) -> Result<(), AccessError> {
        let store = self.app.state::<WebRemoteState>().devices();
        match store.scope_error(&scope.device_id, scope.grant_epoch, &scope.space_ids) {
            Some("unassigned") => Err(AccessError::unassigned()),
            Some("unauthenticated") => Err(AccessError::unauthenticated()),
            Some(_) => Err(AccessError::grant_changed()),
            None => Ok(()),
        }
    }

    fn workspace_service(&self) -> tauri::State<'_, WorkspaceService> {
        self.app.state::<WorkspaceService>()
    }

    fn mint_document(&self, scope: &AccessScope) -> String {
        let token = scoped::mint_token();
        let mut docs = self.documents.lock().unwrap();
        docs.insert(token.clone(), scoped::RemoteDocument::new(scope));
        token
    }

    fn select_for_scope(&self, scope: &AccessScope, space_id: &str, tab_id: u32) -> Result<(), AccessError> {
        select_docs_for_scope(&mut self.documents.lock().unwrap(), scope, space_id, tab_id)?;
        self.touch();
        Ok(())
    }

    fn bell_panes(&self, scope: &AccessScope) -> Result<BTreeSet<(u32, u32)>, AccessError> {
        let mut scope = scope.clone();
        scope.space_ids = self.app.state::<WebRemoteState>().devices()
            .granted_spaces(&scope.device_id, scope.grant_epoch)
            .ok_or_else(AccessError::grant_changed)?;
        let (_, entries, private) = self.workspace_service().remote_snapshot(&scope)?;
        self.check_device(&scope)?;
        Ok(entries.into_iter()
            .filter(|entry| !private.contains(&entry.tab.id))
            .flat_map(|entry| entry.tab.panes.into_iter().map(move |pane| (entry.tab.id, pane.leaf_id)))
            .collect())
    }

    fn scoped_topic_frame(
        &self,
        scope: &AccessScope,
        doc: &scoped::RemoteDocument,
        topic: &str,
    ) -> Result<serde_json::Value, AccessError> {
        match topic {
            super::agent_state::SUMMARY => {
                let panes = self.bell_panes(scope)?;
                let label = self.relay_label_of(scope)?;
                Ok(super::agent_state::browser_summary(&self.app, &label, &panes))
            }
            "cli-decisions" => super::workspace_state::cli_decision::pending(
                &self.app, scope, &self.relay_label_of(scope)?,
            )
            .map(|rows| self.app.state::<super::agent_state::AgentService>().name_deciders(rows)),
            super::control::page::TOPIC => {
                let client = super::control::page::client(scope, self.relay_label_of(scope)?);
                Ok(self.app.state::<super::control::ControlState>().page_requests(&client))
            }
            "workspace" => self
                .workspace_service()
                .remote_workspace_view(
                    scope,
                    &self.app.state::<WebRemoteState>().devices(),
                    doc.selected_space.as_deref(),
                    scoped::relay_label(&self.app, scope).ok().as_deref(),
                )
                .map(|mut view| {
                    if let Some(id) = &doc.taken {
                        view["taken"] = id.as_str().into();
                    }
                    view
                }),
            _ if scoped::GLOBAL_APP_TOPICS.contains(&topic) => Ok(self
                .app
                .state::<StateStream>()
                .topic_value(topic)
                .unwrap_or(serde_json::Value::Null)),
            _ if topic.starts_with("space:") => {
                let space_id = topic.strip_prefix("space:").unwrap_or_default();
                self.workspace_service()
                    .remote_page_view(scope, space_id, doc.focused_tab, &doc.shown_tabs)
            }
            // Null, not an error: losing this grant must not stop the page.
            _ if topic.starts_with("workers:") => {
                let space_id = topic.strip_prefix("workers:").unwrap_or_default();
                let state = self.app.state::<WebRemoteState>();
                Ok(scoped::may_view_workers(&state.devices(), scope, space_id)
                    .then(|| self.app.state::<StateStream>().topic_value(topic))
                    .flatten()
                    .unwrap_or(serde_json::Value::Null))
            }
            _ if topic.starts_with("explorer:") => {
                let root_id = topic
                    .strip_prefix("explorer:")
                    .map(|rest| rest.strip_suffix(":meta").unwrap_or(rest))
                    .unwrap_or("");
                if !doc.explorer_roots.contains_key(root_id) {
                    return Err(AccessError::not_found("explorer root not owned"));
                }
                let stream = self.app.state::<StateStream>();
                stream
                    .topic_value(topic)
                    .ok_or_else(|| AccessError::not_found("explorer topic unavailable"))
            }
            _ if topic.starts_with("git:") => {
                if !doc.scm_repos.contains_key(scoped::git_topic_repo(topic)) {
                    return Err(AccessError::not_found("repository not owned"));
                }
                let stream = self.app.state::<StateStream>();
                stream
                    .topic_value(topic)
                    .ok_or_else(|| AccessError::not_found("git topic unavailable"))
            }
            _ => Err(scoped::invalid_topic(topic)),
        }
    }

    fn create_space_at(
        &self,
        scope: &AccessScope,
        name: &str,
        root: &std::path::Path,
        stamp: Option<&tyller_state::workspace::Stamp>,
    ) -> Result<(String, u64), AccessError> {
        let label = self.relay_label_of(scope)?;
        if let Some(registry) = self.app.try_state::<super::workspace::WorkspaceRegistry>() {
            let _ = registry.authorize(root);
        }
        let root = crate::modules::fs::to_canon(root);
        self.workspace_service()
            .remote_create_space(&self.app, scope, name, (&root, WorkspaceEnv::Local), &label, stamp)
    }

    /// A page that shows no space would put new tabs where nothing shows them.
    /// It takes main's spaces on a headless host or those of a closed tab of
    /// its device, else gets one of its own, once. Returns the grants to build its frames with.
    fn host_page_spaces(&self, token: &str, scope: &AccessScope) -> Result<AccessScope, AccessError> {
        let mut scope = scope.clone();
        let state = self.app.state::<WebRemoteState>();
        // A waiting poll began before this page was granted the space it made.
        if let Some(spaces) = state.devices().granted_spaces(&scope.device_id, scope.grant_epoch) {
            scope.space_ids = spaces;
        }
        let Ok(label) = self.relay_label_of(&scope) else { return Ok(scope) };
        let shown = match self.documents.lock().unwrap().get(token) {
            Some(doc) if !doc.leaving => doc.shown_space.clone(),
            _ => return Ok(scope),
        };
        if !state.devices().has_app(&scope.device_id) {
            return Ok(scope);
        }
        let closed = state
            .relay_sessions()
            .map(|relay| relay.closed_tabs(&scope.device_id, std::time::Instant::now()))
            .unwrap_or_default();
        let page = PageLooks {
            label: &label,
            device_id: &scope.device_id,
            headless: super::web_remote::is_headless(),
            closed: &closed,
            shown: shown.as_deref(),
        };
        let found = self.workspace_service().remote_host_spaces(&self.app, &scope, &page, &self.seen_spaces)?;
        let taken = if let PageSpaces::Taken(id) = &found { Some(id.clone()) } else { None };
        if let Some(doc) = self.documents.lock().unwrap().get_mut(token) {
            doc.taken = taken;
        }
        if found != PageSpaces::None {
            return Ok(scope);
        }
        let Some(home) = dirs::home_dir() else { return Ok(scope) };
        {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else { return Ok(scope) };
            if !doc.subscriptions.contains("workspace") || doc.own_space {
                return Ok(scope);
            }
            doc.own_space = true;
        }
        let name = state.devices().name(&scope.device_id);
        let (id, _) = self.create_space_at(&scope, name.as_deref().unwrap_or("Browser"), &home, None)?;
        if let Some(doc) = self.documents.lock().unwrap().get_mut(token) {
            doc.selected_space = Some(id.clone());
        }
        scope.space_ids.insert(id);
        Ok(scope)
    }

    /// The page goes on with the space its workspace frame names instead.
    fn space_deleted(&self, topic: &str) -> bool {
        topic.strip_prefix("space:").is_some_and(|id| self.workspace_service().is_deleted(id))
    }

    fn relay_label_of(&self, scope: &AccessScope) -> Result<String, AccessError> {
        scoped::relay_label(&self.app, scope)
    }

    fn workspace_pane(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let (tab_id, action, expected) = parse_workspace_pane_args(args)?;
        let outcome = self.workspace_service().remote_pane(
            &self.app,
            scope,
            tab_id,
            action,
            &expected,
        )?;
        if outcome.split {
            self.open_vacant_leaves(
                &self.workspace_service(),
                &outcome.space_id,
                tab_id,
                outcome.blocks,
                None,
                (outcome.shell, outcome.cwd),
            );
        }
        Ok(serde_json::json!(outcome.leaf))
    }

    fn host_detached(&self, scope: &AccessScope) -> Result<serde_json::Value, AccessError> {
        browser_host_detached(&self.app, scope)
    }

    fn host_stop_detached(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_host_stop_detached(&self.app, scope, args)
    }

    fn host_stop_all_detached(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_host_stop_all_detached(&self.app, scope, args)
    }

    fn host_reattach_detached(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let (space_id, id, started_ms, instance) = browser_reattach_args(&self.app, scope, args)?;
        let (tab_id, holding_space) = self
            .workspace_service()
            .reattach_detached_for_scope(
                &self.app,
                &self.app.state::<PtyState>(),
                scope,
                &space_id,
                id,
                started_ms,
                &instance,
            )
            .map_err(|error| {
                if error.contains("not granted") {
                    AccessError::denied(&error)
                } else {
                    AccessError::new("workspace_unavailable", &error)
                }
            })?;
        self.select_for_scope(scope, &holding_space, tab_id)?;
        Ok(serde_json::json!(tab_id))
    }

    async fn mcp_config_read(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_mcp_config_read(&self.app, scope, args).await
    }

    async fn mcp_config_save(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_mcp_config_save(&self.app, scope, args).await
    }

    async fn invoke_scoped(
        &self,
        scope: &AccessScope,
        cmd: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        self.check_scope(scope)?;
        match cmd {
            "state_stream_open" => {
                let token = self.mint_document(scope);
                Ok(serde_json::Value::String(token))
            }
            "state_subscribe" | "state_unsubscribe" => {
                self.subscribe_toggle(scope, args, cmd == "state_subscribe")
            }
            "state_poll" => self.poll(args, scope).await,
            "workspace_command" => self.workspace_command(scope, args),
            "workspace_pane" => self.workspace_pane(scope, args),
            "workspace_path_open" => self.workspace_path_open(scope, args),
            "host_detached" => self.host_detached(scope),
            "host_stop_detached" => self.host_stop_detached(scope, args),
            "host_stop_all_detached" => self.host_stop_all_detached(scope, args),
            "host_reattach_detached" => self.host_reattach_detached(scope, args),
            "mcp_config_read" => self.mcp_config_read(scope, args).await,
            "mcp_config_save" => self.mcp_config_save(scope, args).await,
            "agent_install" => self.agent_install(scope, args),
            "agent_acknowledge" => {
                self.scoped_doc_tokens(scope)?;
                let acknowledgement = serde_json::from_value(args["acknowledgement"].clone())
                    .map_err(|_| AccessError::invalid_request("invalid bell acknowledgement"))?;
                let panes = self.bell_panes(scope)?;
                super::agent_state::browser_acknowledge(
                    &self.app, &scope.document_id, &panes, acknowledgement,
                )
                .map(|token| serde_json::json!(token))
                .map_err(|error| AccessError::denied(&error))
            }
            "agent_decision_respond" => {
                self.scoped_doc_tokens(scope)?;
                let label = self.relay_label_of(scope)?;
                super::workspace_state::cli_decision::respond(
                    &self.app, scope, &label, args.clone(),
                )
            }
            "control_page_turn" => {
                self.scoped_doc_tokens(scope)?;
                let client = super::control::page::client(scope, self.relay_label_of(scope)?);
                super::control::page::turn(&self.app, &client, args.clone())
            }
            "orchestration_workers" => {
                use super::workspace_state::worker_host::{dispatch, Caller};
                self.scoped_doc_tokens(scope)?;
                dispatch(self.app.clone(), Caller::Browser(scope.clone()), args["request"].clone())
                    .await
                    .map_err(|reason| AccessError::denied(&reason))
            }
            "agent_usage_snapshot" => {
                use super::workspace_state::worker_host::Caller;
                self.scoped_doc_tokens(scope)?;
                super::workspace_state::usage::dispatch(
                    self.app.clone(),
                    Caller::Browser(scope.clone()),
                    args["request"].clone(),
                )
                .await
                .map_err(|reason| AccessError::denied(&reason))
            }
            "workspace_set_space_view" => {
                let caller = self.relay_label_of(scope)?;
                let id = args["spaceId"].as_str().ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                let label = args["label"].as_str().ok_or_else(|| AccessError::invalid_request("missing label"))?;
                let grant = self.app.state::<WebRemoteState>().devices().has_app(&scope.device_id);
                authorize_space_view(scope, grant, &caller, id, label)?;
                let base = serde_json::from_value(args["base"].clone())
                    .map_err(|_| AccessError::invalid_request("invalid base"))?;
                let tokens = self.scoped_doc_tokens(scope)?;
                self.workspace_service().remote_transfer(&self.app, scope, id, label, &base)?;
                // The person moved it, so the page that had it needs no question.
                self.seen_spaces.lock().unwrap().retain(|_, seen| seen != id);
                let mut docs = self.documents.lock().unwrap();
                for token in tokens {
                    if let Some(doc) = docs.get_mut(&token) {
                        if label == caller {
                            doc.selected_space = Some(id.into());
                            doc.focused_tab = None;
                        } else if doc.selected_space.as_deref() == Some(id) {
                            doc.selected_space = None;
                            doc.focused_tab = None;
                        }
                        doc.needs_snapshot = true;
                        doc.bump();
                    }
                }
                drop(docs);
                self.touch();
                Ok(serde_json::json!(0))
            }
            "workspace_leave_page" => {
                let label = self.relay_label_of(scope)?;
                let tokens = self.scoped_doc_tokens(scope)?;
                let leaving = |value: bool| {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            doc.leaving = value;
                        }
                    }
                };
                // First, or this page's own poll takes the spaces back.
                leaving(true);
                let stay = self.workspace_service().remote_leave_page(&self.app, &label);
                if !matches!(stay, Ok(0)) {
                    leaving(false);
                }
                Ok(serde_json::json!(stay?))
            }
            "explorer_open" => self.explorer_open(scope, args).await,
            "explorer_set_expanded" | "explorer_refresh" | "explorer_set_preferences" => {
                self.explorer_action(scope, cmd, args).await
            }
            "sys_resource_snapshot" => self.sys_resource_snapshot(scope, args).await,
            "fs_read_file_scoped" => self.fs_read_file_scoped(scope, args),
            "scm_open_scoped" => self.scm_open_scoped(scope, args),
            "git_diff_scoped" => self.git_diff_scoped(scope, args).await,
            "fs_list_dirs_scoped" => self.fs_list_dirs_scoped(scope, args),
            _ => Err(AccessError::invalid_request("unknown scoped command")),
        }
    }

    fn subscribe_toggle(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
        subscribe: bool,
    ) -> Result<serde_json::Value, AccessError> {
        let token = args
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing token"))?;
        let topic = args
            .get("topic")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing topic"))?;
        if !scoped::legal_topic(topic) {
            return Err(scoped::invalid_topic(topic));
        }
        let mut docs = self.documents.lock().unwrap();
        let Some(doc) = docs.get_mut(token) else {
            return Err(scoped::stream_expired("scoped document expired"));
        };
        if !doc.matches_scope(scope) {
            let old = doc.clone();
            docs.remove(token);
            drop(docs);
            self.drop_document(token, &old, false);
            return Err(scoped::stream_expired("scoped document expired"));
        }
        let label = scoped::relay_label(&self.app, scope).ok();
        if subscribe {
            if topic.starts_with("space:") {
                let space_id = topic.strip_prefix("space:").unwrap_or_default();
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
            }
            if let Some(space_id) = topic.strip_prefix("workers:") {
                let state = self.app.state::<WebRemoteState>();
                if !scoped::may_view_workers(&state.devices(), scope, space_id) {
                    return Err(AccessError::not_found("workers not granted"));
                }
            }
            if topic.starts_with("explorer:") {
                let root_id = topic
                    .strip_prefix("explorer:")
                    .map(|rest| rest.strip_suffix(":meta").unwrap_or(rest))
                    .unwrap_or("");
                if !doc.explorer_roots.contains_key(root_id) {
                    return Err(AccessError::not_found("explorer root not owned"));
                }
            }
            if topic.starts_with("git:") {
                owned_repo_root(doc, scoped::git_topic_repo(topic), "")?;
            }
            if let Some(label) = &label {
                let app = &self.app as &dyn TopicDemand;
                if topic.starts_with("explorer:") && !app.set_demand(label, topic, true) {
                    return Err(AccessError::not_found("explorer root unavailable"));
                }
                if topic.starts_with("git:") && !app.set_demand(label, topic, true) {
                    return Err(AccessError::not_found("repository unavailable"));
                }
            }
            let was_new = doc.subscriptions.insert(topic.to_string());
            if was_new {
                doc.needs_snapshot = true;
            }
        } else {
            if let Some(label) = &label {
                let app = &self.app as &dyn TopicDemand;
                if topic.starts_with("explorer:") || topic.starts_with("git:") {
                    let _ = app.set_demand(label, topic, false);
                }
            }
            // Keep `explorer_roots` even for `explorer:*`: a remount
            // unsubscribes `:meta` then resubscribes without reopening, and
            // must still own its root.
            doc.subscriptions.remove(topic);
            doc.needs_snapshot = true;
        }
        doc.bump();
        drop(docs);
        self.touch();
        let _ = label;
        Ok(serde_json::Value::Null)
    }

    async fn poll(
        &self,
        args: &serde_json::Value,
        scope: &AccessScope,
    ) -> Result<serde_json::Value, AccessError> {
        let token = args
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing token"))?;
        let since = scoped::parse_since(args)?;
        let (rev, needs_snapshot, poll) = {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.matches_scope(scope) {
                let old = doc.clone();
                docs.remove(token);
                drop(docs);
                self.drop_document(token, &old, false);
                return Err(scoped::stream_expired("scoped document expired"));
            }
            (doc.rev, doc.needs_snapshot, doc.claim_poll())
        };
        let label = scoped::relay_label(&self.app, scope).ok();
        let mut rx = self.changes.subscribe();
        // Contract: full `replace` frames at one rev require
        // `snapshot: true` (stream.ts rejects same-rev replaces as
        // non-snapshot). Build frames from the live document captured
        // AFTER the wake, at the bumped rev — never from pre-wake state.
        let build_frames = |access: &Self,
                            doc: &scoped::RemoteDocument,
                            scope: &AccessScope|
         -> Result<Vec<serde_json::Value>, AccessError> {
            let mut out = Vec::new();
            for topic in doc.subscriptions.iter() {
                // A failed explorer read is not fatal to the poll: hand the
                // browser a null replace so it can remount instead of the
                // whole stream dying (`stream.ts` treats null as "reload").
                let data = match access.scoped_topic_frame(scope, doc, topic) {
                    Ok(data) => data,
                    Err(_) if null_on_topic_error(topic) =>
                    {
                        serde_json::Value::Null
                    }
                    Err(err)
                        if err.code == "not_found"
                            && (names_other_space(topic, doc) || access.space_deleted(topic)) =>
                    {
                        serde_json::Value::Null
                    }
                    Err(err) => return Err(err),
                };
                if topic == "workspace" {
                    if let Some(doc) = access.documents.lock().unwrap().get_mut(token) {
                        doc.shown_space = data["activeId"].as_str().map(str::to_string);
                    }
                }
                out.push(serde_json::json!({
                    "topic": topic,
                    "rev": doc.rev,
                    "kind": "replace",
                    "data": data,
                }));
            }
            Ok(out)
        };
        let fresh_doc = |access: &Self| -> Result<scoped::RemoteDocument, AccessError> {
            let docs = access.documents.lock().unwrap();
            docs.get(token)
                .filter(|d| d.matches_scope(scope))
                .cloned()
                .ok_or_else(|| scoped::stream_expired("scoped document expired"))
        };
        // Immediate snapshot when owed or rev advanced past caller's since.
        let _ = rx.borrow_and_update();
        let result: Result<serde_json::Value, AccessError> = (async {
            if needs_snapshot || since != rev {
                let scope = &self.host_page_spaces(token, scope)?;
                let doc = fresh_doc(self)?;
                let frames = build_frames(self, &doc, scope)?;
                let _ = label;
                return Ok(serde_json::json!({
                    "rev": doc.rev,
                    "snapshot": true,
                    "frames": frames,
                }));
            }
            let deadline = tokio::time::Instant::now() + scoped::POLL_WAIT;
            loop {
                let changed = tokio::time::timeout_at(deadline, rx.changed()).await;
                self.check_scope(scope)?;
                if !self.doc_matches(token, scope) {
                    return Err(scoped::stream_expired("scoped document expired"));
                }
                if !self.newest_poll(token, poll) {
                    return Err(AccessError::new("poll_replaced", "a newer state poll took over"));
                }
                match changed {
                    Err(_) => {
                        return Ok(serde_json::json!({
                            "rev": rev,
                            "snapshot": false,
                            "frames": [],
                        }));
                    }
                    Ok(Err(_)) => {
                        return Err(scoped::stream_expired("change stream closed"));
                    }
                    Ok(Ok(())) => {
                        let current_rev = {
                            let docs = self.documents.lock().unwrap();
                            docs.get(token).map(|d| d.rev).unwrap_or(0)
                        };
                        if current_rev != rev {
                            // Bump once AFTER waking, then build fresh
                            // frames from live doc at the new rev.
                            {
                                let mut docs = self.documents.lock().unwrap();
                                if let Some(d) = docs.get_mut(token) {
                                    d.needs_snapshot = false;
                                    d.bump();
                                }
                            }
                            let scope = &self.host_page_spaces(token, scope)?;
                            let doc = fresh_doc(self)?;
                            let frames = build_frames(self, &doc, scope)?;
                            return Ok(serde_json::json!({
                                "rev": doc.rev,
                                "snapshot": true,
                                "frames": frames,
                            }));
                        }
                    }
                }
            }
        })
        .await;
        {
            let mut docs = self.documents.lock().unwrap();
            if let Some(doc) = docs.get_mut(token) {
                if result.is_ok() && needs_snapshot && doc.poll == poll {
                    doc.needs_snapshot = false;
                }
            }
        }
        result
    }

    fn newest_poll(&self, token: &str, poll: u64) -> bool {
        let docs = self.documents.lock().unwrap();
        docs.get(token).is_some_and(|d| d.poll == poll)
    }

    fn doc_matches(&self, token: &str, scope: &AccessScope) -> bool {
        let docs = self.documents.lock().unwrap();
        docs.get(token).is_some_and(|d| d.matches_scope(scope))
    }

    /// Live documents bound to scope (exact session + device + document + epoch when present).
    /// Used by token-less workspace/explorer commands (contract wire payload has no token).
    /// The Space this page shows: the one it picked, else the active one.
    fn shown_space(&self, scope: &AccessScope, tokens: &[String]) -> Result<String, AccessError> {
        let selected = {
            let docs = self.documents.lock().unwrap();
            tokens.iter().find_map(|t| docs.get(t).and_then(|d| d.selected_space.clone()))
        };
        if let Some(space) = selected {
            return Ok(space);
        }
        self.workspace_service()
            .remote_workspace_view(
                scope,
                &self.app.state::<WebRemoteState>().devices(),
                None,
                scoped::relay_label(&self.app, scope).ok().as_deref(),
            )
            .ok()
            .and_then(|view| view.get("activeId").and_then(|v| v.as_str()).map(str::to_string))
            .ok_or_else(|| AccessError::not_found("no active space"))
    }

    /// The Install button of `/app/`: a tab in the Space this page shows.
    fn agent_install(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let refused = |error: String| AccessError::invalid_request(&error);
        let tokens = self.scoped_doc_tokens(scope)?;
        let space_id = self.shown_space(scope, &tokens)?;
        if !scope.space_ids.contains(&space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let service = self.workspace_service();
        let env = service.space_root_env(&space_id).unwrap_or_default().1;
        let install =
            super::agent_install::Install::claim(args["agent"].as_str().unwrap_or(""), &env)
                .map_err(refused)?;
        let (stamp, _) = service.pane_snapshot().map_err(|error| refused(error.message))?;
        let tab = super::agent_install::tab();
        let tab_id = service
            .remote_open_scoped_tab(&self.app, &space_id, tab, true, &stamp)?
            .ok_or_else(|| refused("No tab was opened.".into()))?;
        self.open_vacant_leaf(&service, &space_id, tab_id, false);
        self.select_for_scope(scope, &space_id, tab_id)?;
        install.run(self.app.clone(), space_id, tab_id);
        Ok(serde_json::Value::Null)
    }

    /// A new tab of this page joins the main tab the page shows, not the one the
    /// desktop or another page used last.
    fn use_shown_tab(&self, scope: &AccessScope, space_id: &str) -> Result<(), AccessError> {
        let shown = {
            let docs = self.documents.lock().unwrap();
            docs.values().filter(|doc| doc.matches_scope(scope)).find_map(|doc| doc.focused_tab)
        };
        match shown {
            Some(tab_id) => self.workspace_service().remote_use_card(space_id, tab_id),
            None => Ok(()),
        }
    }

    fn scoped_doc_tokens(&self, scope: &AccessScope) -> Result<Vec<String>, AccessError> {
        let docs = self.documents.lock().unwrap();
        let toks: Vec<String> = docs
            .iter()
            .filter(|(_, d)| d.matches_scope(scope))
            .map(|(t, _)| t.clone())
            .collect();
        if toks.is_empty() {
            return Err(scoped::stream_expired("scoped document expired"));
        }
        Ok(toks)
    }

    /// Teardown: forget docs stuck on a dead scope, release their explorer
    /// roots and demand. `is_newer` keeps a scope that another document already
    /// carries current (a reloaded tab).
    fn drop_document(&self, key: &str, doc: &scoped::RemoteDocument, is_newer: bool) {
        let label = self.labels.lock().unwrap().get(key).cloned().or_else(|| {
            scoped::relay_label(&self.app, &doc_scope(doc)).ok()
        });
        let Some(label) = label else { return };
        if is_newer {
            return;
        }
        self.drop_outstanding_keyed(key, &label, doc);
    }

    pub(crate) fn drop_by_label_public(&self, label: &str) {
        self.drop_by_label(label);
    }

    /// Session teardown reached from the relay manager: every document whose
    /// relay label `label` is closed can no longer outlive it.
    fn drop_by_label(&self, label: &str) {
        let dead: Vec<String> = {
            let known: Vec<String> = self
                .labels
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, l)| l.as_str() == label)
                .map(|(k, _)| k.clone())
                .collect();
            let mut docs = self.documents.lock().unwrap();
            let matched: Vec<String> = docs
                .iter()
                .filter(|(t, d)| {
                    known.iter().any(|k| k == *t)
                        || scoped::relay_label(&self.app, &doc_scope(d)).is_ok_and(|l| l == label)
                })
                .map(|(t, _)| t.clone())
                .collect();
            for token in &matched {
                docs.remove(token);
            }
            matched
        };
        let app = &self.app as &dyn TopicDemand;
        app.set_demand(label, "", false);
        app.close_window(label);
        self.labels
            .lock()
            .unwrap()
            .retain(|k, _| !dead.iter().any(|d| d == k));
    }

    fn drop_outstanding_keyed(&self, _key: &str, label: &str, doc: &scoped::RemoteDocument) {
        let app = &self.app as &dyn TopicDemand;
        for topic in &doc.subscriptions {
            if topic.starts_with("explorer:") || topic.starts_with("git:") {
                let _ = app.set_demand(label, topic, false);
            }
        }
        for root_id in doc.explorer_roots.keys() {
            let topic = format!("explorer:{}:meta", root_id);
            let _ = app.set_demand(label, &topic, false);
        }
    }

    fn workspace_path_open(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let env = match args.get("env") {
            Some(value) if !value.is_null() => {
                serde_json::from_value::<WorkspaceEnv>(value.clone())
                    .map_err(|_| AccessError::invalid_request("invalid env"))?
            }
            _ => WorkspaceEnv::Local,
        };
        let path = args
            .get("path")
            .and_then(|value| value.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing path"))?;
        let answer = self.workspace_service().remote_path_open(scope, &env, path)?;
        Ok(serde_json::json!({
            "open": answer.open,
            "anotherSpace": answer.another_space,
        }))
    }

    fn workspace_command(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let base = args
            .get("base")
            .ok_or_else(|| AccessError::invalid_request("missing base"))?;
        let (boot, rev) = scoped::parse_base(base)?;
        let command = args
            .get("command")
            .ok_or_else(|| AccessError::invalid_request("missing command"))?;
        let kind = command
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing command.kind"))?;
        let stamp = self.workspace_service().remote_stamp()?;
        let stamp_rev: u64 = stamp
            .rev
            .parse()
            .map_err(|_| AccessError::invalid_request("workspace stamp rev"))?;
        let stamp_boot = stamp.boot_id.as_str().to_string();
        if boot != stamp_boot {
            return Err(AccessError::stale_revision("base boot changed"));
        }
        // setOrchestration checks its own expected revision against the
        // space's orchestration counter; every other command uses stamp rev.
        if kind != "setOrchestration" && rev != stamp_rev {
            return Err(AccessError::stale_revision("base rev is stale"));
        }
        match kind {
            "switchSpace" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                let meta = self
                    .workspace_service()
                    .remote_space_meta(space_id)?;
                if meta.is_none() {
                    return Err(AccessError::not_found("No such space."));
                }
                let tokens = self.scoped_doc_tokens(scope)?;
                {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            doc.selected_space = Some(space_id.to_string());
                            doc.needs_snapshot = true;
                            doc.bump();
                        }
                    }
                }
                self.touch();
            }
            "focusTab" => {
                let tab_id = command
                    .get("tabId")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| AccessError::invalid_request("missing tabId"))? as u32;
                let tokens = self.scoped_doc_tokens(scope)?;
                let shown = self.shown_space(scope, &tokens)?;
                let Some((owned_space, view)) =
                    space_with_tab(&shown, &scope.space_ids, tab_id, |id| {
                        self.workspace_service().remote_space_view(scope, id, Some(tab_id))
                    })?
                else {
                    return Err(self.workspace_service().remote_missing_tab(tab_id));
                };
                let tabs = view["tabs"].as_array().cloned().unwrap_or_default();
                let id_of = |tab: &serde_json::Value| {
                    tab["id"].as_u64().and_then(|id| u32::try_from(id).ok())
                };
                self.workspace_service().remote_use_card(owned_space, tab_id)?;
                let mut front = vec![tab_id];
                let group = view["tabGroups"].as_array().into_iter().flatten().find(|group| {
                    group["tabs"].as_array().is_some_and(|tabs| tabs.contains(&tab_id.into()))
                });
                if let Some(Ok(cards)) = group.map(|group| {
                    serde_json::from_value::<tyller_state::workspace::cards::WorkspaceLayout>(
                        group["layout"].clone(),
                    )
                }) {
                    front.extend(cards.front().into_iter().filter(|id| *id != tab_id));
                }
                // A restored pane in a space no window shows stays new; the
                // browser looking at it opens it, as React's browser app did.
                // So does every other card of its main tab.
                for listed in tabs.iter().filter(|tab| id_of(tab).is_some_and(|id| front.contains(&id))) {
                    if listed["kind"] != "terminal" {
                        continue;
                    }
                    let shell = listed.get("shell").and_then(|v| v.as_str()).map(str::to_string);
                    let blocks = listed.get("blocks").and_then(|v| v.as_bool()) == Some(true);
                    let cwd = listed.get("cwd").and_then(|v| v.as_str()).map(str::to_string);
                    self.open_vacant_leaves(
                        &self.workspace_service(),
                        owned_space,
                        id_of(listed).unwrap_or(tab_id),
                        blocks,
                        None,
                        (shell, cwd),
                    );
                }
                {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            if owned_space != shown {
                                doc.selected_space = Some(owned_space.to_string());
                            }
                            doc.focus_tab(tab_id);
                            doc.needs_snapshot = true;
                            doc.bump();
                        }
                    }
                }
                self.touch();
            }
            "setOrchestration" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid setOrchestration"))?;
                let tyller_state::workspace::WorkspaceCommand::SetOrchestration {
                    space_id,
                    enabled,
                    expected_revision,
                    activation_epoch,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid setOrchestration"));
                };
                self.workspace_service().remote_set_orchestration(
                    &self.app,
                    scope,
                    &space_id,
                    enabled,
                    expected_revision,
                    activation_epoch,
                    &stamp,
                )?;
            }
            "renameSpace" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                let name = command
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing name"))?;
                self.workspace_service()
                    .remote_rename_space(&self.app, scope, space_id, name, &stamp)?;
            }
            "setSpaceRoot" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                // A missing or empty root is never accepted: changing a space
                // root always points at a real folder (clearing is not a
                // supported operation through the remote relay).
                let root = command
                    .get("root")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|r| !r.trim().is_empty())
                    .ok_or_else(|| AccessError::invalid_request("missing root"))?;
                let meta = self
                    .workspace_service()
                    .remote_space_meta(space_id)?
                    .ok_or_else(|| AccessError::not_found("No such space."))?;
                // The check follows the target space's own environment: a local
                // space is vouched for by a local granted root, an SSH space by
                // an SSH granted root on the same host.
                let verified_root = if meta.env.is_local() {
                    // A local space root may point at any existing folder for
                    // devices that may create spaces; monitor-only devices stay
                    // restricted to their granted spaces.
                    let can_create = self
                        .app
                        .try_state::<WebRemoteState>()
                        .map(|state| state.devices().has_app(&scope.device_id))
                        .unwrap_or(false);
                    let granted_local_roots = if can_create {
                        Vec::new()
                    } else {
                        let mut roots = Vec::new();
                        for sid in &scope.space_ids {
                            if let Ok((_display, canonical)) = self.granted_local_root(scope, sid) {
                                roots.push(canonical);
                            }
                        }
                        roots
                    };
                    let verified =
                        decide_local_folder_access(can_create, &root, &granted_local_roots)?;
                    if let Some(registry) = self.app.try_state::<super::workspace::WorkspaceRegistry>()
                    {
                        let _ = registry.authorize(std::path::Path::new(&verified));
                    }
                    verified
                } else if let super::workspace::WorkspaceEnv::Ssh { host } = &meta.env {
                    let target_host = host.as_str();
                    if !ssh_space_root_allows(
                        target_host,
                        &root,
                        &self.granted_ssh_space_roots(scope),
                    ) {
                        return Err(AccessError::denied("path is outside this space"));
                    }
                    root
                } else {
                    return Err(AccessError::invalid_request("unsupported space environment"));
                };
                self.workspace_service()
                    .remote_set_space_root(&self.app, scope, space_id, Some(verified_root), &stamp)?;
            }
            "reorderSpaces" => {
                let ordered_ids = command
                    .get("orderedIds")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| AccessError::invalid_request("missing orderedIds"))?
                    .iter()
                    .map(|v| v.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| AccessError::invalid_request("invalid orderedIds"))?;
                self.workspace_service()
                    .remote_reorder_spaces(&self.app, scope, &ordered_ids, &stamp)?;
            }
            "retargetPath" => {
                let from = command
                    .get("from")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing from"))?;
                let to = command
                    .get("to")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing to"))?;
                let env: WorkspaceEnv = command
                    .get("env")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or(WorkspaceEnv::Local);
                // Confine both paths under granted spaces and require same grant.
                let mut allowed = false;
                for sid in &scope.space_ids {
                    if let Ok((display, canonical)) = self.granted_local_root(scope, sid) {
                        let from_ok = scoped::confine(&display, &canonical, from).is_ok();
                        let to_ok = scoped::confine(&display, &canonical, to).is_ok();
                        if from_ok && to_ok {
                            allowed = true;
                            break;
                        }
                    }
                }
                if !allowed {
                    return Err(AccessError::denied("path is outside this space"));
                }
                self.workspace_service()
                    .remote_retarget_path(&self.app, scope, env, from, to, &stamp)?;
            }
            "createSpace" => {
                let name = command
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing name"))?;
                let root = command
                    .get("root")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing root"))?;
                let env: WorkspaceEnv = command
                    .get("env")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or_else(|| {
                        AccessError::invalid_request(
                            "space creation requires a local or SSH folder",
                        )
                    })?;
                if matches!(env, WorkspaceEnv::Wsl { .. }) {
                    return Err(AccessError::invalid_request(
                        "space creation requires a local or SSH folder",
                    ));
                }
                // Permission to create a space is the same gate as browsing
                // outside a granted space: the device must hold the app grant.
                let can_create = self
                    .app
                    .try_state::<WebRemoteState>()
                    .map(|state| state.devices().has_app(&scope.device_id))
                    .unwrap_or(false);
                if !can_create {
                    return Err(AccessError::denied("folder is outside the spaces this device can use"));
                }
                if !std::path::Path::new(root).is_absolute()
                    || std::path::Path::new(root)
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
                {
                    return Err(AccessError::invalid_request("path must be absolute"));
                }
                // Store the verified canonical root, never the caller's alias:
                // a symlink retargeted later must not re-canonicalize elsewhere.
                let (space_id, grant_epoch) = if env.is_ssh() {
                    // The server resolves it, and only while it is connected.
                    let verified = self
                        .app
                        .state::<super::workspace::WorkspaceRegistry>()
                        .authorize_in(&env, root)
                        .map_err(|error| AccessError::invalid_request(&error.to_string()))?;
                    let label = self.relay_label_of(scope)?;
                    self.workspace_service().remote_create_space(
                        &self.app, scope, name, (&verified, env), &label, Some(&stamp),
                    )?
                } else {
                    let verified = std::fs::canonicalize(root)
                        .ok()
                        .filter(|path| path.is_dir())
                        .ok_or_else(|| AccessError::invalid_request("folder unavailable"))?;
                    self.create_space_at(scope, name, &verified, Some(&stamp))?
                };
                // Shown right away: a second command from the page would carry
                // the stamp from before this one.
                let tokens = self.scoped_doc_tokens(scope)?;
                {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            doc.selected_space = Some(space_id.clone());
                            doc.focused_tab = None;
                        }
                    }
                }
                self.touch();
                return Ok(serde_json::json!({
                    "spaceId": space_id,
                    "grantEpoch": grant_epoch,
                }));
            }
            "openTab" | "openWorkspace" => {
                let own = command["kind"] == "openWorkspace";
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                let tab: tyller_state::workspace::OpenTab = own
                    .then(|| {
                        let cwd = &command["cwd"];
                        serde_json::json!({ "kind": "terminal", "cwd": cwd, "blocks": false, "private": false })
                    })
                    .or_else(|| command.get("tab").cloned())
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("invalid tab"))?;
                let activate = command
                    .get("activate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let terminal_info = match &tab {
                    tyller_state::workspace::OpenTab::Terminal {
                        cwd,
                        blocks,
                        shell,
                        ..
                    } => Some((cwd.clone(), *blocks, shell.clone())),
                    _ => None,
                };
                let tab = self.remote_tab(scope, space_id, tab)?;
                self.use_shown_tab(scope, space_id)?;
                let id = match tab {
                    tyller_state::workspace::OpenTab::Terminal { cwd, .. } if own => {
                        let command = tyller_state::workspace::WorkspaceCommand::OpenWorkspace {
                            space_id: space_id.to_string(),
                            cwd,
                        };
                        self.workspace_service().remote_open(&self.app, space_id, command, &stamp)?
                    }
                    tab => self
                        .workspace_service()
                        .remote_open_scoped_tab(&self.app, space_id, tab, activate, &stamp)?,
                };
                if let Some(tab_id) = id {
                    if let Some((cwd, blocks, shell)) = &terminal_info {
                        self.open_vacant_leaves(
                            &self.workspace_service(),
                            space_id,
                            tab_id,
                            *blocks,
                            None,
                            (shell.clone(), cwd.clone()),
                        );
                    }
                }
                if let (true, Some(tab_id)) = (activate, id) {
                    self.select_for_scope(scope, space_id, tab_id)?;
                }
                self.touch();
                return Ok(serde_json::json!(id));
            }
            "removeSpace" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                let result = self
                    .workspace_service()
                    .remote_remove_space(&self.app, scope, space_id, command["confirmed"] == true, &stamp)?;
                return Ok(result);
            }
            "reorderTabByGap" => {
                let tab_id = command
                    .get("tabId")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("missing tabId"))?;
                let gap = command
                    .get("gap")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("missing gap"))?;
                self.workspace_service()
                    .remote_reorder_tab(&self.app, scope, tab_id, gap, &stamp)?;
            }
            "reorderWorkspaceByGap" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone()).map_err(|_| {
                        AccessError::invalid_request("invalid reorderWorkspaceByGap")
                    })?;
                let tyller_state::workspace::WorkspaceCommand::ReorderWorkspaceByGap { tab_id, .. } =
                    parsed
                else {
                    return Err(AccessError::invalid_request("invalid reorderWorkspaceByGap"));
                };
                // shortcut: a page sees every kind of tab, so its gap is the Space's;
                // map it as `remote_reorder_tab` does once a kind is hidden from pages.
                self.workspace_service()
                    .remote_edit_tab(&self.app, scope, tab_id, parsed, &stamp)?;
            }
            "moveTab" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid moveTab"))?;
                let tyller_state::workspace::WorkspaceCommand::MoveTab {
                    tab_id,
                    target_space_id,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid moveTab"));
                };
                self.workspace_service().remote_move_tab(
                    &self.app,
                    scope,
                    tab_id,
                    &target_space_id,
                    &stamp,
                )?;
            }
            "placeTab" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid placeTab"))?;
                let tyller_state::workspace::WorkspaceCommand::PlaceTab {
                    tab_id,
                    target_tab_id,
                    edge,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid placeTab"));
                };
                self.workspace_service()
                    .remote_place_tab(&self.app, scope, tab_id, target_tab_id, edge, &stamp)?;
            }
            "splitCard" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid splitCard"))?;
                let tyller_state::workspace::WorkspaceCommand::SplitCard {
                    tab_id,
                    target_tab_id,
                    edge,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid splitCard"));
                };
                self.workspace_service()
                    .remote_split_card(&self.app, scope, tab_id, target_tab_id, edge, &stamp)?;
            }
            "joinCard" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid joinCard"))?;
                let tyller_state::workspace::WorkspaceCommand::JoinCard { tab_id, activate } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid joinCard"));
                };
                let service = self.workspace_service();
                if activate {
                    let tokens = self.scoped_doc_tokens(scope)?;
                    let shown = self.shown_space(scope, &tokens)?;
                    let view = |id: &str| service.remote_space_view(scope, id, Some(tab_id));
                    let Some((space_id, _)) =
                        space_with_tab(&shown, &scope.space_ids, tab_id, view)?
                    else {
                        return Err(service.remote_missing_tab(tab_id));
                    };
                    // Before the join, so that the page gets both in one picture.
                    service.remote_use_card(space_id, tab_id)?;
                    let mut docs = self.documents.lock().unwrap();
                    select_docs_for_scope(&mut docs, scope, space_id, tab_id)?;
                }
                // The tab in front of the desktop stays as it is.
                let join = tyller_state::workspace::WorkspaceCommand::JoinCard { tab_id, activate: false };
                service.remote_edit_tab(&self.app, scope, tab_id, join, &stamp)?;
            }
            "resizeCards" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid resizeCards"))?;
                let tyller_state::workspace::WorkspaceCommand::ResizeCards { space_id, .. } = &parsed
                else {
                    return Err(AccessError::invalid_request("invalid resizeCards"));
                };
                // Refuses a Space this page may not see.
                let view = self.workspace_service().remote_space_view(scope, space_id, None)?;
                let tab_id = view["activeTabId"]
                    .as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                    .ok_or_else(|| AccessError::not_found("No such space."))?;
                self.workspace_service()
                    .remote_edit_tab(&self.app, scope, tab_id, parsed, &stamp)?;
            }
            "setEditorDirty" | "setPreviewUrl" | "setMarkdownView" | "setOverrideLanguage"
            | "pinTab" | "renameTab" => {
                let tab_id = command
                    .get("tabId")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("missing tabId"))?;
                let mut parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid tab edit"))?;
                if let tyller_state::workspace::WorkspaceCommand::RenameTab { title, .. } =
                    &mut parsed
                {
                    *title = crate::modules::workspace_state::remote_spaces::remote_name(title)?;
                }
                self.workspace_service()
                    .remote_edit_tab(&self.app, scope, tab_id, parsed, &stamp)?;
            }
            _ => return Err(AccessError::invalid_request("unknown workspace command")),
        }
        Ok(serde_json::Value::Null)
    }

    /// The tabs `/app/` may open from its `+` menu: an editor, Markdown or
    /// Git graph inside the space's own folder, a terminal whose shell is
    /// started on the host in the tab's `cwd` (confined under the space),
    /// or a preview URL the browser loads itself. Agent groups come through
    /// the tab feed, which starts their shells on the host.
    fn remote_tab(
        &self,
        scope: &AccessScope,
        space_id: &str,
        tab: tyller_state::workspace::OpenTab,
    ) -> Result<tyller_state::workspace::OpenTab, AccessError> {
        use tyller_state::workspace::OpenTab;
        let inside = |path: &str| -> Result<(), AccessError> {
            let (display, canonical) = self.granted_local_root(scope, space_id)?;
            scoped::confine(&display, &canonical, path)
                .map(|_| ())
                .map_err(|_| AccessError::denied("path is outside this space"))
        };
        if let OpenTab::Terminal { shell: Some(shell), .. } = &tab {
            if !super::pty::pty_list_shells().iter().any(|s| s.path == *shell) {
                return Err(AccessError::invalid_request("Unknown shell."));
            }
        }
        match &tab {
            OpenTab::Editor { path, .. } | OpenTab::Markdown { path } => inside(path)?,
            OpenTab::Terminal { cwd: Some(path), .. } => inside(path)?,
            OpenTab::Terminal { cwd: None, .. } => {}
            OpenTab::GitHistory { repo_root, .. }
            | OpenTab::Review { repo_root }
            | OpenTab::GitCommitFile { repo_root, .. }
            | OpenTab::GitDiff { repo_root, .. } => {
                inside(repo_root)?
            }
            OpenTab::Preview { .. } => {}
            _ => {
                return Err(AccessError::invalid_request(
                    "this tab opens through the tab feed",
                ))
            }
        }
        Ok(tab)
    }

    fn explorer_prefs(
        args: &serde_json::Value,
    ) -> Result<tyller_state::explorer::Preferences, AccessError> {
        let raw = args
            .get("preferences")
            .ok_or_else(|| AccessError::invalid_request("missing preferences"))?;
        serde_json::from_value(raw.clone())
            .map_err(|_| AccessError::invalid_request("invalid preferences"))
    }

    async fn explorer_open(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let token = args
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing token"))?;
        let space_id = args
            .get("spaceId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
        let root = args
            .get("root")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing root"))?;
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let meta = self
            .workspace_service()
            .remote_space_meta(space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        // `null`/absent workspace inherits the space env. An explicit
        // workspace must match the space env (including SSH host).
        let workspace_arg = args.get("workspace");
        let is_null_or_absent =
            workspace_arg.is_none() || workspace_arg == Some(&serde_json::Value::Null);
        let workspace: Option<WorkspaceEnv> = if is_null_or_absent {
            None
        } else {
            Some(
                serde_json::from_value(workspace_arg.unwrap().clone())
                    .map_err(|_| AccessError::invalid_request("invalid workspace"))?,
            )
        };
        let effective_env = scoped::space_workspace(workspace, &meta.env)?;
        let anchor = meta.root.clone().unwrap_or_else(|| root.to_string());
        let (canonical_root, confined) = if meta.env.is_local() {
            let registry = self.app.state::<super::workspace::WorkspaceRegistry>();
            let canonical_root = trusted_root(&registry, &anchor)?;
            let confined = scoped::confine(&anchor, &canonical_root, root)?;
            (canonical_root, confined)
        } else {
            let env = meta.env.clone();
            let anchor2 = anchor.clone();
            let root2 = root.to_string();
            tauri::async_runtime::spawn_blocking(move || {
                let ws = super::workspace::backend_for(&env);
                let canon = ws
                    .canonicalize(&anchor2)
                    .map_err(|_| AccessError::invalid_request("explorer root unavailable"))?;
                let canonical_root = std::path::PathBuf::from(canon);
                let confined = scoped::confine_workspace(ws.as_ref(), &canonical_root, &root2)?;
                Ok::<_, AccessError>((canonical_root, confined))
            })
            .await
            .map_err(|_| AccessError::workspace_unavailable("explorer task failed"))??
        };
        let prefs = Self::explorer_prefs(args)?;
        let label = self.relay_label_of(scope)?;
        {
            let docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.matches_scope(scope) {
                return Err(scoped::stream_expired("scoped document expired"));
            }
        }
        let webview = scoped::relay_webview(&self.app, &label)?;
        // Idempotent: reopening the same space+root returns the existing id,
        // so a remount that races its own unsubscribe reuses the root record.
        let root_id = explorer::explorer_open(
            self.app.clone(),
            webview,
            space_id.to_string(),
            confined,
            Some(effective_env),
            prefs,
            token.to_string(),
        )
        .await
        .map_err(|e| AccessError::invalid_request(&e))?;
        let (evicted, label_to_release) = {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.explorer_roots.contains_key(&root_id) {
                doc.explorer_order.push_back(root_id.clone());
            }
            doc.explorer_roots.insert(
                root_id.clone(),
                scoped::ExplorerRootRec {
                    space_id: space_id.to_string(),
                    canonical: canonical_root,
                    display: root.to_string(),
                },
            );
            let mut order = std::mem::take(&mut doc.explorer_order);
            let evicted = scoped::evict_explorer_roots(doc, &mut order);
            doc.explorer_order = order;
            doc.bump();
            (evicted, label.clone())
        };
        if !evicted.is_empty() {
            let app = &self.app as &dyn TopicDemand;
            for id in &evicted {
                let _ = app.set_demand(&label_to_release, &format!("explorer:{id}:meta"), false);
            }
        }
        self.touch();
        Ok(serde_json::Value::String(root_id))
    }

    async fn explorer_action(
        &self,
        scope: &AccessScope,
        cmd: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let root_id = args
            .get("rootId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing rootId"))?;
        let tokens = self.scoped_doc_tokens(scope)?;
        let (rec, label, owner_token) = {
            let docs = self.documents.lock().unwrap();
            let found = tokens
                .iter()
                .find_map(|t| {
                    docs.get(t)
                        .and_then(|d| d.explorer_roots.get(root_id).cloned().map(|r| (t.clone(), r)))
                });
            let Some((owner_token, rec)) = found else {
                return Err(AccessError::not_found("explorer root not owned"));
            };
            let label = self.relay_label_of(scope)?;
            (rec, label, owner_token)
        };
        if !self.doc_matches(&owner_token, scope) {
            return Err(scoped::stream_expired("scoped document expired"));
        }
        if !scope.space_ids.contains(&rec.space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let meta = self
            .workspace_service()
            .remote_space_meta(&rec.space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        let anchor = meta.root.clone().unwrap_or_else(|| rec.display.clone());
        let canonical_root = if meta.env.is_local() {
            std::fs::canonicalize(&anchor)
                .map_err(|_| AccessError::invalid_request("explorer root unavailable"))?
        } else {
            let canon = super::workspace::backend_for(&meta.env)
                .canonicalize(&anchor)
                .map_err(|_| AccessError::invalid_request("explorer root unavailable"))?;
            std::path::PathBuf::from(canon)
        };
        if canonical_root != rec.canonical {
            return Err(AccessError::invalid_request("explorer root changed"));
        }
        let webview = scoped::relay_webview(&self.app, &label)?;
        let result = match cmd {
            "explorer_set_expanded" => {
                let path = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing path"))?;
                let confined = if meta.env.is_local() {
                    scoped::confine(&rec.display, &rec.canonical, path)?
                } else {
                    let ws = super::workspace::backend_for(&meta.env);
                    let canonical = rec.canonical.clone();
                    let path = path.to_string();
                    tauri::async_runtime::spawn_blocking(move || {
                        scoped::confine_workspace(ws.as_ref(), &canonical, &path)
                    })
                    .await
                    .map_err(|_| AccessError::workspace_unavailable("explorer task failed"))??
                };
                let expanded = args
                    .get("expanded")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| AccessError::invalid_request("missing expanded"))?;
                explorer::explorer_set_expanded(
                    self.app.clone(),
                    webview,
                    root_id.to_string(),
                    confined,
                    expanded,
                )
                .await
            }
            "explorer_refresh" => {
                let path = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing path"))?;
                let confined = if meta.env.is_local() {
                    scoped::confine(&rec.display, &rec.canonical, path)?
                } else {
                    let ws = super::workspace::backend_for(&meta.env);
                    let canonical = rec.canonical.clone();
                    let path = path.to_string();
                    tauri::async_runtime::spawn_blocking(move || {
                        scoped::confine_workspace(ws.as_ref(), &canonical, &path)
                    })
                    .await
                    .map_err(|_| AccessError::workspace_unavailable("explorer task failed"))??
                };
                explorer::explorer_refresh(
                    self.app.clone(),
                    webview,
                    root_id.to_string(),
                    confined,
                )
                .await
            }
            "explorer_set_preferences" => {
                let prefs = Self::explorer_prefs(args)?;
                explorer::explorer_set_preferences(
                    self.app.clone(),
                    webview,
                    root_id.to_string(),
                    prefs,
                )
                .await
            }
            _ => return Err(AccessError::invalid_request("unknown explorer command")),
        };
        result.map_err(|e| AccessError::invalid_request(&e))?;
        {
            let mut docs = self.documents.lock().unwrap();
            if let Some(doc) = docs.get_mut(&owner_token) {
                doc.needs_snapshot = true;
                doc.bump();
            }
        }
        self.touch();
        Ok(serde_json::Value::Null)
    }

    fn cached_snapshot(&self, scope: &AccessScope) -> Result<(TabSnapshot, tyller_state::workspace::Stamp), AccessError> {
        self.check_scope(scope)?;
        let (stamp, mut entries, private_tabs) = self
            .app
            .state::<WorkspaceService>()
            .remote_snapshot(scope)?;
        // Verify every exposed PTY against the live PtyState session identity,
        // owner and generation (leaf identity). Anything else stays null.
        let pty = self.app.state::<PtyState>();
        for entry in &mut entries {
            for pane in &mut entry.tab.panes {
                if let Some(id) = pane.pty_id {
                    let verified = pty.session_handle(id).is_some_and(|session| {
                        session.owner.as_ref() == "main"
                            && session.pane_id == Some(pane.leaf_id)
                    });
                    if !verified {
                        pane.ended = true;
                        pane.pty_id = None;
                    }
                }
            }
        }
        self.app
            .state::<super::agent_state::AgentService>()
            .project_tabs(entries.iter_mut().filter(|e| !private_tabs.contains(&e.tab.id)));
        let key = (scope.device_id.clone(), scope.grant_epoch);
        let mut cache = self.cache.lock().unwrap();
        let version = match cache.get_mut(&key) {
            Some(cached) => {
                if cached.stamp != stamp || cached.tabs != entries {
                    cached.version = cached.version.saturating_add(1).max(1);
                    cached.stamp = stamp.clone();
                    cached.tabs = entries.clone();
                }
                cached.version
            }
            None => {
                cache.insert(
                    key,
                    CachedSnapshot {
                        version: 1,
                        stamp: stamp.clone(),
                        tabs: entries.clone(),
                    },
                );
                1
            }
        };
        Ok((
            TabSnapshot { version, tabs: entries },
            stamp,
        ))
    }
}

impl SolidAccess {
    /// Granted, live, LOCAL space root: (display, canonical).
    fn granted_local_root(
        &self,
        scope: &AccessScope,
        space_id: &str,
    ) -> Result<(String, std::path::PathBuf), AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let meta = self
            .workspace_service()
            .remote_space_meta(space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        // Local only is deliberate: `confine` canonicalises on the local
        // disk and cannot vouch for SSH paths.
        if !meta.env.is_local() {
            return Err(AccessError::invalid_request("unavailable for non-local spaces"));
        }
        let root = meta
            .root
            .ok_or_else(|| AccessError::not_found("space has no folder"))?;
        let registry = self.app.state::<super::workspace::WorkspaceRegistry>();
        let canonical = trusted_root(&registry, &root)?;
        Ok((root, canonical))
    }

    /// `{spaceId}` only; any other key is a caller bug.
    fn snapshot_space_id(args: &serde_json::Value) -> Result<String, AccessError> {
        only_string_arg(args, "spaceId")
    }

    async fn sys_resource_snapshot(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let space_id = Self::snapshot_space_id(args)?;
        let (_display, canonical) = self.granted_local_root(scope, &space_id)?;
        let (usage, sampled_at) = self.resource_sample(&scope.device_id).await;
        let (folder_bytes, folder_truncated) = self.folder_walk(&space_id, canonical.clone());
        Ok(snapshot_payload(
            &usage,
            sampled_at,
            sysmon::disk_for(&canonical, &usage.disks),
            (folder_bytes, folder_truncated),
        ))
    }

    /// Per-device sample, at most once every 5 s. The caller gets the same
    /// `sampledAt` inside the window; never an error.
    async fn resource_sample(&self, device_id: &str) -> (sysmon::ResourceUsage, u64) {
        let cached = self
            .resources
            .lock()
            .unwrap()
            .samples
            .get(device_id)
            .map(|(u, a)| (u.clone(), *a));
        if let Some(hit) = cached.and_then(|(usage, at)| {
            let age = now_ms().saturating_sub(at);
            (age < RESOURCE_SAMPLE_WINDOW.as_millis() as u64).then_some((usage, at))
        }) {
            return hit;
        }
        let app = self.app.clone();
        let sampled = tauri::async_runtime::spawn_blocking(move || {
            sysmon::sample_for_remote(&app.state::<sysmon::SysMonState>())
        })
            .await
            .unwrap_or_else(|_| super::sysmon::ResourceUsage {
                cpu_percent: 0.0,
                mem_used_bytes: 0,
                mem_total_bytes: 0,
                tyller_bytes: 0,
                load1: None,
                cpu_count: 0,
                host_name: None,
                disks: Vec::new(),
            });
        let at = now_ms();
        self.resources
            .lock()
            .unwrap()
            .samples
            .insert(device_id.to_string(), (sampled.clone(), at));
        (sampled, at)
    }

    /// Per-space folder walk: cached for 60 s, one walk in flight, detached.
    /// Returns `(bytes, truncated)`; `(None, false)` before the first result.
    fn folder_walk(&self, space_id: &str, canonical: std::path::PathBuf) -> (Option<u64>, bool) {
        let known: BTreeSet<String> = self
            .workspace_service()
            .remote_inventory()
            .map(|spaces| spaces.into_iter().map(|s| s.id).collect())
            .unwrap_or_default();
        {
            let mut cache = self.resources.lock().unwrap();
            // Unknown spaces drop out here; the cache is only touched by
            // live commands, so this is the prune point.
            cache.walks.retain(|id, _| known.contains(id));
            if let Some(hit) = folder_walk_hit(&cache.walks, space_id) {
                return hit;
            }
            cache.walks.insert(
                space_id.to_string(),
                FolderWalk { started: Instant::now(), done: false, bytes: None, truncated: false },
            );
        }
        let shared = Arc::clone(&self.resources);
        let key = space_id.to_string();
        tauri::async_runtime::spawn_blocking(move || {
            let result = sysmon::folder_size(
                &canonical,
                Instant::now() + sysmon::FOLDER_WALK_LIMIT,
            );
            let mut cache = shared.lock().unwrap();
            if let Some(walk) = cache.walks.get_mut(&key) {
                walk.done = true;
                if let Ok(size) = result {
                    walk.bytes = Some(size.bytes);
                    walk.truncated = !size.complete || size.unreadable > 0;
                }
            }
        });
        (None, false)
    }

    /// `{spaceId, path}`; confined under the granted local root.
    fn fs_read_file_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let values = string_args(args, &["spaceId", "path"])?;
        let (display, canonical) = self.granted_local_root(scope, &values[0])?;
        read_scoped_path(&display, &canonical, &values[1])
    }

    /// `{token, spaceId}` only: the repository is the granted root, never a
    /// caller-supplied path.
    fn scm_open_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let values = string_args(args, &["token", "spaceId"])?;
        let (token, space_id) = (values[0].as_str(), values[1].as_str());
        let (display, canonical) = self.granted_local_root(scope, space_id)?;
        let label = self.relay_label_of(scope)?;
        if !self.doc_matches(token, scope) {
            return Err(scoped::stream_expired("scoped document expired"));
        }
        // Use the repo pinned for this space when one exists (contract: pilih repo),
        // otherwise fall back to the space folder.
        let cwd = self
            .app
            .try_state::<crate::modules::scm::ScmState>()
            .and_then(|state| state.pinned_root_for(&label, space_id, "local"))
            .unwrap_or_else(|| display.clone());
        let topics = super::scm::open_for_remote(&self.app, &label, token, cwd)
            .map_err(|e| AccessError::invalid_request(&e))?;
        let Some(topics) = topics else {
            return Ok(serde_json::Value::Null);
        };
        let repo_root = match scm_root_within(&canonical, topics.repo_root()) {
            Ok(root) => root,
            Err(unavailable) => return Ok(unavailable),
        };
        let repo_id = topics.repo_id().to_string();
        {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.matches_scope(scope) {
                return Err(scoped::stream_expired("scoped document expired"));
            }
            doc.scm_repos.insert(
                repo_id.clone(),
                scoped::ScmRepoRec {
                    space_id: space_id.to_string(),
                    repo_root,
                },
            );
            doc.bump();
        }
        self.touch();
        Ok(serde_json::json!({
            "repoId": repo_id,
            "summaryTopic": topics.summary_topic(),
            "filesTopic": topics.files_topic(),
        }))
    }

    /// `{spaceId, repoId, path, staged}`; `path` is repo-relative.
    async fn git_diff_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        // `staged` is optional but must be a bool when present.
        let (space_id, repo_id, path, staged) = git_diff_args(args)?;
        let (_display, granted) = self.granted_local_root(scope, &space_id)?;
        let repo_root = {
            let tokens = self.scoped_doc_tokens(scope)?;
            let docs = self.documents.lock().unwrap();
            tokens
                .iter()
                .filter_map(|t| docs.get(t))
                .find_map(|d| owned_repo_root(d, &repo_id, &space_id).ok())
                .ok_or_else(|| AccessError::not_found("repository not owned"))?
        };
        let joined = repo_relative_path(&repo_root, &granted, &path)?;
        let app = self.app.clone();
        let display_root = repo_root.to_string_lossy().into_owned();
        let display_path = joined.to_string_lossy().into_owned();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let registry = app.state::<super::workspace::WorkspaceRegistry>();
            super::git::operations::diff_content(
                &registry,
                &display_root,
                &display_path,
                staged,
                None,
                &WorkspaceEnv::Local,
            )
        })
        .await
        .map_err(|_| AccessError::invalid_request("diff failed"))?
        .map_err(|e| AccessError::invalid_request(&e.to_string()))?;
        Ok(git_diff_payload(result))
    }

    /// `{spaceId, path?}`; lists the directories below a granted root.
    fn fs_list_dirs_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let obj = args
            .as_object()
            .ok_or_else(|| AccessError::invalid_request("unexpected argument"))?;
        if obj
            .keys()
            .any(|k| k != "spaceId" && k != "path")
        {
            return Err(AccessError::invalid_request("unexpected argument"));
        }
        let space_id = obj
            .get("spaceId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
        let path = match obj.get("path") {
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(serde_json::Value::Null) | None => None,
            _ => return Err(AccessError::invalid_request("invalid path")),
        };
        let can_create = self
            .app
            .try_state::<WebRemoteState>()
            .map(|state| state.devices().has_app(&scope.device_id))
            .unwrap_or(false);

        // Local space without a folder: start from home (create-space
        // devices only; monitor-only devices keep the old error).
        let root_meta = self.workspace_service().remote_space_meta(space_id)?;
        let local_no_folder = root_meta
            .as_ref()
            .is_some_and(|m| m.env.is_local() && m.root.is_none());
        if local_no_folder {
            if !can_create {
                return Err(AccessError::not_found("space has no folder"));
            }
            let home = dirs::home_dir()
                .ok_or_else(|| AccessError::not_found("home folder unavailable"))?;
            let home = crate::modules::fs::to_canon(&home);
            let target = match path {
                None => home,
                Some(p) => {
                    if !std::path::Path::new(p).is_absolute() {
                        return Err(AccessError::invalid_request("path must be absolute"));
                    }
                    p.to_string()
                }
            };
            return list_scoped_dirs("/", std::path::Path::new("/"), Some(&target));
        }

        let (display, canonical) = self.granted_local_root(scope, space_id)?;
        // Devices that may create a space can navigate up to /, even from the
        // space root. Monitor-only devices stay inside their granted space.
        if can_create {
            let target = match path {
                None => display.clone(),
                Some(p) => {
                    // Inside the granted space: accept (and keep canonical
                    // confinement for the initial/root case). Outside: absolute only.
                    if scoped::confine(&display, &canonical, p).is_err()
                        && !std::path::Path::new(p).is_absolute() {
                            return Err(AccessError::invalid_request("path must be absolute"));
                        }
                    p.to_string()
                }
            };
            return list_scoped_dirs("/", std::path::Path::new("/"), Some(&target));
        }

        let inside = match path {
            None => true,
            Some(p) => scoped::confine(&display, &canonical, p).is_ok(),
        };
        if !inside {
            return Err(AccessError::denied("path is outside this space"));
        }
        list_scoped_dirs(&display, &canonical, path)
    }
}

/// A repo owned by this document; `space_id` empty skips the space check.
fn owned_repo_root(
    doc: &scoped::RemoteDocument,
    repo_id: &str,
    space_id: &str,
) -> Result<std::path::PathBuf, AccessError> {
    let Some(rec) = doc.scm_repos.get(repo_id) else {
        return Err(AccessError::not_found("repository not owned"));
    };
    if !space_id.is_empty() && rec.space_id != space_id {
        return Err(AccessError::not_found("repository not owned"));
    }
    Ok(rec.repo_root.clone())
}

/// Canonical repository root when it lies inside the granted space; a repo
/// above the space root would expose files outside the grant through `:files`.
fn scm_root_within(
    granted: &std::path::Path,
    repo_root: &str,
) -> Result<std::path::PathBuf, serde_json::Value> {
    let canonical = std::fs::canonicalize(repo_root)
        .map_err(|_| serde_json::json!({ "unavailable": "repository root is unavailable" }))?;
    if canonical.starts_with(granted) {
        Ok(canonical)
    } else {
        Err(serde_json::json!({
            "unavailable": "repository root is outside this space",
        }))
    }
}

/// `{spaceId, repoId, path, staged}` with `staged` defaulting to false.
fn git_diff_args(args: &serde_json::Value) -> Result<(String, String, String, bool), AccessError> {
    let obj = args
        .as_object()
        .ok_or_else(|| AccessError::invalid_request("unexpected argument"))?;
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "spaceId" | "repoId" | "path" | "staged"))
    {
        return Err(AccessError::invalid_request("unexpected argument"));
    }
    let get = |key: &str| {
        obj.get(key)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| AccessError::invalid_request(&format!("missing {key}")))
    };
    let staged = match obj.get("staged") {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Null) | None => false,
        _ => return Err(AccessError::invalid_request("invalid staged")),
    };
    Ok((get("spaceId")?, get("repoId")?, get("path")?, staged))
}

/// The canonical spelling of a stored space root, which must still be a
/// directory. A root is stored canonical at create time; when the alias it
/// was created from has since been retargeted, canonicalization resolves
/// elsewhere and the registry no longer covers the folder, so the caller is
/// denied instead of silently following the new target.
fn trusted_root(
    registry: &super::workspace::WorkspaceRegistry,
    root: &str,
) -> Result<std::path::PathBuf, AccessError> {
    let canonical = std::fs::canonicalize(root)
        .map_err(|_| AccessError::not_found("space folder unavailable"))?;
    if !canonical.is_dir() {
        return Err(AccessError::not_found("space folder unavailable"));
    }
    // A stored root is canonical: following a retargeted symlink (or any
    // other alias) must not resolve to a different folder, even when that
    // folder is still covered by the registry (e.g. HOME).
    if crate::modules::fs::to_canon(&canonical) != root {
        return Err(AccessError::invalid_request("space folder is not authorized"));
    }
    if !registry.covers(
        &super::workspace::core_env(&WorkspaceEnv::Local),
        &crate::modules::fs::to_canon(&canonical),
    ) {
        return Err(AccessError::invalid_request("space folder is not authorized"));
    }
    Ok(canonical)
}

/// Joins a repo-relative `path` to `repo_root` and confines the result under
/// the granted canonical root: absolute paths, `..` and empty are rejected
/// before any I/O.
fn repo_relative_path(
    repo_root: &std::path::Path,
    granted: &std::path::Path,
    path: &str,
) -> Result<std::path::PathBuf, AccessError> {
    let rel = std::path::Path::new(path);
    if path.is_empty() || rel.is_absolute() || rel.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(AccessError::invalid_request("path must be repository-relative"));
    }
    let joined = repo_root.join(rel);
    let real = match std::fs::canonicalize(&joined) {
        Ok(real) => real,
        // A deleted file (its diff still comes from index/HEAD): validate the
        // nearest existing ancestor and re-attach the missing tail.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            resolve_deleted_path(repo_root, &joined)?
        }
        Err(_) => return Err(AccessError::not_found("file not found")),
    };
    if !real.starts_with(repo_root) || !real.starts_with(granted) {
        return Err(AccessError::invalid_request("path escapes space root"));
    }
    Ok(real)
}

/// The spelling a deleted path resolves to: its deepest existing ancestor,
/// canonicalized, with the missing components re-attached.
fn resolve_deleted_path(
    repo_root: &std::path::Path,
    joined: &std::path::Path,
) -> Result<std::path::PathBuf, AccessError> {
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cursor = joined;
    loop {
        let Some(name) = cursor.file_name() else {
            return Err(AccessError::invalid_request("path must be repository-relative"));
        };
        let Some(parent) = cursor.parent() else {
            return Err(AccessError::invalid_request("path must be repository-relative"));
        };
        tail.push(name);
        match std::fs::canonicalize(parent) {
            Ok(canonical_parent) => {
                if !canonical_parent.starts_with(repo_root) {
                    return Err(AccessError::invalid_request("path escapes space root"));
                }
                let mut resolved = canonical_parent;
                for component in tail.iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => cursor = parent,
            Err(_) => return Err(AccessError::not_found("file not found")),
        }
    }
}

/// `GitDiffContentResult` JSON, with contents blanked once both sides exceed
/// the scoped read cap.
fn git_diff_payload(result: super::git::types::GitDiffContentResult) -> serde_json::Value {
    let total = result.original_content.len() + result.modified_content.len();
    let too_large = total as u64 > MAX_SCOPED_READ;
    serde_json::json!({
        "originalContent": if too_large { String::new() } else { result.original_content },
        "modifiedContent": if too_large { String::new() } else { result.modified_content },
        "isBinary": result.is_binary,
        "fallbackPatch": result.fallback_patch,
        "truncated": result.truncated || too_large,
    })
}

/// Cap on one directory listing; `truncated` says the rest was dropped.
#[cfg(test)]
const MAX_DIR_ENTRIES: usize = 500;

/// Lists the immediate subdirectories of `root` (or of a confined `path`):
/// dotdirs and symlinks leaving the granted root are skipped, names are
/// sorted case-insensitively and `parent` is `null` at the root.
fn list_scoped_dirs(
    display: &str,
    canonical: &std::path::Path,
    path: Option<&str>,
) -> Result<serde_json::Value, AccessError> {
    let display_root = display.trim_end_matches('/');
    let display_root = if display_root.is_empty() { "/" } else { display_root };
    let dir_display = path.unwrap_or(display_root).trim_end_matches('/');
    let dir_display = if dir_display.is_empty() { display_root } else { dir_display };
    if dir_display != display_root {
        scoped::confine(display_root, canonical, dir_display)?;
    }
    let real = std::fs::canonicalize(dir_display)
        .map_err(|_| AccessError::not_found("folder not found"))?;
    if !real.starts_with(canonical) {
        return Err(AccessError::invalid_request("path escapes space root"));
    }
    let meta = std::fs::metadata(&real)
        .map_err(|_| AccessError::not_found("folder not found"))?;
    if !meta.is_dir() {
        return Err(AccessError::invalid_request("not a folder"));
    }
    let entries = std::fs::read_dir(&real)
        .map_err(|_| AccessError::not_found("folder not found"))?;
    let mut dirs: Vec<(String, String)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let entry_path = entry.path();
        let Ok(link_meta) = std::fs::symlink_metadata(&entry_path) else {
            continue;
        };
        let is_dir = if link_meta.is_symlink() {
            // Symlinks are followed only when they stay inside the grant.
            match std::fs::canonicalize(&entry_path) {
                Ok(target) => {
                    target.starts_with(canonical)
                        && std::fs::metadata(&target).is_ok_and(|m| m.is_dir())
                }
                Err(_) => false,
            }
        } else {
            link_meta.is_dir()
        };
        if !is_dir {
            continue;
        }
        let child_display = if dir_display == display_root {
            if display_root == "/" {
                format!("/{name}")
            } else {
                format!("{display_root}/{name}")
            }
        } else {
            format!("{dir_display}/{name}")
        };
        dirs.push((name, child_display));
    }
    dirs.sort_by(|a, b| tyller_state::explorer::natural_cmp(&a.0, &b.0));
    let parent = (dir_display != display_root).then(|| {
        std::path::Path::new(dir_display)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|p| {
                if display_root == "/" {
                    true
                } else {
                    p.starts_with(&format!("{display_root}/"))
                }
            })
            .unwrap_or_else(|| display_root.to_string())
    });
    Ok(serde_json::json!({
        "path": dir_display,
        "parent": parent,
        "dirs": dirs.into_iter()
            .map(|(name, path)| serde_json::json!({ "name": name, "path": path }))
            .collect::<Vec<_>>(),
    }))
}

fn read_scoped_path(
    display: &str,
    canonical: &std::path::Path,
    path: &str,
) -> Result<serde_json::Value, AccessError> {
    scoped::confine(display, canonical, path)?;
    let real = std::fs::canonicalize(path)
        .map_err(|_| AccessError::not_found("file not found"))?;
    if !real.starts_with(canonical) {
        return Err(AccessError::invalid_request("path escapes space root"));
    }
    let meta = std::fs::metadata(&real)
        .map_err(|_| AccessError::not_found("file not found"))?;
    if !meta.is_file() {
        return Err(AccessError::invalid_request("not a file"));
    }
    let size = meta.len();
    if size > MAX_SCOPED_READ {
        return Ok(serde_json::json!({
            "kind": "tooLarge",
            "path": path,
            "size": size,
            "limit": MAX_SCOPED_READ,
        }));
    }
    // Read the resolved path, never the caller's string: the final
    // component may have been swapped to a symlink after `confine`.
    let mut bytes = Vec::with_capacity(size as usize);
    {
        use std::io::Read as _;
        let file = std::fs::File::open(&real)
            .map_err(|_| AccessError::not_found("file not found"))?;
        file.take(MAX_SCOPED_READ + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| AccessError::invalid_request("file unreadable"))?;
    }
    let size = bytes.len() as u64;
    if size > MAX_SCOPED_READ {
        return Ok(serde_json::json!({
            "kind": "tooLarge",
            "path": path,
            "size": size,
            "limit": MAX_SCOPED_READ,
        }));
    }
    let head = &bytes[..bytes.len().min(8192)];
    let is_text = !head.contains(&0) && std::str::from_utf8(&bytes).is_ok();
    if !is_text {
        return Ok(serde_json::json!({
            "kind": "binary",
            "path": path,
            "size": size,
            "mime": scoped_mime(path),
        }));
    }
    let content = String::from_utf8(bytes).unwrap_or_default();
    let language = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    Ok(serde_json::json!({
        "kind": "text",
        "path": path,
        "size": size,
        "content": content,
        "language": language,
    }))
}

/// Cached walk younger than the window, else nothing (caller starts a walk).
fn folder_walk_hit(walks: &HashMap<String, FolderWalk>, space_id: &str) -> Option<(Option<u64>, bool)> {
    let walk = walks.get(space_id)?;
    (walk.started.elapsed() < RESOURCE_WALK_WINDOW).then_some((walk.bytes, walk.truncated))
}

/// Redacted wire payload: never `hostName` or the disk list.
fn snapshot_payload(
    usage: &sysmon::ResourceUsage,
    sampled_at: u64,
    disk: Option<(u64, u64)>,
    (folder_bytes, folder_truncated): (Option<u64>, bool),
) -> serde_json::Value {
    serde_json::json!({
        "sampledAt": sampled_at,
        "cpuPercent": usage.cpu_percent,
        "cpuCount": usage.cpu_count,
        "memUsedBytes": usage.mem_used_bytes,
        "memTotalBytes": usage.mem_total_bytes,
        "disk": disk.map(|(used, total)| serde_json::json!({
            "usedBytes": used,
            "totalBytes": total,
        })),
        "folderBytes": folder_bytes,
        "folderTruncated": folder_truncated,
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Args object with exactly the allowed string keys; anything else is a
/// caller bug, per the scoped contract.
fn string_args(
    args: &serde_json::Value,
    keys: &[&str],
) -> Result<Vec<String>, AccessError> {
    let obj = args
        .as_object()
        .ok_or_else(|| AccessError::invalid_request("unexpected argument"))?;
    if obj.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(AccessError::invalid_request("unexpected argument"));
    }
    keys.iter()
        .map(|key| {
            obj.get(*key)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or_else(|| AccessError::invalid_request(&format!("missing {key}")))
        })
        .collect()
}

/// Exactly one allowed key, `spaceId`.
fn only_string_arg(args: &serde_json::Value, key: &str) -> Result<String, AccessError> {
    string_args(args, &[key]).map(|mut values| values.remove(0))
}

fn scoped_mime(path: &str) -> &'static str {
    match std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

pub(crate) fn verify_local_space_root(
    root: &str,
    granted_canonical: &std::path::Path,
) -> Result<String, AccessError> {
    let verified = std::fs::canonicalize(root)
        .ok()
        .filter(|path| path.is_dir() && path.starts_with(granted_canonical))
        .ok_or_else(|| AccessError::invalid_request("folder unavailable"))?;
    Ok(crate::modules::fs::to_canon(&verified))
}

/// Decide whether a local folder path may be used as a space root.
/// `can_create` means the device holds the app grant (all spaces / may create).
/// Limited devices may only pick a folder inside one of their granted local roots.
pub(crate) fn decide_local_folder_access(
    can_create: bool,
    root: &str,
    granted_local_roots: &[std::path::PathBuf],
) -> Result<String, AccessError> {
    if can_create {
        if !std::path::Path::new(root).is_absolute()
            || std::path::Path::new(root)
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(AccessError::invalid_request("path must be absolute"));
        }
        let verified = std::fs::canonicalize(root)
            .ok()
            .filter(|path| path.is_dir())
            .ok_or_else(|| AccessError::invalid_request("folder unavailable"))?;
        return Ok(crate::modules::fs::to_canon(&verified));
    }
    let canonical = granted_local_roots
        .iter()
        .find(|canonical| scoped::confine(&canonical.to_string_lossy(), canonical, root).is_ok())
        .ok_or_else(|| AccessError::denied("path is outside this space"))?;
    verify_local_space_root(root, canonical)
}

/// An absolute path on a server without `..`. Its rules are the server's, never
/// those of the machine this app runs on.
pub(crate) fn is_plain_server_path(path: &str) -> bool {
    path.starts_with('/') && !path.split('/').any(|part| part == "..")
}

pub(crate) fn ssh_space_root_allows(
    target_host: &str,
    root: &str,
    granted: &[(String, String)],
) -> bool {
    if !is_plain_server_path(root) {
        return false;
    }
    for (granted_host, space_root) in granted {
        if granted_host != target_host {
            continue;
        }
        let trimmed = space_root.trim_end_matches('/');
        if root == space_root || root == trimmed || root.starts_with(&format!("{}/", trimmed)) {
            return true;
        }
    }
    false
}

pub(crate) fn ssh_space_roots_for_scope(
    ws: &WorkspaceService,
    scope: &AccessScope,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for space_id in &scope.space_ids {
        let Some((root, env)) = ws.space_root_env(space_id) else {
            continue;
        };
        let (Some(root), WorkspaceEnv::Ssh { host }) = (root, env) else {
            continue;
        };
        out.push((host.to_string(), root));
    }
    out
}

fn browser_full_access<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
) -> Result<(), AccessError> {
    let devices = app.state::<WebRemoteState>().devices();
    if devices.is_full(&scope.device_id, scope.grant_epoch) {
        Ok(())
    } else {
        Err(AccessError::denied("full access required"))
    }
}

fn parse_workspace_pane_args(
    args: &serde_json::Value,
) -> Result<(u32, tyller_state::workspace::pane::PaneAction, tyller_state::workspace::Stamp), AccessError> {
    let tab_id = args
        .get("tabId")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| AccessError::invalid_request("missing tabId"))?;
    let action = args
        .get("action")
        .cloned()
        .and_then(|value| serde_json::from_value::<tyller_state::workspace::pane::PaneAction>(value).ok())
        .ok_or_else(|| AccessError::invalid_request("invalid action"))?;
    let (boot, rev) = scoped::parse_base(
        args.get("base")
            .ok_or_else(|| AccessError::invalid_request("missing base"))?,
    )?;
    let expected = tyller_state::workspace::Stamp {
        boot_id: tyller_state::workspace::BootId(boot),
        rev: rev.to_string(),
    };
    Ok((tab_id, action, expected))
}

fn browser_host_detached<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let detached = super::pty::hosted_client::detached(&app.state::<PtyState>());
    serde_json::to_value(detached).map_err(|_| {
        AccessError::new("workspace_unavailable", "could not serialize detached terminals")
    })
}

fn browser_host_stop_detached<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let id = args
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing id"))?;
    let started_ms = args
        .get("startedMs")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing startedMs"))?;
    let instance = args
        .get("instance")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing instance"))?
        .to_string();
    let protected = app.state::<WorkspaceService>().protected_hosted_ids();
    let stopped = super::pty::hosted_client::stop_detached(
        &app.state::<PtyState>(),
        &protected,
        id,
        started_ms,
        &instance,
    )
    .map_err(|error| AccessError::new("workspace_unavailable", &error))?;
    Ok(serde_json::json!(stopped))
}

fn browser_host_stop_all_detached<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let selected = args
        .get("selected")
        .cloned()
        .ok_or_else(|| AccessError::invalid_request("missing selected"))?;
    let selected: Vec<super::pty::hosted_client::DetachedSelection> =
        serde_json::from_value(selected)
            .map_err(|_| AccessError::invalid_request("invalid selected"))?;
    let stopped = super::pty::hosted_client::stop_all_detached(&app.state::<PtyState>(), selected)
        .map_err(|error| AccessError::new("workspace_unavailable", &error))?;
    Ok(serde_json::json!(stopped))
}

fn browser_reattach_args<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<(String, u64, u64, String), AccessError> {
    browser_full_access(app, scope)?;
    let space_id = args
        .get("spaceId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?
        .to_string();
    if !scope.space_ids.contains(&space_id) {
        return Err(AccessError::not_found("space not granted"));
    }
    let id = args
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing id"))?;
    let started_ms = args
        .get("startedMs")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing startedMs"))?;
    let instance = args
        .get("instance")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing instance"))?
        .to_string();
    Ok((space_id, id, started_ms, instance))
}

fn browser_mcp_root_allowed<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    root: &str,
) -> bool {
    let service = app.state::<WorkspaceService>();
    scope.space_ids.iter().any(|space_id| {
        service
            .remote_space_meta(space_id)
            .ok()
            .flatten()
            .is_some_and(|meta| meta.env.is_local() && meta.root.as_deref() == Some(root))
    })
}

async fn browser_mcp_config_read<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let root = args
        .get("root")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing root"))?;
    if !browser_mcp_root_allowed(app, scope, root) {
        return Err(AccessError::denied("root is not a granted local space"));
    }
    super::mcp_config::read_body(root.to_string())
        .await
        .map_err(|error| AccessError::invalid_request(&error))
}

async fn browser_mcp_config_save<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let root = args
        .get("root")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing root"))?
        .to_string();
    if !browser_mcp_root_allowed(app, scope, &root) {
        return Err(AccessError::denied("root is not a granted local space"));
    }
    let changes = args
        .get("changes")
        .cloned()
        .ok_or_else(|| AccessError::invalid_request("missing changes"))?;
    let data_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|_| AccessError::new("workspace_unavailable", "app data directory unavailable"))?;
    let backup = super::mcp_config::backup_path(&data_dir, &root);
    super::mcp_config::save_body(root, backup, changes)
        .await
        .map_err(|error| AccessError::invalid_request(&error))
}

impl AccessProvider for SolidAccess {
    fn current(&self, scope: &AccessScope) -> bool {
        self.scope_error(scope).is_none()
    }

    fn refusal(&self, scope: &AccessScope) -> Option<AccessError> {
        self.scope_error(scope).map(|error| match error.code.as_str() {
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
            let session_ok = pty.session_handle(pty_id).is_some_and(|session| {
                session.pane_id == Some(leaf_id)
            });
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
            let Some(root) = root else { continue; };
            if !matches!(env, WorkspaceEnv::Local) {
                continue;
            }
            let Ok(canon) = std::fs::canonicalize(&root) else { continue; };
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
        if !super::pty::pty_list_shells().iter().any(|s| s.path == shell) {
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
        self.open_vacant_leaves(&workspace, space_id, tab_id, false, None, (Some(shell.to_string()), None));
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
        self.open_vacant_leaves(&workspace, space_id, tab_id, false, Some(command), (None, None));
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
                let space_id = space_id.ok_or_else(|| AccessError::invalid_request("Missing spaceId."))?;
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
                let tab_id = tab_id.ok_or_else(|| AccessError::invalid_request("Missing tabId."))?;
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

/// Whether a recorded target is the one `pty_id` was opened or joined as:
/// a local shell (`sess-<id>`, instance `local-<id>`) or a shell held by the
/// terminal host (`host-<id>` on the host).
fn target_names_pty(target: &tyller_state::workspace::Target, pty_id: u32) -> bool {
    if target.pty_id != pty_id {
        return false;
    }
    if crate::modules::pty::hosted_client::is_hosted(&target.host_id.0) {
        return target.session_id.0 == format!("host-{pty_id}");
    }
    target.session_id.0 == format!("sess-{pty_id}")
        && target.pty_instance.0.ends_with(&format!("-{pty_id}"))
}

/// The start command an agent group types into its shells: one line, as
/// the desktop launcher's `validateAgentLaunchCommand` allows.
fn agent_command(command: &str) -> Result<String, AccessError> {
    let command = command.trim();
    if command.is_empty() || command.chars().count() > 256 || command.chars().any(char::is_control) {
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

/// A listed space may go away without ending the page; the one it shows only
/// when it was deleted.
fn names_other_space(topic: &str, doc: &scoped::RemoteDocument) -> bool {
    topic.strip_prefix("space:").is_some_and(|id| {
        doc.shown_space.as_deref().is_some_and(|shown| shown != id)
            && doc.selected_space.as_deref() != Some(id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;

    #[cfg(unix)]
    use std::os::unix::fs::symlink as create_test_dir_link;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_dir as create_test_dir_link;

    #[test]
    fn only_the_granted_app_document_can_move_a_space_to_itself_or_main() {
        let scope = AccessScope {
            session_id: "s1".into(), device_id: "d1".into(), document_id: "doc1".into(),
            grant_epoch: 1, tab: "tab1".into(), space_ids: ["sp1".to_string()].into_iter().collect(),
        };
        let own = "remote-d1-tab1";
        for label in [own, "main"] {
            assert!(authorize_space_view(&scope, true, own, "sp1", label).is_ok());
            assert!(authorize_space_view(&scope, false, own, "sp1", label).is_err());
            assert!(authorize_space_view(&scope, true, own, "sp2", label).is_err());
        }
        for label in ["remote-d2-tab1", "remote-d1-tab2", "space-sp1"] {
            assert!(authorize_space_view(&scope, true, own, "sp1", label).is_err());
        }
        assert!(scoped::SCOPED_COMMANDS.contains(&"workspace_set_space_view"));
        for cmd in [
            "workspace_command",
            "workspace_pane",
            "host_detached",
            "host_stop_detached",
            "host_stop_all_detached",
            "host_reattach_detached",
            "mcp_config_read",
            "mcp_config_save",
            "agent_usage_snapshot",
        ] {
            assert!(scoped::SCOPED_COMMANDS.contains(&cmd), "{cmd}");
        }
    }

    #[test]
    fn cli_decision_touch_bumps_only_subscribed_doc() {
        use super::scoped::RemoteDocument;
        use crate::modules::web_remote::access::AccessScope;
        let scope = AccessScope {
            session_id: "s1".into(),
            device_id: "d1".into(),
            document_id: "doc1".into(),
            grant_epoch: 1,
            tab: "tab1".into(),
            space_ids: ["sp1".to_string()].into_iter().collect(),
        };
        let mut owner = RemoteDocument::new(&scope);
        owner.subscriptions.insert("cli-decisions".into());
        let mut other = RemoteDocument::new(&scope);
        other.subscriptions.insert("workspace".into());
        let owner_rev = owner.rev;
        let other_rev = other.rev;
        let mut docs = std::collections::HashMap::new();
        docs.insert("t1".into(), owner);
        docs.insert("t2".into(), other);
        assert!(super::bump_docs_for_topic(&mut docs, "cli-decisions"));
        assert!(docs["t1"].rev > owner_rev);
        assert_eq!(docs["t2"].rev, other_rev, "unrelated doc must not be bumped");
        assert!(!super::bump_docs_for_topic(&mut docs, "other"));
    }

    #[test]
    fn a_pty_is_streamed_only_as_the_target_it_was_opened_or_joined_as() {
        use tyller_state::workspace::{
            DurableSpaceId, HostId, PaneId, PaneKey, PtyInstanceId, SessionId, Target,
        };
        let target = |host: &str, session: &str, instance: &str, id: u32| Target {
            pane: PaneKey {
                space_id: DurableSpaceId("s".into()),
                pane_id: PaneId("pane_1".into()),
            },
            host_id: HostId(host.into()),
            session_id: SessionId(session.into()),
            pty_instance: PtyInstanceId(instance.into()),
            pty_id: id,
        };
        assert!(target_names_pty(&target("local", "sess-7", "local-7", 7), 7));
        assert!(!target_names_pty(&target("local", "sess-7", "local-7", 7), 8));
        let hosted = 1_073_741_948;
        assert!(target_names_pty(
            &target("tyller-host", &format!("host-{hosted}"), "ec65510ff1a06e47", hosted),
            hosted
        ));
        assert!(!target_names_pty(
            &target("tyller-host", "host-1", "ec65510ff1a06e47", hosted),
            hosted
        ));
    }

    #[test]
    fn agent_command_is_one_short_line() {
        assert_eq!(agent_command("  claude --resume ").unwrap(), "claude --resume");
        assert!(agent_command("").is_err());
        assert!(agent_command("claude\nrm -rf ~").is_err());
        assert!(agent_command("a\u{1b}[2J").is_err());
        assert!(agent_command(&"x".repeat(257)).is_err());
        assert!(agent_command(&"x".repeat(256)).is_ok());
    }

    /// A waiting poll parked at `rev` must, once the doc is bumped by a
    /// switchSpace-style mutation, answer with a single-`rev` snapshot
    /// (never same-rev replaces with `snapshot: false`). `SolidAccess`
    /// needs a Wry `AppHandle`, so exercise the watch/bump contract the
    /// wake branch of `poll` relies on, plus the `RemoteDocument` bump.
    #[test]
    fn poll_woken_by_switch_space_returns_fresh_snapshot() {
        tauri::async_runtime::block_on(async {
            let (tx, mut rx) = watch::channel(0u64);
            let scope = AccessScope {
                device_id: "dev".into(),
                tab: String::new(),
                session_id: "sess".into(),
                document_id: "doc".into(),
                grant_epoch: 1,
                space_ids: ["sp-1".to_string(), "sp-2".to_string()]
                    .into_iter()
                    .collect(),
            };
            let mut doc = scoped::RemoteDocument::new(&scope);
            doc.rev = 5;
            doc.needs_snapshot = false;
            let rev0 = doc.rev;

            // Park like `poll` does after `subscribe()`.
            let mut rx2 = tx.subscribe();
            rx2.borrow_and_update();
            let waiter = async move {
                let _ = rx2.changed().await;
            };
            tokio::pin!(waiter);
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            assert!(waiter.as_mut().poll(&mut cx).is_pending());

            // Wake exactly as switchSpace / explorer_set_expanded do:
            // mutate doc, bump, then signal `touch`.
            doc.selected_space = Some("sp-2".into());
            doc.needs_snapshot = true;
            doc.bump();
            tx.send_modify(|v| *v += 1);
            assert!(tokio::time::timeout(std::time::Duration::from_secs(5), waiter)
                .await
                .is_ok());

            // Post-wake contract (same block as poll's Ok(Ok(())) branch):
            // bump once more cleared the snapshot flag at the NEW rev and
            // frames built from this live doc carry that rev, snapshot:true.
            doc.needs_snapshot = false;
            doc.bump();
            assert!(doc.rev > rev0, "woken poll rev must exceed since: {}", doc.rev);
            assert_eq!(doc.selected_space.as_deref(), Some("sp-2"));
            let _ = &mut rx;
        });
    }

    /// Regression (Stage 4c): parked poll must wake <100ms after
    /// subscribe_toggle / explorer_action bump the doc. Those paths call
    /// `touch()` right after `bump()`; a bare bump without touch parks
    /// until POLL_WAIT (15s). Exercise the EXACT wake contract of both:
    /// mutate+bump+touch on the `changes` watch wakes a parked receiver.
    #[test]
    fn subscribe_and_explorer_bump_plus_touch_wake_parked_poll_fast() {
        tauri::async_runtime::block_on(async {
            for toggle in [true, false] {
                let (tx, _rx0) = watch::channel(0u64);
                let mut parked = tx.subscribe();
                parked.borrow_and_update();
                let waiter = async move {
                    let _ = parked.changed().await;
                };
                tokio::pin!(waiter);
                let waker = std::task::Waker::noop();
                let mut cx = std::task::Context::from_waker(waker);
                assert!(waiter.as_mut().poll(&mut cx).is_pending());
                // EXACT sequence subscribe_toggle / explorer_action use
                // post-fix: bump the doc rev, then touch() (send_modify).
                let scope = AccessScope {
                    device_id: "dev".into(),
                    tab: String::new(),
                    session_id: "sess".into(),
                    document_id: "doc".into(),
                    grant_epoch: 1,
                    space_ids: ["sp-1".into()].into_iter().collect(),
                };
                let mut doc = scoped::RemoteDocument::new(&scope);
                let rev0 = doc.rev;
                if toggle {
                    doc.subscriptions.insert("explorer:2".into());
                } else {
                    doc.subscriptions.remove("explorer:2");
                }
                doc.needs_snapshot = true;
                doc.bump();
                tx.send_modify(|v| *v += 1); // == Self::touch()
                assert_eq!(doc.rev, rev0 + 1);
                let woke = tokio::time::timeout(
                    std::time::Duration::from_millis(100),
                    waiter,
                )
                .await;
                assert!(
                    woke.is_ok(),
                    "parked poll must wake <100ms after bump+touch (toggle={toggle})"
                );
            }
        });
    }

    #[test]
    fn snapshot_args_reject_extra_and_missing_keys() {
        let err = only_string_arg(&serde_json::json!({"spaceId":"s","path":"/etc"}), "spaceId")
            .unwrap_err();
        assert_eq!(err.code, "invalid_request");
        assert_eq!(
            only_string_arg(&serde_json::json!({}), "spaceId")
                .unwrap_err()
                .code,
            "invalid_request"
        );
        assert_eq!(
            only_string_arg(&serde_json::json!({"spaceId":"sp-1"}), "spaceId").unwrap(),
            "sp-1"
        );
        let both = string_args(
            &serde_json::json!({"spaceId":"sp-1","path":"/tmp/x"}),
            &["spaceId", "path"],
        )
        .unwrap();
        assert_eq!(both, vec!["sp-1".to_string(), "/tmp/x".to_string()]);
    }

    #[test]
    fn snapshot_payload_has_no_host_name_or_disks() {
        let usage = sysmon::ResourceUsage {
            cpu_percent: 12.5,
            mem_used_bytes: 1,
            mem_total_bytes: 2,
            tyller_bytes: 3,
            load1: Some(0.5),
            cpu_count: 8,
            host_name: Some("secret-host".into()),
            disks: vec![sysmon::DiskInfo {
                mount_point: "/".into(),
                name: "sda".into(),
                used_bytes: 4,
                total_bytes: 5,
                removable: false,
            }],
        };
        let value = snapshot_payload(&usage, 1234, Some((4, 5)), (Some(7), false));
        let obj = value.as_object().unwrap();
        assert!(!obj.keys().any(|k| k == "hostName" || k == "disks"));
        assert!(!value.to_string().contains("secret-host"));
        assert_eq!(value["sampledAt"], 1234);
        assert_eq!(value["cpuPercent"], 12.5);
        assert_eq!(value["disk"]["usedBytes"], 4);
        assert_eq!(value["folderBytes"], 7);
        assert_eq!(value["folderTruncated"], false);
    }

    #[test]
    fn folder_walk_is_cached_inside_60s() {
        let mut walks = HashMap::new();
        assert!(folder_walk_hit(&walks, "sp-1").is_none());
        walks.insert(
            "sp-1".to_string(),
            FolderWalk { started: Instant::now(), done: true, bytes: Some(42), truncated: false },
        );
        assert_eq!(folder_walk_hit(&walks, "sp-1"), Some((Some(42), false)));
        assert_eq!(folder_walk_hit(&walks, "sp-2"), None);
        walks.insert(
            "sp-1".to_string(),
            FolderWalk {
                started: Instant::now() - RESOURCE_WALK_WINDOW - std::time::Duration::from_secs(1),
                done: true,
                bytes: Some(42),
                truncated: true,
            },
        );
        assert_eq!(folder_walk_hit(&walks, "sp-1"), None);
    }

    #[test]
    fn scoped_read_confines_and_classifies() {
        let root = tempfile::tempdir().unwrap();
        let root_path = std::fs::canonicalize(root.path()).unwrap();
        let display = root_path.to_string_lossy().into_owned();
        let text = root_path.join("main.rs");
        std::fs::write(&text, b"fn main() {}").unwrap();
        let text_s = text.to_string_lossy().into_owned();
        let value = read_scoped_path(&display, &root_path, &text_s).unwrap();
        assert_eq!(value["kind"], "text");
        assert_eq!(value["content"], "fn main() {}");
        assert_eq!(value["language"], "rs");

        let binary = root_path.join("blob.png");
        std::fs::write(&binary, [0u8, 1, 2, 3]).unwrap();
        let binary_s = binary.to_string_lossy().into_owned();
        let value = read_scoped_path(&display, &root_path, &binary_s).unwrap();
        assert_eq!(value["kind"], "binary");
        assert_eq!(value["mime"], "image/png");

        let big = root_path.join("big.txt");
        std::fs::write(&big, vec![b'a'; MAX_SCOPED_READ as usize + 1]).unwrap();
        let big_s = big.to_string_lossy().into_owned();
        let value = read_scoped_path(&display, &root_path, &big_s).unwrap();
        assert_eq!(value["kind"], "tooLarge");
        assert_eq!(value["limit"], MAX_SCOPED_READ);

        // Directory, outside-root, `..` and symlink-out all fail.
        let err = read_scoped_path(&display, &root_path, &display).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let err = read_scoped_path(&display, &root_path, "/etc/passwd").unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let escape = root_path.join("..").join("escape.txt");
        let err = read_scoped_path(&display, &root_path, escape.to_str().unwrap()).unwrap_err();
        assert_eq!(err.code, "invalid_request");

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("secret.txt");
            std::fs::write(&secret, b"secret").unwrap();
            let link = root_path.join("link.txt");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            let err = read_scoped_path(&display, &root_path, link.to_str().unwrap()).unwrap_err();
            assert_eq!(err.code, "invalid_request");
        }
    }

    fn doc_with_repo(root: &std::path::Path, space_id: &str) -> scoped::RemoteDocument {
        let scope = AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "sess".into(),
            document_id: "doc".into(),
            grant_epoch: 1,
            space_ids: [space_id.to_string()].into_iter().collect(),
        };
        let mut doc = scoped::RemoteDocument::new(&scope);
        doc.scm_repos.insert(
            "repo1".into(),
            scoped::ScmRepoRec {
                space_id: space_id.to_string(),
                repo_root: root.to_path_buf(),
            },
        );
        doc
    }

    #[test]
    fn scm_open_scoped_no_path_arg() {
        // The command takes only {token, spaceId}; a caller-supplied path
        // (or any other key) is rejected before any I/O.
        let err = string_args(
            &serde_json::json!({"token":"t","spaceId":"sp","path":"/tmp"}),
            &["token", "spaceId"],
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_request");
        assert!(string_args(
            &serde_json::json!({"token":"t","spaceId":"sp"}),
            &["token", "spaceId"]
        )
        .is_ok());
    }

    #[test]
    fn scm_open_scoped_repo_above_space_unavailable() {
        let space = tempfile::tempdir().unwrap();
        let granted = std::fs::canonicalize(space.path()).unwrap();
        let inside = granted.join("sub");
        std::fs::create_dir(&inside).unwrap();
        assert!(scm_root_within(&granted, inside.to_str().unwrap()).is_ok());
        // A monorepo root above the space root must not be exposed.
        let parent = granted.parent().unwrap();
        let value = scm_root_within(&granted, parent.to_str().unwrap()).unwrap_err();
        assert_eq!(value["unavailable"], "repository root is outside this space");
    }

    #[test]
    fn git_topic_requires_owned_repo() {
        let root = tempfile::tempdir().unwrap();
        let doc = doc_with_repo(root.path(), "sp-1");
        assert!(owned_repo_root(&doc, "repo1", "sp-1").is_ok());
        // Unknown repo and a foreign space both read as not owned.
        assert_eq!(
            owned_repo_root(&doc, "nope", "sp-1").unwrap_err().code,
            "not_found"
        );
        assert_eq!(
            owned_repo_root(&doc, "repo1", "sp-2").unwrap_err().code,
            "not_found"
        );
    }

    #[test]
    fn git_diff_scoped_rejects_abs_and_parent() {
        let root = tempfile::tempdir().unwrap();
        let granted = std::fs::canonicalize(root.path()).unwrap();
        for bad in ["/etc/passwd", "../escape", "", "a/../../b"] {
            let err = repo_relative_path(&granted, &granted, bad).unwrap_err();
            assert_eq!(err.code, "invalid_request", "{bad:?}");
        }
        let file = granted.join("src").join("main.rs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        assert!(repo_relative_path(&granted, &granted, "src/main.rs").is_ok());
    }

    #[test]
    fn explorer_anchors_at_space_root_and_rejects_foreign_cwd() {
        // #3: the client may open the explorer at its launch cwd. The server
        // always anchors at the space root, so a cwd outside the root cannot
        // widen the scope; the client falls back to this root on that error.
        let space = tempfile::tempdir().unwrap();
        let anchor = std::fs::canonicalize(space.path()).unwrap();
        let display = anchor.to_string_lossy().into_owned();
        assert!(scoped::confine(&display, &anchor, &display).is_ok());
        let inside = anchor.join("sub");
        std::fs::create_dir(&inside).unwrap();
        assert!(scoped::confine(&display, &anchor, inside.to_str().unwrap()).is_ok());
        let err = scoped::confine(&display, &anchor, "/home/ada").unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn deleted_path_confines_through_ancestor() {
        let root = tempfile::tempdir().unwrap();
        let granted = std::fs::canonicalize(root.path()).unwrap();
        std::fs::create_dir_all(granted.join("src")).unwrap();
        // A removed file resolves via its deepest existing ancestor.
        let resolved = repo_relative_path(&granted, &granted, "src/gone.txt").unwrap();
        assert_eq!(resolved, granted.join("src/gone.txt"));
        // A removed subtree still lands under the granted root.
        let resolved = repo_relative_path(&granted, &granted, "a/b/c/gone.txt").unwrap();
        assert_eq!(resolved, granted.join("a/b/c/gone.txt"));
        // An escaping ancestor is refused, and an empty tail never resolves.
        let err = resolve_deleted_path(&granted, &granted.join("..").join("x")).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn trusted_root_rejects_retargeted_symlink() {
        let space = tempfile::tempdir().unwrap();
        let granted = std::fs::canonicalize(space.path()).unwrap();
        let registry = super::super::workspace::WorkspaceRegistry::default();
        registry.authorize(&granted).unwrap();
        // A stored canonical root passes the identity + grant check.
        let canon = crate::modules::fs::to_canon(&granted);
        assert_eq!(trusted_root(&registry, &canon).unwrap(), granted);

        #[cfg(unix)]
        {
            let alias_parent = tempfile::tempdir().unwrap();
            let alias = alias_parent.path().join("space");
            std::os::unix::fs::symlink(&granted, &alias).unwrap();
            let alias_s = alias.to_string_lossy().into_owned();
            // An alias is not the stored canonical root: rejected even before
            // it is retargeted.
            let err = trusted_root(&registry, &alias_s).unwrap_err();
            assert_eq!(err.code, "invalid_request");
            // Retargeting keeps it rejected.
            let outsider = tempfile::tempdir().unwrap();
            std::fs::remove_file(&alias).unwrap();
            std::os::unix::fs::symlink(outsider.path(), &alias).unwrap();
            let err = trusted_root(&registry, &alias_s).unwrap_err();
            assert_eq!(err.code, "invalid_request");
        }
    }

    #[test]
    #[cfg(unix)]
    fn trusted_root_rejects_retargeted_proj_symlink() {
        let home = tempfile::tempdir().unwrap();
        let home_canon = std::fs::canonicalize(home.path()).unwrap();
        let registry = super::super::workspace::WorkspaceRegistry::default();
        registry.authorize(&home_canon).unwrap();
        let proj = home.path().join("proj");
        std::fs::create_dir(&proj).unwrap();
        let sub = proj.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let root = std::fs::canonicalize(&sub).unwrap();
        let root_s = crate::modules::fs::to_canon(&root);
        assert_eq!(trusted_root(&registry, &root_s).unwrap(), root);

        let private = home.path().join("private");
        std::fs::create_dir(&private).unwrap();
        std::fs::create_dir(private.join("sub")).unwrap();
        std::fs::remove_dir_all(&proj).unwrap();
        std::os::unix::fs::symlink(&private, &proj).unwrap();
        let err = trusted_root(&registry, &root_s).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn git_diff_scoped_rejects_foreign_repo_id() {
        let root = tempfile::tempdir().unwrap();
        let doc = doc_with_repo(root.path(), "sp-1");
        assert_eq!(
            owned_repo_root(&doc, "repo1", "sp-2").unwrap_err().code,
            "not_found"
        );
        // `staged` must be a bool and unknown keys are refused.
        assert_eq!(
            git_diff_args(&serde_json::json!({
                "spaceId":"sp-1","repoId":"repo1","path":"a","staged":"yes"
            }))
            .unwrap_err()
            .code,
            "invalid_request"
        );
        assert_eq!(
            git_diff_args(&serde_json::json!({
                "spaceId":"sp-1","repoId":"repo1","path":"a","root":"/"
            }))
            .unwrap_err()
            .code,
            "invalid_request"
        );
        let ok = git_diff_args(&serde_json::json!({
            "spaceId":"sp-1","repoId":"repo1","path":"a"
        }))
        .unwrap();
        assert!(!ok.3);
    }

    #[test]
    fn list_dirs_parent_null_at_root() {
        let root = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(root.path()).unwrap();
        let display = crate::modules::fs::to_canon(&canonical);
        std::fs::create_dir(canonical.join("src")).unwrap();
        let value = list_scoped_dirs(&display, &canonical, None).unwrap();
        assert_eq!(value["parent"], serde_json::Value::Null);
        assert_eq!(value["dirs"][0]["name"], "src");
        assert_eq!(value["dirs"][0]["path"], format!("{display}/src"));
        let child = list_scoped_dirs(&display, &canonical, Some(&format!("{display}/src"))).unwrap();
        assert_eq!(child["parent"], display);
        assert_eq!(child["path"], format!("{display}/src"));
    }

    #[test]
    fn list_dirs_rejects_escape() {
        let root = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(root.path()).unwrap();
        let display = canonical.to_string_lossy().into_owned();
        for bad in ["/etc", "../up", "relative/path"] {
            let err = list_scoped_dirs(&display, &canonical, Some(bad)).unwrap_err();
            assert_eq!(err.code, "invalid_request", "{bad:?}");
        }
    }

    #[test]
    fn list_dirs_skips_symlink_out_and_dotdirs() {
        let root = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(root.path()).unwrap();
        let display = canonical.to_string_lossy().into_owned();
        std::fs::create_dir(canonical.join("keep")).unwrap();
        std::fs::create_dir(canonical.join(".hidden")).unwrap();
        std::fs::write(canonical.join("file.txt"), b"x").unwrap();
        #[cfg(unix)]
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), canonical.join("escape")).unwrap();
            std::fs::create_dir(canonical.join("target")).unwrap();
            std::os::unix::fs::symlink(canonical.join("target"), canonical.join("inside")).unwrap();
        }
        let value = list_scoped_dirs(&display, &canonical, None).unwrap();
        let names: Vec<&str> = value["dirs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"keep"));
        assert!(!names.contains(&".hidden"));
        assert!(!names.contains(&"file.txt"));
        #[cfg(unix)]
        {
            assert!(!names.contains(&"escape"), "symlink out is skipped");
            assert!(names.contains(&"inside"), "symlink in is kept");
        }
    }

    #[test]
    fn list_dirs_no_cap() {
        let root = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(root.path()).unwrap();
        let display = canonical.to_string_lossy().into_owned();
        for i in 0..(MAX_DIR_ENTRIES + 5) {
            std::fs::create_dir(canonical.join(format!("d{i:04}"))).unwrap();
        }
        let value = list_scoped_dirs(&display, &canonical, None).unwrap();
        assert_eq!(value["dirs"].as_array().unwrap().len(), MAX_DIR_ENTRIES + 5);
    }

    // `/` is the root of the whole machine only on Unix.
    #[cfg(unix)]
    #[test]
    fn list_dirs_host_root_allows_absolute_path_and_walks_to_root() {
        let root = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(root.path()).unwrap();
        let child = canonical.join("child");
        std::fs::create_dir(&child).unwrap();
        let host = std::path::Path::new("/");
        let value = list_scoped_dirs("/", host, Some(child.to_str().unwrap())).unwrap();
        assert_eq!(value["path"], serde_json::Value::String(child.to_string_lossy().into_owned()));
        assert_eq!(value["parent"], serde_json::Value::String(canonical.to_string_lossy().into_owned()));
        // Walking up to / yields null parent.
        let top = list_scoped_dirs("/", host, Some("/")).unwrap();
        assert_eq!(top["parent"], serde_json::Value::Null);
    }

    // `/` is the root of the whole machine only on Unix.
    #[cfg(unix)]
    #[test]
    fn list_dirs_host_rejects_file_missing_and_relative() {
        let root = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(root.path()).unwrap();
        let file = canonical.join("file.txt");
        std::fs::write(&file, b"x").unwrap();
        let host = std::path::Path::new("/");
        let err = list_scoped_dirs("/", host, Some(file.to_str().unwrap())).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let err = list_scoped_dirs("/", host, Some("/no/such/tyller-dir")).unwrap_err();
        assert_eq!(err.code, "not_found");
        // Relative path is rejected (confine-style check happens before canonicalize).
        let err = list_scoped_dirs("/", host, Some("relative/path")).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn only_a_lost_space_the_page_does_not_show_is_null() {
        let scope = AccessScope {
            device_id: "dev".into(),
            tab: String::new(),
            session_id: "sess".into(),
            document_id: "doc".into(),
            grant_epoch: 1,
            space_ids: Default::default(),
        };
        let mut doc = scoped::RemoteDocument::new(&scope);
        assert!(!names_other_space("space:b", &doc), "nothing shown yet");
        // A page that never switched: the host chose what it shows.
        doc.shown_space = Some("a".into());
        assert!(names_other_space("space:b", &doc));
        assert!(!names_other_space("space:a", &doc));
        doc.selected_space = Some("c".into());
        assert!(names_other_space("space:b", &doc));
        assert!(!names_other_space("space:c", &doc));
        assert!(!names_other_space("workspace", &doc));
        assert!(!names_other_space("workers:b", &doc));
    }

    #[test]
    fn a_tab_is_found_in_another_space_only_when_that_space_is_granted() {
        let view = |id: &str| match id {
            "a" => Ok(serde_json::json!({ "tabs": [{ "id": 1 }] })),
            "b" => Ok(serde_json::json!({ "tabs": [{ "id": 2 }] })),
            _ => Err(AccessError::not_found("No such space.")),
        };
        let both = ["a".to_string(), "b".to_string(), "gone".to_string()];
        let found = |granted: &[String], tab| {
            space_with_tab("a", granted, tab, view)
                .unwrap()
                .map(|(id, _)| id.to_string())
        };
        assert_eq!(found(&both, 1).as_deref(), Some("a"));
        assert_eq!(found(&both, 2).as_deref(), Some("b"));
        assert_eq!(found(&both[..1], 2), None);
        assert_eq!(found(&both, 9), None);
        assert!(space_with_tab("gone", &both, 2, view).is_err());
    }

    #[test]
    fn null_on_topic_error_covers_workspace_diff() {
        assert!(!null_on_topic_error("workspace-diff:3"));
        assert!(null_on_topic_error("explorer:1"));
        assert!(null_on_topic_error("git:r"));
        assert!(!null_on_topic_error("workspace"));
        assert!(!null_on_topic_error("space:x"));
    }

    #[test]
    fn ssh_space_root_allows_prefix_and_host_rules() {
        let granted = vec![
            ("h1".to_string(), "/srv/app".to_string()),
            ("h2".to_string(), "/srv/other".to_string()),
        ];
        assert!(ssh_space_root_allows("h1", "/srv/app", &granted));
        assert!(ssh_space_root_allows("h1", "/srv/app/sub", &granted));
        assert!(ssh_space_root_allows("h1", "/srv/app/", &granted));
        assert!(!ssh_space_root_allows("h1", "/srv/app2", &granted));
        assert!(!ssh_space_root_allows("h3", "/srv/app", &granted));
        assert!(!ssh_space_root_allows("h2", "/srv/app", &granted));
        assert!(!ssh_space_root_allows("h1", "/srv/app/../etc", &granted));
        assert!(!ssh_space_root_allows("h1", "srv/app", &granted));
        assert!(!ssh_space_root_allows("h1", "", &granted));
    }

    #[test]
    fn verify_local_space_root_accepts_inside_and_rejects_outside() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("file.txt");
        std::fs::write(&file, "x").unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "x").unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        assert!(verify_local_space_root(&root.to_string_lossy(), &canon).is_ok());
        assert!(verify_local_space_root(&outside.to_string_lossy(), &canon).is_err());
        assert!(verify_local_space_root("/tmp/does-not-exist-tyller", &canon).is_err());
        // regular file rejected
        let f = root.join("regular.txt");
        std::fs::write(&f, "x").unwrap();
        // file itself is not a dir but canonicalize ok; filter requires is_dir, so rejected
        assert!(verify_local_space_root(&f.to_string_lossy(), &canon).is_err());
    }

    #[test]
    fn decide_local_folder_access_cases() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        // A page names folders as the host listed them, never through an alias.
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let space_root = base.join("space");
        let inside = space_root.join("inner");
        let outside = base.join("outside");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let space_canon = std::fs::canonicalize(&space_root).unwrap();
        let inside_canon = std::fs::canonicalize(&inside).unwrap();
        let granted = vec![space_canon];

        // all-spaces device (can create): may open any real folder
        let ok = decide_local_folder_access(true, &outside.to_string_lossy(), &[]).unwrap();
        assert_eq!(ok, crate::modules::fs::to_canon(std::fs::canonicalize(&outside).unwrap()));

        // limited device: only its own space folder
        let ok = decide_local_folder_access(false, &inside.to_string_lossy(), &granted).unwrap();
        assert_eq!(ok, crate::modules::fs::to_canon(&inside_canon));
        let err = decide_local_folder_access(false, &outside.to_string_lossy(), &granted).unwrap_err();
        assert_eq!(err.code, "forbidden");

        // monitor-only / no granted roots: denied
        let err = decide_local_folder_access(false, &inside.to_string_lossy(), &[]).unwrap_err();
        assert_eq!(err.code, "forbidden");

        // .. rejected
        let dotdot = space_root.join("..").join("outside");
        assert!(decide_local_folder_access(true, &dotdot.to_string_lossy(), &[]).is_err());
        assert!(decide_local_folder_access(false, &dotdot.to_string_lossy(), &granted).is_err());

        // symlink escaping the granted root rejected
        let link_out = space_root.join("link_out");
        create_test_dir_link(&outside, &link_out).unwrap();
        let err = decide_local_folder_access(false, &link_out.to_string_lossy(), &granted).unwrap_err();
        assert_eq!(err.code, "forbidden");
    }

    #[test]
    fn verify_local_space_root_extra_cases() {
        use tempfile::tempdir;
        let dir = tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        // real folder outside permission
        let outside_dir = dir.path().join("outside_dir");
        std::fs::create_dir_all(&outside_dir).unwrap();
        assert!(verify_local_space_root(&outside_dir.to_string_lossy(), &canon).is_err());
        // root/../luar
        let escape = root.join("..").join("outside_dir");
        assert!(verify_local_space_root(&escape.to_string_lossy(), &canon).is_err());
        // symlink inside pointing out -> rejected
        let link_out = root.join("link_out");
        create_test_dir_link(&outside_dir, &link_out).unwrap();
        assert!(verify_local_space_root(&link_out.to_string_lossy(), &canon).is_err());
        // symlink inside pointing in -> saved as canonical path
        let inner = root.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let inner_canon = std::fs::canonicalize(&inner).unwrap();
        let link_in = root.join("link_in");
        create_test_dir_link(&inner, &link_in).unwrap();
        let res = verify_local_space_root(&link_in.to_string_lossy(), &canon);
        assert!(res.is_ok());
        assert_eq!(res.unwrap(), crate::modules::fs::to_canon(&inner_canon));
    }

    struct ScopedHostFixture {
        app: tauri::App<tauri::test::MockRuntime>,
        scope: AccessScope,
        root: String,
        space_a: String,
        space_b: String,
        _dir: tempfile::TempDir,
    }

    fn scoped_host_fixture(grant: crate::modules::web_remote::Grant) -> ScopedHostFixture {
        use crate::modules::pty::PtyState;
        use crate::modules::state_stream::StateStream;
        use crate::modules::web_remote::WebRemoteState;
        use crate::modules::workspace_state::{install_test_session, WorkspaceService};
        use tauri::test::{mock_builder, mock_context, noop_assets};
        use tyller_state::workspace::{
            persistence::{boot_workspace, BootOptions},
            Workspace, WorkspaceCommand, WorkspaceEnv,
        };

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let root_s = root.to_string_lossy().into_owned();
        let root_b = dir.path().join("root-b");
        std::fs::create_dir_all(&root_b).unwrap();
        let root_b = std::fs::canonicalize(&root_b).unwrap();
        let mut model = Workspace::new();
        boot_workspace(
            &mut model,
            BootOptions {
                explicit_launch_dir: Some(root_s.clone()),
                launch_dir: None,
                home: None,
                restored_home: None,
                default_env: WorkspaceEnv::Local,
                now: 1.0,
            },
        )
        .unwrap();
        let space_a = model.spaces()[0].meta.id.clone();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Other".into(),
                    root: Some(root_b.to_string_lossy().into_owned()),
                    env: WorkspaceEnv::Local,
                },
                2.0,
            )
            .unwrap();
        let space_b = model.spaces()[1].meta.id.clone();
        let service = WorkspaceService::default();
        install_test_session(&service, model, dir.path().join("ws.json"));
        let web = WebRemoteState::default();
        let devices = web.devices();
        let (device, token) = devices.add_with_grant_and_spaces(
            "browser",
            grant,
            [space_a.clone(), space_b.clone()].into(),
        );
        let epoch = devices.authenticate(&token).unwrap().grant_epoch;
        let scope = AccessScope {
            device_id: device.id,
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: epoch,
            space_ids: [space_a.clone(), space_b.clone()].into(),
        };
        let app = mock_builder()
            .manage(service)
            .manage(web)
            .manage(StateStream::default())
            .manage(PtyState::default())
            .build(mock_context(noop_assets()))
            .unwrap();
        ScopedHostFixture {
            app,
            scope,
            root: root_s,
            space_a,
            space_b,
            _dir: dir,
        }
    }

    #[tokio::test]
    async fn browser_mcp_read_save_mask_secrets_and_require_granted_local_root() {
        use crate::modules::web_remote::Grant;
        let fixture = scoped_host_fixture(Grant::ALL);
        let config = serde_json::json!({
            "mcpServers": {
                "local": {
                    "command": "node",
                    "env": {"API_KEY": "sk-real"}
                },
                "remote": {
                    "url": "https://example.test/mcp",
                    "headers": {"Authorization": "Bearer real"}
                }
            }
        });
        let mut text = serde_json::to_string_pretty(&config).unwrap();
        text.push('\n');
        std::fs::write(std::path::Path::new(&fixture.root).join(".mcp.json"), &text).unwrap();

        let view = browser_mcp_config_read(
            fixture.app.handle(),
            &fixture.scope,
            &serde_json::json!({"root": fixture.root}),
        )
        .await
        .unwrap();
        let shown = view.to_string();
        assert!(!shown.contains("sk-real"), "{shown}");
        assert!(!shown.contains("Bearer real"), "{shown}");
        assert_eq!(view["files"][0]["servers"]["local"]["env"]["API_KEY"], "********");
        assert_eq!(view["files"][0]["servers"]["remote"]["headers"]["Authorization"], "********");

        let saved = browser_mcp_config_save(
            fixture.app.handle(),
            &fixture.scope,
            &serde_json::json!({
                "root": fixture.root,
                "changes": [{
                    "agent": "claude",
                    "revision": view["files"][0]["revision"],
                    "set": view["files"][0]["servers"],
                }],
            }),
        )
        .await
        .unwrap();
        assert_eq!(saved["files"][0]["servers"]["local"]["env"]["API_KEY"], "********");
        assert_eq!(saved["files"][0]["servers"]["remote"]["headers"]["Authorization"], "********");
        let raw = std::fs::read_to_string(std::path::Path::new(&fixture.root).join(".mcp.json")).unwrap();
        assert!(raw.contains("sk-real"));
        assert!(raw.contains("Bearer real"));

        // Wrong root and ungranted Space are refused.
        let wrong = browser_mcp_config_read(
            fixture.app.handle(),
            &fixture.scope,
            &serde_json::json!({"root": "/not/a/space"}),
        )
        .await
        .unwrap_err();
        assert_eq!(wrong.code, "forbidden");
        let narrowed = AccessScope {
            space_ids: [fixture.space_b.clone()].into(),
            ..fixture.scope.clone()
        };
        let err = browser_mcp_config_read(
            fixture.app.handle(),
            &narrowed,
            &serde_json::json!({"root": fixture.root}),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "forbidden");

        // Full access needs App; App carries Type and Tabs, so an old page's
        // {app:true, input:false} is full while {app:false} is refused.
        let old_page = scoped_host_fixture(Grant { input: false, tabs: false, app: true });
        let read = browser_mcp_config_read(
            old_page.app.handle(),
            &old_page.scope,
            &serde_json::json!({"root": old_page.root}),
        )
        .await
        .unwrap();
        assert!(read.is_object(), "{read}");
        let refused = scoped_host_fixture(Grant { app: false, ..Grant::ALL });
        for cmd in ["read", "save"] {
            let args = if cmd == "read" {
                serde_json::json!({"root": refused.root})
            } else {
                serde_json::json!({
                    "root": refused.root,
                    "changes": [{
                        "agent": "claude",
                        "revision": view["files"][0]["revision"],
                        "set": view["files"][0]["servers"],
                    }],
                })
            };
            let err = if cmd == "read" {
                browser_mcp_config_read(refused.app.handle(), &refused.scope, &args)
                    .await
                    .unwrap_err()
            } else {
                browser_mcp_config_save(refused.app.handle(), &refused.scope, &args)
                    .await
                    .unwrap_err()
            };
            assert_eq!(err.code, "forbidden", "{cmd}");
        }
    }

    #[test]
    fn browser_host_commands_need_full_access_and_granted_reattach_space() {
        use crate::modules::pty::hosted_client::lock_host_test;
        use crate::modules::web_remote::Grant;
        let _serial = lock_host_test();
        let fixture = scoped_host_fixture(Grant::ALL);
        let detached = browser_host_detached(fixture.app.handle(), &fixture.scope).unwrap();
        assert!(detached.is_array(), "{detached}");
        let stopped = browser_host_stop_all_detached(
            fixture.app.handle(),
            &fixture.scope,
            &serde_json::json!({"selected": []}),
        )
        .unwrap();
        assert_eq!(stopped, serde_json::json!(0));
        // Full access reaches the host layer for stop/reattach (no fake host
        // here, so the host operation itself may fail, never with forbidden).
        if let Err(stop_err) = browser_host_stop_detached(
            fixture.app.handle(),
            &fixture.scope,
            &serde_json::json!({"id": 1, "startedMs": 1, "instance": "host"}),
        ) {
            assert_ne!(stop_err.code, "forbidden");
        }
        let args = serde_json::json!({
            "spaceId": fixture.space_a,
            "id": 1,
            "startedMs": 1,
            "instance": "host",
        });
        let parsed = browser_reattach_args(fixture.app.handle(), &fixture.scope, &args).unwrap();
        assert_eq!(parsed.0, fixture.space_a);

        let narrowed = AccessScope {
            space_ids: [fixture.space_b.clone()].into(),
            ..fixture.scope.clone()
        };
        let err = browser_reattach_args(fixture.app.handle(), &narrowed, &args).unwrap_err();
        assert_eq!(err.code, "not_found");
        let missing = browser_reattach_args(
            fixture.app.handle(),
            &fixture.scope,
            &serde_json::json!({"id": 1, "startedMs": 1, "instance": "host"}),
        )
        .unwrap_err();
        assert_eq!(missing.code, "invalid_request");

        let old_page = scoped_host_fixture(Grant { input: false, tabs: false, app: true });
        let detached = browser_host_detached(old_page.app.handle(), &old_page.scope).unwrap();
        assert!(detached.is_array(), "{detached}");
        let refused = scoped_host_fixture(Grant { app: false, ..Grant::ALL });
        assert_eq!(
            browser_host_detached(refused.app.handle(), &refused.scope)
                .unwrap_err()
                .code,
            "forbidden"
        );
        assert_eq!(
            browser_host_stop_detached(
                refused.app.handle(),
                &refused.scope,
                &serde_json::json!({"id": 1, "startedMs": 1, "instance": "host"}),
            )
            .unwrap_err()
            .code,
            "forbidden"
        );
        assert_eq!(
            browser_host_stop_all_detached(
                refused.app.handle(),
                &refused.scope,
                &serde_json::json!({"selected": []}),
            )
            .unwrap_err()
            .code,
            "forbidden"
        );
        assert_eq!(
            browser_reattach_args(
                refused.app.handle(),
                &refused.scope,
                &serde_json::json!({
                    "spaceId": refused.space_a,
                    "id": 1,
                    "startedMs": 1,
                    "instance": "host",
                }),
            )
            .unwrap_err()
            .code,
            "forbidden"
        );
    }

    #[test]
    fn reattach_selects_space_and_tab_only_for_calling_page_documents() {
        let scope = AccessScope {
            session_id: "s1".into(),
            device_id: "d1".into(),
            document_id: "doc1".into(),
            grant_epoch: 1,
            tab: "tab1".into(),
            space_ids: ["sp-1".to_string()].into_iter().collect(),
        };
        let other_scope = AccessScope { document_id: "doc2".into(), ..scope.clone() };
        let mut docs = std::collections::HashMap::new();
        let mut owner = scoped::RemoteDocument::new(&scope);
        owner.rev = 40;
        owner.needs_snapshot = false;
        owner.selected_space = Some("sp-old".into());
        let mut other = scoped::RemoteDocument::new(&other_scope);
        other.rev = 10;
        other.needs_snapshot = false;
        other.selected_space = Some("sp-other".into());
        docs.insert("owner".to_string(), owner);
        docs.insert("other".to_string(), other);

        select_docs_for_scope(&mut docs, &scope, "sp-2", 77).unwrap();
        assert_eq!(docs["owner"].selected_space.as_deref(), Some("sp-2"));
        assert_eq!(docs["owner"].focused_tab, Some(77));
        assert!(docs["owner"].needs_snapshot);
        assert_eq!(docs["owner"].rev, 41);
        assert_eq!(docs["other"].selected_space.as_deref(), Some("sp-other"));
        assert_eq!(docs["other"].focused_tab, None);
        assert!(!docs["other"].needs_snapshot);
        assert_eq!(docs["other"].rev, 10);

        let missing = AccessScope { document_id: "doc3".into(), ..scope };
        assert!(select_docs_for_scope(&mut docs, &missing, "sp-2", 1).is_err());
    }
}

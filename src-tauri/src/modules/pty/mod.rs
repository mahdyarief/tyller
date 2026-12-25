pub(crate) mod agent_detect;
mod da_filter;
mod foreground;
mod gate;
mod host_install;
mod hosted;
pub(crate) mod hosted_client;
pub(crate) mod hosted_ids;
mod hosted_session;
mod hosted_unsupported;
mod hub;
mod native;
mod native_input;
#[cfg(feature = "native-vt")]
pub(crate) use native::stop_clipboard_writes;
mod output;
pub(crate) mod paste_image;
mod presentation;
mod protocol;
pub(crate) mod queue;
mod reconcile;
pub(crate) mod reconcile_app;
#[cfg(test)]
mod remote;
pub(crate) mod session;
pub(crate) mod shell_init;
pub(crate) mod terminal_colors;
mod type_brief;
#[cfg(unix)]
mod unix_reader;
mod view;
mod wake;
mod wire;
pub(crate) mod worker;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;

use portable_pty::PtySize;
use tauri::Manager;
use tokio::sync::watch;

use crate::modules::control::ControlState;
use crate::modules::workspace::{user_spawn_cwd_or_home, WorkspaceEnv, WorkspaceRegistry};
use hub::{Command, Hub};
pub use presentation::PresentationClass;
pub use protocol::stream_protocol;
pub(crate) use protocol::relay_dispatch;
use session::Session;
use terminal_colors::TerminalColors;

/// Largest `pty_set_presentation` batch accepted; a window never has more
/// terminals than this, so anything larger is a malformed request.
const MAX_PRESENTATION_BATCH: usize = 4096;

/// A live terminal resolved from a frontend pane id.
#[derive(Clone)]
pub struct PaneTarget {
    pub pty_id: u32,
    pub owner: Arc<str>,
    pub link: Arc<agent_detect::AgentLink>,
}

pub struct PtyState {
    sessions: RwLock<HashMap<u32, Arc<Session>>>,
    pending_opens: Mutex<HashMap<u32, PendingOpen>>,
    // Starts at 1 so freshly-handed-out ids are never 0, which the frontend
    // sometimes treats as "unset". Increments monotonically; never reused.
    next_id: AtomicU32,
    hub: Hub,
    /// Resolved from the app's config on the first `tyller-pty` request.
    origins: OnceLock<gate::AllowedOrigins>,
    /// Per-document views over shared upstream targets (Wave 1 core).
    views: view::ViewRegistry,
    /// Trusted pane -> target owner records for reconcile/stop.
    reconcile: reconcile::ReconcileState,
    invalidation: watch::Sender<u64>,
    _invalidation_keepalive: watch::Receiver<u64>,
    /// Verified hosted endpoints with their listings. Empty by default
    /// (fail-closed): a persisted hosted pane only reattaches when an
    /// endpoint here reattaches it via `hosted::reattach_verified`.
    hosted_endpoints: RwLock<Vec<(hosted::VerifiedEndpoint, Vec<hosted::PtyInfo>)>>,
    /// The theme last pushed for any terminal, for one opened or joined before
    /// a view tells its own.
    last_colors: Mutex<Option<TerminalColors>>,
}

struct PendingOpen {
    owner: Arc<str>,
}

impl Default for PtyState {
    fn default() -> Self {
        let (invalidation, keepalive) = watch::channel(0u64);
        Self {
            sessions: RwLock::new(HashMap::new()),
            pending_opens: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            hub: Hub::new(),
            origins: OnceLock::new(),
            views: view::ViewRegistry::new(),
            reconcile: reconcile::ReconcileState::new(),
            invalidation,
            _invalidation_keepalive: keepalive,
            hosted_endpoints: RwLock::new(Vec::new()),
            last_colors: Mutex::default(),
        }
    }
}

impl PtyState {
    pub(crate) fn record_workspace_target(&self, target: reconcile::Target) -> Result<(), String> {
        self.reconcile.record_target(reconcile::OwnerRecord { target, generation: 0, exited: false })
            .map_err(|error| error.message)
    }

    pub(crate) fn forget_hosted_attachment(&self, id: u32, target: &reconcile::Target) {
        self.reconcile.remove_target(&target.pane, target);
        if self.sessions.read().unwrap().get(&id).is_some_and(|session| session.hosted) {
            drop(self.take(id));
        }
    }

    pub(crate) fn discard_hosted_session(&self, id: u32) {
        if self.sessions.read().unwrap().get(&id).is_some_and(|session| session.hosted) {
            drop(self.take(id));
        }
    }

    pub(crate) fn subscribe_invalidation(&self) -> watch::Receiver<u64> {
        self.invalidation.subscribe()
    }

    pub(crate) fn notify_invalidated(&self) {
        self.invalidation.send_modify(|version| *version += 1);
    }

    /// A `'static` waker for code that outlives this state borrow.
    pub(crate) fn wake_handle(&self) -> impl Fn() + Send + Sync + 'static {
        let invalidation = self.invalidation.clone();
        move || invalidation.send_modify(|version| *version += 1)
    }

    /// Removes a session from the registry and from the hub's delivery set.
    pub(super) fn take(&self, id: u32) -> Option<Arc<Session>> {
        let session = self.sessions.write().unwrap().remove(&id);
        if session.is_some() {
            self.hub.submit(Command::Unregister { id });
            self.notify_invalidated();
        }
        session
    }

    fn begin_open(
        &self,
        id: u32,
        owner: Arc<str>,
        is_live: impl FnOnce() -> bool,
    ) -> Result<(), String> {
        let mut pending = self.pending_opens.lock().unwrap();
        if !is_live() {
            return Err("PTY owner is unavailable".into());
        }
        if pending.contains_key(&id) || self.sessions.read().unwrap().contains_key(&id) {
            return Err("PTY is already being attached or is already open".into());
        }
        pending.insert(id, PendingOpen { owner });
        Ok(())
    }

    /// Moves a reserved open to the id the terminal host minted.
    fn rekey_open(&self, from: u32, to: u32) -> Result<(), String> {
        let mut pending = self.pending_opens.lock().unwrap();
        let open = pending
            .remove(&from)
            .ok_or("PTY owner was destroyed during open")?;
        pending.insert(to, open);
        Ok(())
    }

    fn cancel_open(&self, id: u32) {
        self.pending_opens.lock().unwrap().remove(&id);
    }

    fn finish_open(
        &self,
        id: u32,
        session: &Arc<Session>,
        publish: impl FnOnce(),
    ) -> Result<(), String> {
        let mut pending = self.pending_opens.lock().unwrap();
        if pending.remove(&id).is_none() {
            return Err("PTY owner was destroyed during open".into());
        }
        let mut sessions = self.sessions.write().unwrap();
        publish();
        sessions.insert(id, session.clone());
        drop(sessions);
        self.notify_invalidated();
        Ok(())
    }

    fn latest_pane<'a>(
        sessions: &'a HashMap<u32, Arc<Session>>,
        pane_id: u32,
        owner: Option<&str>,
    ) -> Option<(u32, &'a Arc<Session>)> {
        sessions
            .iter()
            .filter(|(_, session)| {
                session.pane_id == Some(pane_id)
                    && owner.is_none_or(|owner| session.owner.as_ref() == owner)
                    && !session.finished.load(Ordering::Acquire)
            })
            .max_by_key(|(id, _)| **id)
            .map(|(id, session)| (*id, session))
    }

    /// Freebuff runs in this terminal, so nothing may be typed into it.
    pub(crate) fn runs_freebuff(&self, id: u32) -> bool {
        let session = self.sessions.read().unwrap().get(&id).cloned();
        session.is_some_and(|session| session.runs_freebuff())
    }

    /// Validates the live terminal generation against the newest terminal in
    /// the same window and pane. Pane ids are local to their windows.
    pub fn pane_target(&self, pane_id: u32, expected_pty: Option<u32>) -> Option<PaneTarget> {
        let sessions = self.sessions.read().unwrap();
        let owner = match expected_pty {
            Some(id) => Some(sessions.get(&id)?.owner.as_ref()),
            None => None,
        };
        let (id, session) = Self::latest_pane(&sessions, pane_id, owner)?;
        expected_pty
            .is_none_or(|expected| id == expected)
            .then(|| PaneTarget {
                pty_id: id,
                owner: session.owner.clone(),
                link: session.link.clone(),
            })
    }

    /// Stops every live session owned by `owner` for exactly this leaf.
    pub(crate) fn stop_leaf(&self, owner: &str, pane_id: u32) {
        let ids: Vec<u32> = self
            .sessions
            .read()
            .unwrap()
            .iter()
            .filter(|(_, session)| {
                session.owner.as_ref() == owner && session.pane_id == Some(pane_id)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(session) = self.take(id) {
                reap(id, session, "remote-close");
            }
        }
        self.notify_invalidated();
    }

    /// A close plan uses the newest live session for a leaf, just as the terminal view does.
    pub(crate) fn pane_has_process(&self, owner: &str, pane_id: u32) -> bool {
        let session = Self::latest_pane(&self.sessions.read().unwrap(), pane_id, Some(owner))
            .map(|(_, session)| session.clone());
        session.is_some_and(|session| session.has_process())
    }

    /// The host already records this pane's folder from its output, so a page
    /// that parses the same output later has nothing to add.
    pub(crate) fn records_cwd(&self, pane_id: u32) -> bool {
        Self::latest_pane(&self.sessions.read().unwrap(), pane_id, None)
            .is_some_and(|(_, session)| session.cwd.lock().unwrap().is_some())
    }

    /// The window's page navigated away (reload, HMR): its stream token dies
    /// and its views are revoked, but its host processes stay alive,
    /// owned and drained. A fresh page re-attaches through reconcile.
    /// (Integrator has removed the startup `pty_close_all` call.)
    pub fn reset_webview(&self, label: &str) {
        self.hub.submit(Command::ResetWebview {
            label: Arc::from(label),
        });
        self.views
            .revoke_document(&hosted_unsupported::UnsupportedHosted::default(), label);
        self.pending_opens
            .lock()
            .unwrap()
            .retain(|_, open| open.owner.as_ref() != label);
    }

    /// The webview is gone: revoke its views and pending opens only.
    /// Process owners stay alive independently of view maps; killing a
    /// shell is an explicit stop (`pty_stop`), never a side effect here.
    pub fn destroy_webview(&self, label: &str) {
        {
            let mut pending = self.pending_opens.lock().unwrap();
            pending.retain(|_, open| open.owner.as_ref() != label);
        }
        self.hub.submit(Command::RemoveWebview {
            label: Arc::from(label),
        });
        self.views
            .revoke_document(&hosted_unsupported::UnsupportedHosted::default(), label);
    }

    /// Native window occlusion or system sleep: every terminal of the window
    /// drops to the occluded cadence without a frontend round trip.
    // -- reconcile_app adapters (owned file, exclusive paths) ----------
    pub(crate) fn session_handle(&self, id: u32) -> Option<Arc<session::Session>> { self.sessions.read().unwrap().get(&id).cloned().filter(|s| !s.is_finished()) }
    pub(crate) fn pty_ids(&self) -> Vec<u32> { self.sessions.read().unwrap().keys().copied().collect() }
    pub(crate) fn reconcile_flight(&self, stamp: &reconcile::Stamp) -> bool {
        self.reconcile.flight_key("local", stamp)
    }
    pub(crate) fn sessions_snapshot(&self) -> Vec<(u32, Option<u32>, bool)> {
        self.sessions
            .read()
            .unwrap()
            .iter()
            .map(|(id, s)| {
                (
                    *id,
                    s.pane_id,
                    s.finished.load(std::sync::atomic::Ordering::Acquire),
                )
            })
            .collect()
    }
    pub(crate) fn host_generations(&self) -> Vec<(String, u64)> {
        // Hosted generations are tracked per endpoint in reconcile registry;
        // local-only builds report none. Verified hosted inventory is queried
        // in reconcile_app via HostedClient::inventory when an endpoint is configured.
        Vec::new()
    }
    /// Register a verified hosted endpoint + listing for reconcile.
    /// `reconcile_app` reattaches ONLY via `hosted::reattach_verified`.
    pub(crate) fn set_hosted_endpoints(
        &self,
        endpoints: Vec<(hosted::VerifiedEndpoint, Vec<hosted::PtyInfo>)>,
    ) {
        *self.hosted_endpoints.write().unwrap() = endpoints;
    }
    pub(crate) fn hosted_endpoints(&self) -> Vec<(hosted::VerifiedEndpoint, Vec<hosted::PtyInfo>)> {
        self.hosted_endpoints.read().unwrap().clone()
    }
    /// Discover a hosted endpoint from operator config
    /// (`TYLLER_HOSTED_SOCKET`, optional `TYLLER_HOSTED_PROFILE` /
    /// `TYLLER_HOSTED_GENERATION`), verify its instance against the
    /// sibling `control.json`, and register its listing so
    /// `reconcile_app` can call `hosted::reattach_verified`. Fail-closed:
    /// no config or any verification error leaves the list empty.
    pub(crate) fn discover_hosted_endpoints(&self) {
        let Ok(socket) = std::env::var("TYLLER_HOSTED_SOCKET") else {
            return;
        };
        if socket.trim().is_empty() {
            return;
        }
        let profile = std::env::var("TYLLER_HOSTED_PROFILE")
            .unwrap_or_else(|_| "hosted".to_string());
        let generation: u64 = std::env::var("TYLLER_HOSTED_GENERATION")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|g| *g > 0)
            .unwrap_or(1);
        let instance = match hosted::control_instance_at(std::path::Path::new(&socket)) {
            Ok(instance) => instance,
            Err(e) => {
                log::warn!("hosted endpoint discovery failed closed: {e}");
                return;
            }
        };
        let endpoint = hosted::VerifiedEndpoint {
            profile,
            socket_path: socket,
            instance,
            generation,
        };
        match hosted::HostedTransport::connect(endpoint.clone()) {
            Ok(transport) => match transport.list() {
                Ok(wire) => {
                    let listing: Vec<hosted::PtyInfo> =
                        wire.iter().map(hosted::PtyInfo::from_wire).collect();
                    self.set_hosted_endpoints(vec![(endpoint, listing)]);
                }
                Err(e) => log::warn!("hosted endpoint listing failed closed: {e}"),
            },
            Err(e) => log::warn!("hosted endpoint connect failed closed: {e}"),
        }
    }
    pub(crate) fn move_pane(&self, from: &str, target: &reconcile::Target) {
        self.reconcile.move_pane(from, target);
    }

    pub(crate) fn owner_panes(&self) -> Vec<reconcile::PaneKey> {
        self.reconcile.owner_panes()
    }
    pub(crate) fn owner_target(&self, pane: &reconcile::PaneKey) -> Option<reconcile::Target> {
        self.reconcile.owner(pane).map(|o| o.target)
    }
    pub(crate) fn reconcile_classify(
        &self,
        panes: &[reconcile::PaneProjection],
        live: &std::collections::HashMap<reconcile::HostId, Vec<reconcile::LiveShell>>,
        gens: &std::collections::HashMap<reconcile::HostId, u64>,
    ) -> Vec<reconcile::PaneProjection> {
        self.reconcile.classify(panes, live, gens)
    }
    pub(crate) fn recheck(
        &self,
        a: &reconcile::Stamp,
        b: &reconcile::Stamp,
        panes: &[reconcile::PaneProjection],
    ) -> Result<(), reconcile::LifecycleError> {
        self.reconcile.recheck(a, b, panes)
    }
    pub(crate) fn current_projections(&self) -> Vec<reconcile::PaneProjection> {
        // Filtered to live sessions only; exited owners are disconnected.
        self.reconcile
            .owner_panes()
            .into_iter()
            .map(|pane| {
                let live = self.reconcile.owner(&pane).is_some_and(|o| {
                    !o.exited && self.sessions.read().unwrap().contains_key(&o.target.pty_id)
                });
                let target = self.reconcile.owner(&pane).map(|o| o.target);
                reconcile::PaneProjection {
                    pane,
                    tab_id: 0,
                    leaf_id: 0,
                    target,
                    status: if live {
                        reconcile::PaneStatus::Available
                    } else {
                        reconcile::PaneStatus::Disconnected
                    },
                }
            })
            .collect()
    }
    pub fn set_window_hidden(&self, label: &str, hidden: bool) {
        self.hub.submit(Command::WindowHidden {
            label: Arc::from(label),
            hidden,
        });
    }
}

fn check_presentation_batch(ids: &[u32]) -> Result<(), String> {
    if ids.len() > MAX_PRESENTATION_BATCH {
        return Err(format!(
            "pty_set_presentation: at most {MAX_PRESENTATION_BATCH} ids per call"
        ));
    }
    Ok(())
}

/// Closes output, kills the child and drops the session off the caller's
/// thread (`ClosePseudoConsole` can block until conhost drains).
fn reap(id: u32, session: Arc<Session>, reason: &str) {
    session.close_output();
    session.close_agent();
    if let Err(e) = session.killer.lock().unwrap().kill() {
        // Non-fatal: the child may already have exited on its own (e.g. the
        // user ran `exit`). Log so this isn't invisible during debugging.
        log::debug!("pty {reason}: kill id={id} returned {e}");
    }
    thread::Builder::new()
        .name(format!("tyller-pty-drop-{id}"))
        .spawn(move || {
            let t0 = std::time::Instant::now();
            session::drop_session(session);
            log::info!(
                "pty session id={id} dropped in {}ms",
                t0.elapsed().as_millis()
            );
        })
        .expect("spawn pty drop thread");
}

#[derive(Clone, Debug, serde::Deserialize, specta::Type)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum PtyOpenPresentation {
    Class(PresentationClass),
    Options {
        class: PresentationClass,
        native_vt: bool,
    },
}

/// Legacy callers pass the leaf alone. The workspace-aware shell also supplies its tab.
#[derive(serde::Deserialize, specta::Type)]
#[serde(untagged)]
pub enum PtyPane {
    Leaf(u32),
    InTab {
        #[serde(rename = "leafId")]
        leaf_id: u32,
        #[serde(rename = "tabId")]
        tab_id: u32,
    },
}

#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn pty_open(
    webview: tauri::Webview,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    workspace: Option<WorkspaceEnv>,
    blocks: Option<bool>,
    shell: Option<String>,
    pane_id: Option<PtyPane>,
    presentation: Option<PtyOpenPresentation>,
    colors: Option<TerminalColors>,
) -> Result<u32, String> {
    let (pane_id, tab_id) = match pane_id {
        Some(PtyPane::Leaf(leaf_id)) => (Some(leaf_id), None),
        Some(PtyPane::InTab { leaf_id, tab_id }) => (Some(leaf_id), Some(tab_id)),
        None => (None, None),
    };
    let workspace = WorkspaceEnv::from_option(workspace);
    let colors = colors.filter(|_| shows_terminals(webview.label()));
    // An SSH workspace must never produce a local child process. Remote
    // shells use only the selected live registry lease, without local credentials.
    let blocks = blocks.unwrap_or(false);
    let state = webview
        .try_state::<PtyState>()
        .ok_or("PTY state is unavailable")?;
    let control = webview
        .try_state::<ControlState>()
        .ok_or("control state is unavailable")?;
    let app = webview.app_handle().clone();
    // A Windows helper cannot execute inside WSL without explicit path and
    // network translation. Do not inject credentials for a broken command.
    let control_env = if workspace.is_wsl() || workspace.is_ssh() {
        None
    } else {
        pane_id.and_then(|pane_id| control.shell_env(pane_id))
    };
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let credential = control_env.clone();
    let pending_credential = credential.as_ref().map(|env| control.pending_shell(env));
    let control_app = app.clone();
    // A workspace process survives the window viewing it.
    let owner: Arc<str> = Arc::from(if tab_id.is_some() && webview.label().starts_with("space-") {
        "main"
    } else {
        webview.label()
    });
    let begin = || {
        state.begin_open(id, owner.clone(), || {
            app.get_webview_window(&owner).is_some()
        })
    };
    let is_private = if let Some((tab, leaf)) = tab_id.zip(pane_id) {
        if owner.as_ref() != "main" {
            return Err("workspace terminals belong to the main window".into());
        }
        crate::modules::workspace_state::with_terminal_leaf(&app, webview.label(), tab, leaf, &workspace, |private| {
            begin()?;
            Ok(private)
        })?
    } else {
        begin()?;
        false
    };
    let hub = state.hub.clone();
    let (class, native_vt) = match presentation {
        Some(PtyOpenPresentation::Options { class, native_vt }) => (class, native_vt),
        Some(PtyOpenPresentation::Class(class)) => (class, false),
        None => (PresentationClass::default(), false),
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        if let WorkspaceEnv::Ssh {host} = &workspace {
            let dir=cwd.as_deref().ok_or("SSH workspace directory required")?;
            if !app.state::<WorkspaceRegistry>().covers(&workspace,dir){return Err("SSH directory outside workspace".into())}
            let state=app.state::<PtyState>();
            return hosted_client::open_remote(&state,id,host,hosted_client::Open{
                app:app.clone(),owner,class,cols,rows,cwd,blocks,shell,control:None,colors,pane_id,tab_id,native_vt,
            });
        }
        // Authorizing the directory canonicalizes it, which touches the disk
        // (a network volume, or wsl.exe for a WSL workspace): never on a worker.
        let cwd = user_spawn_cwd_or_home(
            &app.state::<WorkspaceRegistry>(),
            cwd.as_deref(),
            &workspace,
        );
        // Every local shell opens in the terminal host first, so it
        // survives the app (React parity); in-process is the fallback.
        // Off by default: hosted terminals are opt-in (`terminalHost`).
        // Private terminal sessions must never enter host inventory, where
        // Settings could otherwise expose them after their pane disappears.
        if workspace.is_local() && hosted_client::enabled() && !is_private {
            let state = app.state::<PtyState>();
            match hosted_client::open(
                &state,
                id,
                hosted_client::Open {
                    app: app.clone(),
                    owner: owner.clone(),
                    class,
                    cols,
                    rows,
                    cwd: cwd.clone(),
                    blocks,
                    shell: shell.clone(),
                    control: control_env.clone(),
                    colors,
                    pane_id,
                    tab_id,
                    native_vt,
                },
            ) {
                Ok(hosted) => return Ok(hosted),
                Err(error) if error.starts_with(session::NATIVE_INIT_FAILURE) => {
                    return Err(error)
                }
                Err(error) => hosted_client::note_once(&error),
            }
        }
        session::spawn(
            id,
            app,
            owner,
            hub,
            class,
            cols,
            rows,
            cwd,
            workspace,
            blocks,
            shell,
            control_env,
            colors,
            pane_id,
            tab_id,
            native_vt,
        )
        .map(|_| id)
    })
    .await;
    state.cancel_open(id);
    let id = result
        .map_err(|e| {
            log::error!("pty_open join failed: {e}");
            e.to_string()
        })?
        .inspect_err(|error| {
            // The webview reports this expected fallback once per pane.
            if !error.starts_with(session::NATIVE_INIT_FAILURE) {
                log::error!("pty_open failed: {error}");
            }
        })?;
    state.cancel_open(id);
    if let Some(env) = credential {
        control.activate_shell(
            &env,
            id,
            &crate::modules::agent_events::TauriAgentHost(&control_app),
        );
    }
    drop(pending_credential);
    log::info!("pty opened id={id} cols={cols} rows={rows}");
    Ok(id)
}

/// Types into a shell this process opened (the agent launch from /app/).
pub(crate) async fn write_session(state: &PtyState, id: u32, bytes: Vec<u8>) -> Result<(), String> {
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "no session".to_string())?;
    session.write(bytes).await
}

// Input is the latency-critical path: raw body + id header skips JSON
// serialization of every keystroke on both sides of the IPC boundary.
#[tauri::command]
pub async fn pty_write(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let id: u32 = request
        .headers()
        .get("x-pty-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "pty_write: missing x-pty-id header".to_string())?;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("pty_write: expected raw body".to_string());
    };
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| {
            log::warn!("pty_write: unknown id={id}");
            "no session".to_string()
        })?;
    if !can_present(&state, &session, webview.label(), id) {
        return Err("session belongs to another document".into());
    }
    if state.views.view_count(id) > 0 && !state.views.has_view(webview.label(), id) {
        return Err("detached view cannot send input".into());
    }
    // One ordered queue per session feeds a dedicated writer thread: no task
    // spawn or lock per keystroke, and the result is the real pipe write's.
    session.write(bytes.clone()).await.map_err(|e| {
        log::debug!("pty_write id={id} failed: {e}");
        e
    })
}

#[tauri::command]
#[specta::specta]
pub async fn pty_resize(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    cols: u16,
    rows: u16,
    pixel_width: Option<u16>,
    pixel_height: Option<u16>,
) -> Result<(), String> {
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "no session".to_string())?;
    if !can_present(&state, &session, webview.label(), id) {
        return Err("session belongs to another document".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        session
            .resize(PtySize {
                rows,
                cols,
                pixel_width: pixel_width.unwrap_or(0),
                pixel_height: pixel_height.unwrap_or(0),
            })
            .map_err(|e| {
                log::warn!("pty_resize id={id} failed: {e}");
                e
            })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Pushes the terminal's theme so colour queries (`OSC 4/10/11/12`,
/// `CSI ? 996 n`) are answered by the reader without a webview round trip.
#[tauri::command]
#[specta::specta]
pub async fn pty_set_colors(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    colors: TerminalColors,
) -> Result<(), String> {
    if !shows_terminals(webview.label()) {
        return Ok(());
    }
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "no session".to_string())?;
    let headless = crate::modules::web_remote::is_headless();
    if !takes_colors(webview.label(), headless, session.colors_now().is_some()) {
        return Ok(());
    }
    if shows_terminals(webview.label()) && (headless || !webview.label().starts_with("remote-")) {
        *state.last_colors.lock().unwrap() = Some(colors);
    }
    tauri::async_runtime::spawn_blocking(move || session.set_colors(colors))
        .await
        .map_err(|error| error.to_string())?
}

/// Nobody sees the windows of a headless host, and their theme (light, without
/// a desktop to follow) is not the one its browsers draw with.
fn shows_terminals(label: &str) -> bool {
    label.starts_with("remote-") || !crate::modules::web_remote::is_headless()
}

// a browser's theme must not repaint what the desktop shows
fn takes_colors(label: &str, headless: bool, known: bool) -> bool {
    if label.starts_with("remote-") {
        headless || !known
    } else {
        !headless
    }
}

fn can_present(state: &PtyState, session: &Session, label: &str, id: u32) -> bool {
    session.owner.as_ref() == label || (session.owner.as_ref() == "main"
        && label.starts_with("space-") && state.views.has_view(label, id))
}

fn route_view(webview: &tauri::Webview, state: &PtyState, target: &reconcile::Target)
    -> Result<(), reconcile::LifecycleError>
{
    let app = webview.app_handle();
    app.state::<crate::modules::workspace_state::WorkspaceService>()
        .with_space_window(&target.pane.space_id.0, webview.label(), || {
            state.hub.submit(Command::MoveView { id: target.pty_id, label: Arc::from(webview.label()) });
            crate::modules::agent_state::move_terminal(app, target.pty_id, webview.label());
        })
}

#[cfg(feature = "native-vt")]
fn owned_session(state: &PtyState, owner: &str, id: u32) -> Result<Arc<Session>, String> {
    state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .filter(|session| can_present(state, session, owner, id))
        .cloned()
        .ok_or_else(|| "no session".to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn pty_native_tick(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    ids: Vec<u32>,
    refresh: Vec<u32>,
) -> Result<(), String> {
    check_presentation_batch(&ids)?;
    check_presentation_batch(&refresh)?;
    #[cfg(feature = "native-vt")]
    {
        let mut requested = std::collections::BTreeMap::new();
        requested.extend(ids.into_iter().map(|id| (id, false)));
        requested.extend(refresh.into_iter().map(|id| (id, true)));
        let targets: Vec<_> = {
            let sessions = state.sessions.read().unwrap();
            requested
                .into_iter()
                .filter_map(|(id, refresh)| {
                    let session = sessions
                        .get(&id)
                        .filter(|session| can_present(&state, session, webview.label(), id))?;
                    Some((session.clone(), refresh))
                })
                .collect()
        };
        tauri::async_runtime::spawn_blocking(move || {
            for (session, refresh) in targets {
                session.native_tick(refresh);
            }
        })
        .await
        .map_err(|error| error.to_string())
    }
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (webview, state);
        Err("Native terminal support is unavailable in this build".into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn pty_native_intent(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    intent: native::NativeIntent,
) -> Result<Option<String>, String> {
    #[cfg(feature = "native-vt")]
    {
        let session = owned_session(&state, webview.label(), id)?;
        tauri::async_runtime::spawn_blocking(move || session.native_intent(intent))
            .await
            .map_err(|error| error.to_string())?
    }
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (webview, state, id, intent);
        Err("Native terminal support is unavailable in this build".into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn pty_native_input(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    input: native_input::NativeInput,
) -> Result<(), String> {
    #[cfg(feature = "native-vt")]
    {
        owned_session(&state, webview.label(), id)?
            .write_native(input)
            .await
    }
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (webview, state, id, input);
        Err("Native terminal support is unavailable in this build".into())
    }
}

#[tauri::command]
#[specta::specta]
pub fn pty_close(state: tauri::State<PtyState>, id: u32) -> Result<(), String> {
    // No destructive capability on this path any more (Wave 1 contract):
    // a numeric close from a document must never reap a process that
    // another view survives on. Detach the caller's views only; stopping
    // a shell is `pty_stop` with an exact validated attachment.
    let _ = &state;
    log::debug!("pty_close ignored (non-destructive) id={id}");
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn pty_has_foreground_process(state: tauri::State<PtyState>, id: u32) -> Result<bool, String> {
    let sessions = state.sessions.read().unwrap();
    let session = sessions.get(&id).ok_or_else(|| {
        log::warn!("pty_has_foreground_process: unknown session id={id}");
        "no session".to_string()
    })?;
    let shell_pid = session.shell_pid;
    if shell_pid == 0 {
        return Ok(false);
    }
    Ok(foreground::shell_has_children(shell_pid))
}

// Foreground-only check for the renderer hibernation path: true while a job
// owns the tty (tcgetpgrp != shell pgid). Stricter and cheaper than
// pty_has_foreground_process, which counts background children too.
#[tauri::command]
#[specta::specta]
pub fn pty_has_foreground_job(state: tauri::State<PtyState>, id: u32) -> Result<bool, String> {
    let sessions = state.sessions.read().unwrap();
    let session = sessions.get(&id).ok_or_else(|| {
        log::warn!("pty_has_foreground_job: unknown session id={id}");
        "no session".to_string()
    })?;
    Ok(session.has_foreground_job())
}

// A fresh webview load orphans the previous frontend's sessions in this still
// running process; reap them on boot before any new tab spawns.
#[tauri::command]
#[specta::specta]
pub fn pty_close_all(state: tauri::State<PtyState>) -> Result<usize, String> {
    // Wave 1: no blanket close-all. Processes survive reloads and are
    // re-attached by reconcile; only an explicit, validated `pty_stop`
    // kills. Kept registered so the integrator can unregister it safely.
    let _ = &state;
    Ok(0)
}

/// Opens (or reopens) this webview's output stream and returns the secret
/// that authorizes its `tyller-pty` requests. Only the page's own frame can
/// invoke commands, so other frames and origins cannot read terminal output
/// even though the custom protocol is reachable from any frame. Reopening
/// supersedes the previous stream and detaches its terminals.
#[tauri::command]
#[specta::specta]
pub async fn pty_stream_open(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
) -> Result<String, String> {
    let (reply, token) = tokio::sync::oneshot::channel();
    state.hub.submit(Command::OpenStream {
        label: Arc::from(webview.label()),
        reply: Box::new(move |token| {
            let _ = reply.send(token);
        }),
    });
    let token = token
        .await
        .map_err(|_| "PTY stream is unavailable".to_string())?
        .map_err(|reason| {
            log::error!("pty_stream_open refused: {reason}");
            reason.to_string()
        })?;
    Ok(format!("{token:016x}"))
}

/// Reports which presentation class terminals are in. Called only when a
/// class changes; unknown ids are ignored (the terminal may have just closed).
///
/// This stays `async`, off the main thread, but async commands run on a
/// multi-threaded runtime and two reports can be applied in either order.
/// `seq` is the page's counter of reports (it only grows): a terminal ignores
/// any report not newer than the last one that named it, so the final class
/// is always the latest one sent. Making the command synchronous would order
/// arrivals only if the webview delivered separate requests in order, and
/// would put every report on the main thread for nothing.
#[tauri::command]
#[specta::specta]
pub async fn pty_set_presentation(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    ids: Vec<u32>,
    class: PresentationClass,
    seq: u64,
) -> Result<(), String> {
    check_presentation_batch(&ids)?;
    state.hub.submit(Command::SetPresentation {
        label: Arc::from(webview.label()),
        ids,
        class,
        seq,
    });
    Ok(())
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PtyDiagnostics {
    host_pid: u32,
    host_rss_bytes: Option<u64>,
    hub: hub::HubDiagnostics,
    sessions: Vec<PtySessionDiagnostics>,
}

#[derive(serde::Serialize, specta::Type)]
struct PtySessionDiagnostics {
    id: u32,
    #[serde(flatten)]
    output: session::OutputDiagnostics,
}

#[tauri::command]
#[specta::specta]
pub fn pty_diagnostics(state: tauri::State<PtyState>) -> PtyDiagnostics {
    let host_pid = std::process::id();
    let sessions = state
        .sessions
        .read()
        .unwrap()
        .iter()
        .map(|(id, session)| PtySessionDiagnostics {
            id: *id,
            output: session.diagnostics(),
        })
        .collect();
    PtyDiagnostics {
        host_pid,
        host_rss_bytes: crate::modules::proc::rss::rss_bytes(host_pid),
        hub: state.hub.diagnostics(),
        sessions,
    }
}

#[tauri::command]
#[specta::specta]
pub fn pty_session_shell(
    state: tauri::State<PtyState>,
    webview: tauri::Webview,
    id: u32,
) -> Result<String, String> {
    let sessions = state.sessions.read().unwrap();
    let session = sessions.get(&id).ok_or("no session")?;
    if !can_present(&state, session, webview.label(), id) {
        return Err("session belongs to another webview".into());
    }
    Ok(session.shell_program.clone())
}

#[tauri::command]
#[specta::specta]
pub fn pty_shell_name() -> String {
    shell_init::detect_shell_name()
}

#[tauri::command]
#[specta::specta]
pub fn pty_list_shells() -> Vec<shell_init::ShellInfo> {
    shell_init::list_shells()
}

#[cfg(all(test, unix))]
#[path = "tests/pty.rs"]
mod tests;

// ── Wave 1 lifecycle: reconcile, attach, detach, stop, open_view ──────
// Register these in lib.rs (integrator, Wave 2) alongside removing the
// startup close-all. Signatures use single named arguments per contract.

/// One document attachment, as issued by `pty_attach` / `pty_open_view`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDto {
    pub target: reconcile::Target,
    pub view_id: view::ViewId,
}

#[tauri::command]
#[specta::specta]
pub async fn pty_attach(
    state: tauri::State<'_, PtyState>,
    webview: tauri::Webview,
    target: reconcile::Target,
) -> Result<AttachmentDto, reconcile::LifecycleError> {
    // A saved hosted pane this run has not joined yet (a Retry, or a host
    // that was down at boot): join it now, or free the pane when its shell
    // is gone so it reopens fresh. Host IO stays off the async workers.
    if state.reconcile.owner(&target.pane).is_none()
        && hosted_client::is_hosted(&target.host_id.0)
    {
        let app = webview.app_handle().clone();
        let wanted = target.clone();
        tauri::async_runtime::spawn_blocking(move || {
            adopt_hosted(&app, &app.state::<PtyState>(), &wanted)
        })
        .await
        .map_err(|error| reconcile::LifecycleError::io(error.to_string()))??;
    }
    // Authorize against the trusted owner record first; never spawn here.
    let Some(owner) = state.reconcile.owner(&target.pane) else {
        return Err(reconcile::LifecycleError::stale(
            "no trusted owner for pane",
        ));
    };
    if owner.target != target || owner.exited {
        return Err(reconcile::LifecycleError::stale("target is no longer live"));
    }
    let transport = hosted_unsupported::UnsupportedHosted::default();
    route_view(&webview, &state, &target)?;
    let view_id = state
        .views
        .attach(&transport, target.pty_id, webview.label(), owner.generation);
    Ok(AttachmentDto { target, view_id })
}

/// Joins a saved hosted pane's shell and records its owner, or clears the
/// pane's target when the host no longer holds that shell (the pane then
/// opens fresh).
fn adopt_hosted(
    app: &tauri::AppHandle,
    state: &PtyState,
    target: &reconcile::Target,
) -> Result<(), reconcile::LifecycleError> {
    use reconcile::LifecycleError;
    let service = app.state::<crate::modules::workspace_state::WorkspaceService>();
    let shells = hosted_client::open_shells().map_err(LifecycleError::io)?;
    if shells.instance != target.pty_instance.0 || !shells.ids.contains(&target.pty_id) {
        service
            .clear_target(app, target)
            .map_err(LifecycleError::io)?;
        return Err(LifecycleError::disconnected(
            "the terminal host no longer holds this shell; it reopens fresh",
        ));
    }
    let leaf = service
        .hosted_leaf(&target.pane)
        .filter(|leaf| leaf.target == *target)
        .ok_or_else(|| LifecycleError::stale("the pane no longer names this shell"))?;
    adopt(app, state, &leaf).map_err(LifecycleError::io)
}

fn adopt(
    app: &tauri::AppHandle,
    state: &PtyState,
    leaf: &crate::modules::workspace_state::HostedLeaf,
) -> Result<(), String> {
    hosted_client::attach(
        state,
        app,
        "main",
        leaf.target.pty_id,
        Some(leaf.leaf_id),
        Some(leaf.tab_id),
        leaf.blocks,
    )?;
    state
        .reconcile
        .record_target(reconcile::OwnerRecord {
            target: leaf.target.clone(),
            generation: 0,
            exited: false,
        })
        .map_err(|error| error.message)
}

/// Joins the saved hosted shells at boot (the main window owns them, as it
/// owns every workspace terminal). A failure leaves the pane for a Retry.
pub(crate) fn adopt_saved(
    app: &tauri::AppHandle,
    leaves: Vec<crate::modules::workspace_state::HostedLeaf>,
) {
    let state = app.state::<PtyState>();
    for leaf in leaves {
        if let Err(error) = adopt(app, &state, &leaf) {
            log::warn!("could not join hosted terminal {}: {error}", leaf.target.pty_id);
        }
    }
}

#[tauri::command]
#[specta::specta]
pub fn pty_detach(
    state: tauri::State<PtyState>,
    webview: tauri::Webview,
    attachment: AttachmentDto,
) -> Result<(), reconcile::LifecycleError> {
    if !state
        .views
        .is_attached_to(&attachment.view_id, webview.label())
    {
        // Repeated detach of a retired own view succeeds without effects;
        // a live view of another document is forbidden.
        return if state.views.generation_of(&attachment.view_id).is_none() {
            Ok(())
        } else {
            Err(reconcile::LifecycleError::forbidden(
                "view belongs to another document",
            ))
        };
    }
    let transport = hosted_unsupported::UnsupportedHosted::default();
    state.views.detach(&transport, &attachment.view_id);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn pty_stop(
    state: tauri::State<PtyState>,
    webview: tauri::Webview,
    attachment: AttachmentDto,
) -> Result<(), reconcile::LifecycleError> {
    if !state
        .views
        .is_attached_to(&attachment.view_id, webview.label())
    {
        return Err(reconcile::LifecycleError::forbidden(
            "view belongs to another document",
        ));
    }
    let generation = state
        .views
        .generation_of(&attachment.view_id)
        .ok_or_else(|| reconcile::LifecycleError::stale("unknown view"))?;
    // Atomic match: owner + generation + session + instance. On any
    // mismatch, reject without kill and without retrying elsewhere.
    let proceed = reconcile::authorize_stop(&state.reconcile, &attachment.target, generation)?;
    if !proceed {
        return Ok(()); // exact re-stop: idempotent success
    }
    let target = attachment.target.clone();
    // Take and reap exactly the local matching session outside locks.
    let session = {
        let mut sessions = state.sessions.write().unwrap();
        let hit = sessions
            .get(&target.pty_id)
            .is_some_and(|s| can_present(&state, s, webview.label(), target.pty_id));
        if hit {
            sessions.remove(&target.pty_id)
        } else {
            None
        }
    };
    let had_local = state.sessions.read().unwrap().contains_key(&target.pty_id);
    if let Some(session) = session {
        state
            .hub
            .submit(hub::Command::Unregister { id: target.pty_id });
        reap(target.pty_id, session, "stop");
    } else if had_local {
        return Err(reconcile::LifecycleError::forbidden(
            "session belongs to another document; not stopped",
        ));
    }
    // Record exit only on confirmed removal (or non-local verified target).
    let _ = state.reconcile.record_target(reconcile::OwnerRecord {
        target: target.clone(),
        generation,
        exited: true,
    });
    Ok(())
}

/// Base stamp + pane for a fresh shell. Identity is recorded before the
/// acknowledgement; only one in-flight open per new pane.
#[derive(Clone, Debug, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenViewRequest {
    pub base: reconcile::Stamp,
    pub pane: reconcile::PaneKey,
    pub cols: u16,
    pub rows: u16,
    pub cwd: Option<String>,
    pub workspace: Option<crate::modules::workspace::WorkspaceEnv>,
    pub blocks: Option<bool>,
    pub shell: Option<String>,
    pub presentation: Option<PtyOpenPresentation>,
    pub colors: Option<TerminalColors>,
}

#[tauri::command]
#[specta::specta]
pub async fn pty_reconcile(
    app: tauri::AppHandle,
) -> Result<Vec<reconcile::PaneProjection>, reconcile::LifecycleError> {
    reconcile_app::reconcile(&app).await
}

#[tauri::command]
#[specta::specta]
pub async fn pty_open_view(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    request: OpenViewRequest,
) -> Result<AttachmentDto, reconcile::LifecycleError> {
    use tauri::Manager as _;
    let app = webview.app_handle().clone();
    // Fix3: resolve PaneKey through WorkspaceService::pane_snapshot.
    // Never parse pane_1 durable IDs as runtime u32.
    let (stamp, projections) = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .pane_snapshot_for_open(&request.base)?;
    let proj = projections
        .iter()
        .find(|pr| pr.pane == request.pane)
        .ok_or_else(|| reconcile::LifecycleError::invalid("unknown pane"))?;
    if proj.status != reconcile::PaneStatus::New {
        return Err(reconcile::LifecycleError::disconnected(
            "pane is not new; reconcile or attach first",
        ));
    }
    if state.reconcile.owner(&request.pane).is_some()
        || state.reconcile.is_quarantined(&request.pane)
    {
        return Err(reconcile::LifecycleError::disconnected(
            "pane already has an owner; reconcile first",
        ));
    }
    let (leaf_id, tab_id) = (proj.leaf_id, proj.tab_id);
    let spawned = pty_open(
        webview.clone(),
        request.cols,
        request.rows,
        request.cwd.clone(),
        request.workspace.clone(),
        request.blocks,
        request.shell.clone(),
        Some(PtyPane::InTab { leaf_id, tab_id }),
        request.presentation.clone(),
        request.colors,
    )
    .await;
    let spawned_id = match spawned {
        Ok(v) => v,
        Err(error) => {
            state.reconcile.quarantine(&request.pane);
            return Err(reconcile::LifecycleError::io(error));
        }
    };
    let target = match hosted_ids::wire_id(spawned_id).and(hosted_client::instance()) {
        Some(instance) => reconcile::Target {
            pane: request.pane.clone(),
            host_id: reconcile::HostId(hosted_client::HOSTED_HOST.into()),
            session_id: reconcile::SessionId(format!("host-{spawned_id}")),
            pty_instance: reconcile::PtyInstanceId(instance),
            pty_id: spawned_id,
        },
        None => reconcile::Target {
            pane: request.pane.clone(),
            host_id: reconcile::HostId("local".into()),
            session_id: reconcile::SessionId(format!("sess-{spawned_id}")),
            pty_instance: reconcile::PtyInstanceId(format!("local-{spawned_id}")),
            pty_id: spawned_id,
        },
    };
    // Record in WorkspaceService before replying; on failure quarantine, no duplicate spawn.
    let fresh = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .record_target(&app, stamp.clone(), target.clone());
    if let Err(e) = fresh {
        state.reconcile.quarantine(&request.pane);
        return Err(e);
    }
    // One-time agent resume: a confirmed fresh spawn whose restored leaf
    // carries a validated agent session types the resume command exactly
    // once, then clears the ref so reattach/replay/restart of this pane
    // never re-fires it. A stale, unknown-agent, or invalid id opens a
    // plain shell. Never reattach: this path is reached only after a new
    // owner spawn for a `New` pane.
    {
        let service = app.state::<crate::modules::workspace_state::WorkspaceService>();
        // The leaf was just bound to the fresh pty by record_target above,
        // so the stored ref (if restored) is now readable by pty id.
        if let Some(session_ref) = service.leaf_session_ref(spawned_id) {
            let resume_enabled = app
                .state::<tyller_state::settings_store::SettingsStore>()
                .read_settings(|s| s.terminal_resume_agents);
            // Setting disabled: do not type, leave the id stored.
            if resume_enabled {
                if let Some(line) = crate::modules::agent_resume::resume_line_for(&session_ref) {
                    let session = state
                        .sessions
                        .read()
                        .unwrap()
                        .get(&spawned_id)
                        .cloned();
                    if let Some(session) = session {
                        let clear_app = app.clone();
                        let clear_id = spawned_id;
                        let resume = crate::modules::pty::session::ResumeLine {
                            line,
                            written: std::sync::Arc::new(move || {
                                clear_app
                                    .state::<crate::modules::workspace_state::WorkspaceService>()
                                    .set_leaf_session(&clear_app, clear_id, None);
                            }),
                        };
                        session.arm_resume(resume);
                    }
                }
            }
        }
    }
    state.reconcile.record_target(reconcile::OwnerRecord {
        target: target.clone(),
        generation: 0,
        exited: false,
    })?;
    let transport = hosted_unsupported::UnsupportedHosted::default();
    route_view(&webview, &state, &target)?;
    let view_id = state
        .views
        .attach(&transport, spawned_id, webview.label(), 0);
    Ok(AttachmentDto { target, view_id })
}

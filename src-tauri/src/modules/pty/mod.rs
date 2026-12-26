pub(crate) mod agent_detect;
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
mod view;
mod wire;
pub(crate) mod worker;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;

use tokio::sync::watch;

use hub::{Command, Hub};
pub use presentation::PresentationClass;
pub(crate) use protocol::relay_dispatch;
pub use protocol::stream_protocol;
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
        self.reconcile
            .record_target(reconcile::OwnerRecord {
                target,
                generation: 0,
                exited: false,
            })
            .map_err(|error| error.message)
    }

    pub(crate) fn forget_hosted_attachment(&self, id: u32, target: &reconcile::Target) {
        self.reconcile.remove_target(&target.pane, target);
        if self
            .sessions
            .read()
            .unwrap()
            .get(&id)
            .is_some_and(|session| session.hosted)
        {
            drop(self.take(id));
        }
    }

    pub(crate) fn discard_hosted_session(&self, id: u32) {
        if self
            .sessions
            .read()
            .unwrap()
            .get(&id)
            .is_some_and(|session| session.hosted)
        {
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
    pub(crate) fn session_handle(&self, id: u32) -> Option<Arc<session::Session>> {
        self.sessions
            .read()
            .unwrap()
            .get(&id)
            .cloned()
            .filter(|s| !s.is_finished())
    }
    pub(crate) fn pty_ids(&self) -> Vec<u32> {
        self.sessions.read().unwrap().keys().copied().collect()
    }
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
        let profile =
            std::env::var("TYLLER_HOSTED_PROFILE").unwrap_or_else(|_| "hosted".to_string());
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

mod open;
pub use open::*;

mod io_commands;
#[cfg(all(test, unix))]
use io_commands::takes_colors;
pub(crate) use io_commands::write_session;
pub use io_commands::*;

mod status;
pub use status::*;

mod lifecycle;
pub(crate) use lifecycle::adopt_saved;
pub use lifecycle::*;

#[cfg(all(test, unix))]
#[path = "tests/pty.rs"]
mod tests;

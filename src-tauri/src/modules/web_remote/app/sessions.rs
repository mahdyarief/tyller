//! Hidden relay webview sessions (`remote-<device id>-<tab>`) for `/app/`
//! browser clients.
//!
//! Each `/app` tab of a paired browser owns one hidden `remote-<device
//! id>-<tab>` webview loading `remote-relay.html`. The tab id is 8 hex
//! characters the server mints and the tab keeps across reloads, so the
//! spaces its page shows survive a reload; a second session under the same
//! label (a reload, or two pages with one tab id) supersedes the first. A
//! device may run [`MAX_APP_TABS_HTTP`] tabs over plain HTTP and
//! [`MAX_APP_TABS_HTTPS`] over HTTPS, within [`MAX_RELAY_SESSIONS`] for the
//! whole host. Each session
//! forwards callbacks (`remote_relay_push`) into a bounded replay buffer + live
//! broadcast channel, and closes after 60 s without an SSE subscriber, on device
//! revocation / `app` grant removal, or when the listener stops.

use super::super::RetireHook;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponse};
use tauri::webview::InvokeRequest;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use tokio::sync::{broadcast, oneshot, watch};

use super::super::access::AccessError;
use super::super::devices::DeviceStore;

pub const MAX_RELAY_SESSIONS: usize = 3;
/// `/app` tabs one device may run over plain HTTP: a browser opens at most
/// six HTTP/1.1 connections to a host and each tab holds two for good.
pub const MAX_APP_TABS_HTTP: usize = 2;
pub const MAX_APP_TABS_HTTPS: usize = 4;
pub const DISCONNECT_GRACE: Duration = Duration::from_secs(60);
pub const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(12 * 60 * 60);
pub const REPLAY_MAX_EVENTS: usize = 1_000;
pub const REPLAY_MAX_BYTES: usize = 4 * 1024 * 1024;
const BROADCAST_CAP: usize = 256;
const SUPERSEDED_MEMORY: usize = 32;
/// A tab must have been without its stream this long before a new tab may
/// take its place: a page between its session and its stream, or a reload,
/// is not a closed tab.
const EVICT_AFTER_DISCONNECT: Duration = Duration::from_secs(2);

/// The relay window label for a device: `remote-` plus the device id, kept to
/// `[a-z0-9-]` so it is always a valid, predictable window label.
pub fn relay_label(device_id: &str) -> String {
    let mut label = String::from("remote-");
    for c in device_id.chars() {
        let c = c.to_ascii_lowercase();
        label.push(
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            },
        );
    }
    label
}

/// The relay window label for one `/app` tab of a device.
pub fn relay_tab_label(device_id: &str, tab: &str) -> String {
    format!("{}-{tab}", relay_label(device_id))
}

/// Whether `label` is a relay of this device: its tab labels, or the
/// tab-less label older pages used. Device ids are fixed-length hex, so no
/// other device's label starts with this one's prefix and a dash.
pub fn label_is_of_device(label: &str, device_id: &str) -> bool {
    let prefix = relay_label(device_id);
    label
        .strip_prefix(prefix.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// A tab id the browser sent back: kept only if it is one the server could
/// have minted, so the browser never chooses more of a label than that.
fn valid_tab(tab: &str) -> bool {
    tab.len() == 8
        && tab
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug)]
pub enum InvokeRequestBody {
    Json(serde_json::Value),
    Raw(Vec<u8>),
}

#[derive(Clone, Debug)]
pub enum InvokeResult {
    OkJson(String),
    OkRaw(Vec<u8>),
    Err(serde_json::Value),
}

pub trait RelayHost: Send + Sync {
    fn open_relay<'a>(
        &'a self,
        label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

    /// The page is gone for good: the spaces it showed are main's to show.
    /// Its shells keep running; main views them.
    fn release_relay(&self, _label: &str) {}

    /// Whether a revoked device's shells are closed instead of left to main:
    /// on a headless host nobody at the machine could close them.
    fn closes_revoked_shells(&self) -> bool {
        false
    }

    /// Ends the shells every `/app` tab of a revoked device holds.
    fn close_device_shells(&self, _device_id: &str) {}

    fn close_relay(&self, label: &str);

    fn invoke<'a>(
        &'a self,
        label: &'a str,
        cmd: &'a str,
        body: InvokeRequestBody,
        headers: Vec<(String, String)>,
        callback_id: u32,
        error_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>>;
}

pub struct AppRelayHost(pub tauri::AppHandle);

/// The page every relay loads, read once from the first relay that loaded it.
/// `Webview::url` waits for the GTK main thread, so reading it on every invoke
/// held each keystroke behind any main-thread stall.
static RELAY_URL: OnceLock<tauri::Url> = OnceLock::new();

impl RelayHost for AppRelayHost {
    fn open_relay<'a>(
        &'a self,
        label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            // Labels are reused per device. A window still under this label
            // belongs to a replaced or expired session: destroy it and wait
            // until it is gone, so the new session never inherits it.
            if let Some(stale) = self.0.get_webview_window(label) {
                let _ = stale.destroy();
                let deadline = Instant::now() + Duration::from_secs(3);
                while self.0.get_webview_window(label).is_some() {
                    if Instant::now() >= deadline {
                        return Err(format!("old {label} did not close"));
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
            {
                WebviewWindowBuilder::new(
                    &self.0,
                    label,
                    WebviewUrl::App("remote-relay.html".into()),
                )
                .title("Tyller Remote Relay")
                .visible(false)
                .skip_taskbar(true)
                .build()
                .map_err(|e| format!("build {label} failed: {e}"))?;
            }
            let Some(wv) = self.0.get_webview_window(label) else {
                return Err(format!("relay window {label} missing after build"));
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(url) = wv.url() {
                    if url.as_str().contains("remote-relay.html") {
                        let _ = RELAY_URL.set(url);
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timeout waiting for {label} to load remote-relay.html"
                    ));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            Ok(())
        })
    }

    fn release_relay(&self, label: &str) {
        let app = self.0.clone();
        let service = app.state::<crate::modules::workspace_state::WorkspaceService>();
        service.reset_space_views_of(&app, label);
    }

    fn closes_revoked_shells(&self) -> bool {
        super::super::is_headless()
    }

    fn close_device_shells(&self, _device_id: &str) {
        // No shell kill on relay destruction/revocation in Solid: shells are
        // owned by desktop panes; revoke only cancels relay/callback state.
        // `closes_revoked_shells()` stays false for the same reason.
    }

    fn close_relay(&self, label: &str) {
        if let Some(window) = self.0.get_webview_window(label) {
            let _ = window.destroy();
        }
    }

    fn invoke<'a>(
        &'a self,
        label: &'a str,
        cmd: &'a str,
        body: InvokeRequestBody,
        headers: Vec<(String, String)>,
        callback_id: u32,
        error_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
        Box::pin(async move {
            let webview = self
                .0
                .get_webview_window(label)
                .ok_or_else(|| format!("relay window {label} not found"))?;
            let webview = webview.as_ref().clone();
            let url = match RELAY_URL.get() {
                Some(url) => url.clone(),
                None => webview.url().map_err(|e| e.to_string())?,
            };
            let (tx, rx) = oneshot::channel();
            let tx = Mutex::new(Some(tx));
            let invoke_body = match body {
                InvokeRequestBody::Json(v) => InvokeBody::Json(v),
                InvokeRequestBody::Raw(b) => InvokeBody::Raw(b),
            };
            let mut header_map = tauri::http::HeaderMap::new();
            for (k, v) in headers {
                if let (Ok(name), Ok(val)) = (
                    tauri::http::HeaderName::from_bytes(k.as_bytes()),
                    tauri::http::HeaderValue::from_str(&v),
                ) {
                    header_map.insert(name, val);
                }
            }
            let req = InvokeRequest {
                cmd: cmd.to_string(),
                callback: CallbackFn(callback_id),
                error: CallbackFn(error_id),
                url,
                body: invoke_body,
                headers: header_map,
                invoke_key: self.0.invoke_key().to_string(),
            };
            webview.clone().on_message(
                req,
                Box::new(move |_wv, _cmd, response, _cb, _err| {
                    let result = match response {
                        InvokeResponse::Ok(body) => match body {
                            tauri::ipc::InvokeResponseBody::Json(s) => InvokeResult::OkJson(s),
                            tauri::ipc::InvokeResponseBody::Raw(b) => InvokeResult::OkRaw(b),
                        },
                        InvokeResponse::Err(err) => InvokeResult::Err(err.0),
                    };
                    if let Some(sender) = tx.lock().unwrap().take() {
                        let _ = sender.send(result);
                    }
                }),
            );
            tokio::time::timeout(Duration::from_secs(30), rx)
                .await
                .map_err(|_| format!("timeout waiting for {cmd}"))?
                .map_err(|_| format!("responder dropped for {cmd}"))
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CallbackEvent {
    pub seq: u64,
    pub id: u32,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub label: String,
    pub tab: String,
}

/// One live `/app` document: a reload, another tab or a new grant differs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayClient {
    pub label: String,
    pub session_id: String,
    pub device_id: String,
    pub document_id: String,
    pub grant_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// The host runs [`MAX_RELAY_SESSIONS`] sessions.
    TooManySessions,
    /// This device already runs its share of `/app` tabs.
    TooManyTabs(usize),
    NotFound,
    HostFailed(String),
}

struct SessionEntry {
    id: String,
    device_id: String,
    label: String,
    tab: String,
    tx: broadcast::Sender<CallbackEvent>,
    history: VecDeque<CallbackEvent>,
    history_bytes: usize,
    next_seq: u64,
    subscribers: usize,
    /// Whether a stream ever opened: only such a tab can have been closed.
    ever_subscribed: bool,
    /// False while its relay opens: callbacks under the label still come
    /// from the page this session replaces.
    ready: bool,
    last_disconnected: Option<Instant>,
    last_activity: Instant,
    document_id: String,
    grant_epoch: u64,
}

impl SessionEntry {
    /// A closed tab still inside its grace, which a new tab may replace.
    fn evictable(&self, now: Instant) -> bool {
        self.ever_subscribed
            && self.subscribers == 0
            && self
                .last_disconnected
                .is_some_and(|t| now.saturating_duration_since(t) >= EVICT_AFTER_DISCONNECT)
    }
}

pub enum ReplayResult {
    Events {
        events: Vec<CallbackEvent>,
        rx: broadcast::Receiver<CallbackEvent>,
    },
    Reset {
        rx: broadcast::Receiver<CallbackEvent>,
    },
}

/// Relay label to the session that holds it.
type LabelMap = Arc<Mutex<HashMap<String, String>>>;

pub struct SessionManager {
    host: Arc<dyn RelayHost>,
    sessions: Mutex<HashMap<String, SessionEntry>>,
    label_to_id: LabelMap,
    /// Sessions another session of the same device replaced, newest last, so
    /// their callback stream can say so instead of reconnecting.
    superseded: Mutex<VecDeque<String>>,
    next_callback_id: AtomicU32,
    /// Called with each retired label so scoped documents and explorer
    /// roots bound to that relay release with the session.
    on_retired: Mutex<Option<RetireHook>>,
}

impl SessionManager {
    pub fn new(host: Arc<dyn RelayHost>) -> Self {
        Self {
            host,
            sessions: Mutex::new(HashMap::new()),
            label_to_id: Arc::new(Mutex::new(HashMap::new())),
            superseded: Mutex::new(VecDeque::new()),
            next_callback_id: AtomicU32::new(100),
            on_retired: Mutex::new(None),
        }
    }

    pub fn set_on_retired(&self, hook: RetireHook) {
        *self.on_retired.lock().unwrap() = Some(hook);
    }

    fn note_retired(&self, label: &str) {
        if let Some(hook) = self.on_retired.lock().unwrap().as_ref() {
            hook(label);
        }
    }

    pub fn next_callback_pair(&self) -> (u32, u32) {
        let cb = self.next_callback_id.fetch_add(2, Ordering::Relaxed);
        (cb, cb.wrapping_add(1))
    }

    /// Opens a session for one `/app` tab. `tab` is the id the page kept
    /// from an earlier load (a new one is minted if absent or malformed);
    /// `tab_cap` is how many tabs this device may run over its transport.
    pub async fn create_or_reuse(
        &self,
        device_id: &str,
        tab: Option<&str>,
        requested_id: Option<&str>,
        tab_cap: usize,
    ) -> Result<SessionInfo, SessionError> {
        self.create_or_reuse_scoped(device_id, tab, requested_id, tab_cap, "", 0)
            .await
    }
    /// Scoped variant: a new document epoch rotates the session ID (superseded
    /// IDs are rejected); a grant-epoch change invalidates reuse.
    pub async fn create_or_reuse_scoped(
        &self,
        device_id: &str,
        tab: Option<&str>,
        requested_id: Option<&str>,
        tab_cap: usize,
        document_id: &str,
        grant_epoch: u64,
    ) -> Result<SessionInfo, SessionError> {
        if let Some(req_id) = requested_id {
            let mut guard = self.sessions.lock().unwrap();
            if let Some(entry) = guard.get_mut(req_id) {
                if entry.device_id == device_id
                    && entry.grant_epoch == grant_epoch
                    && entry.document_id == document_id
                {
                    entry.last_activity = Instant::now();
                    return Ok(SessionInfo {
                        id: entry.id.clone(),
                        label: entry.label.clone(),
                        tab: entry.tab.clone(),
                    });
                }
            }
        }

        let tab = match tab {
            Some(t) if valid_tab(t) => t.to_string(),
            _ => random_hex(4),
        };
        let label = relay_tab_label(device_id, &tab);
        let id = random_hex(16);
        // One session per tab label: a new one replaces the old, whose
        // stream is told it was superseded. The new session takes the label
        // and its slot before its relay opens, so a request arriving
        // meanwhile (a double reload) replaces it in turn instead of both
        // holding the label, and a newcomer cannot take a reloading tab's
        // place.
        let evicted = {
            let mut guard = self.sessions.lock().unwrap();
            let mut label_map = self.label_to_id.lock().unwrap();
            let now = Instant::now();
            let old = label_map.remove(&label).and_then(|id| guard.remove(&id));
            let device_tabs = guard.values().filter(|e| e.device_id == device_id).count();
            let full = device_tabs >= tab_cap || guard.len() >= MAX_RELAY_SESSIONS;
            // At a cap, the device's tab that was closed first makes room,
            // only if that one is enough.
            let room_by_evicting = device_tabs <= tab_cap && guard.len() <= MAX_RELAY_SESSIONS;
            let evicted = if full && room_by_evicting {
                guard
                    .values()
                    .filter(|e| e.device_id == device_id && e.evictable(now))
                    .min_by_key(|e| e.last_disconnected)
                    .map(|e| e.id.clone())
                    .and_then(|id| guard.remove(&id))
                    .map(|entry| {
                        label_map.remove(&entry.label);
                        entry.label
                    })
            } else {
                None
            };
            if full && evicted.is_none() {
                if let Some(entry) = old {
                    label_map.insert(label.clone(), entry.id.clone());
                    guard.insert(entry.id.clone(), entry);
                }
                return Err(if device_tabs >= tab_cap {
                    SessionError::TooManyTabs(tab_cap)
                } else {
                    SessionError::TooManySessions
                });
            }
            let (tx, _) = broadcast::channel(BROADCAST_CAP);
            guard.insert(
                id.clone(),
                SessionEntry {
                    id: id.clone(),
                    device_id: device_id.to_string(),
                    label: label.clone(),
                    tab: tab.clone(),
                    tx,
                    history: VecDeque::new(),
                    history_bytes: 0,
                    next_seq: 1,
                    subscribers: 0,
                    ever_subscribed: false,
                    ready: false,
                    last_disconnected: Some(now),
                    last_activity: now,
                    document_id: document_id.to_string(),
                    grant_epoch,
                },
            );
            label_map.insert(label.clone(), id.clone());
            // Marked before the locks go, so a replaced request still
            // opening its relay sees it was superseded.
            if let Some(entry) = &old {
                self.mark_superseded(&entry.id);
            }
            evicted
        };
        // The tab's new page views the same spaces under the same label:
        // nothing is handed over, nothing moves to main.
        if let Some(evicted) = evicted {
            self.retire(&evicted).await;
        }

        let opened = self.host.open_relay(&label).await;
        let still_held = match self.sessions.lock().unwrap().get_mut(&id) {
            Some(entry) => {
                entry.ready = true;
                true
            }
            None => false,
        };
        let info = SessionInfo {
            id: id.clone(),
            label: label.clone(),
            tab,
        };
        match opened {
            Ok(()) if still_held => Ok(info),
            // A newer page with this tab id took over while the relay
            // opened; this page's stream says so.
            Ok(()) if self.was_superseded(&id) => Ok(info),
            // The device was revoked while the relay opened: the relay is
            // closed again unless a newer session holds the label.
            Ok(()) => {
                self.retire(&label).await;
                Err(SessionError::NotFound)
            }
            Err(err) => {
                self.forget(&id);
                self.retire(&label).await;
                Err(SessionError::HostFailed(err))
            }
        }
    }

    /// Drops a session from the maps without retiring its label.
    fn forget(&self, session_id: &str) {
        let mut guard = self.sessions.lock().unwrap();
        let mut label_map = self.label_to_id.lock().unwrap();
        if let Some(entry) = guard.remove(session_id) {
            if label_map
                .get(&entry.label)
                .is_some_and(|id| id == session_id)
            {
                label_map.remove(&entry.label);
            }
        }
    }

    fn mark_superseded(&self, session_id: &str) {
        let mut list = self.superseded.lock().unwrap();
        list.push_back(session_id.to_string());
        while list.len() > SUPERSEDED_MEMORY {
            list.pop_front();
        }
    }

    /// Whether this session was replaced by a newer one from the same device.
    pub fn was_superseded(&self, session_id: &str) -> bool {
        self.superseded
            .lock()
            .unwrap()
            .iter()
            .any(|id| id == session_id)
    }

    /// Exact scoped lookup: device, document and epoch must all match.
    /// No epoch-zero wildcard (contract). Empty `document` matches only a
    /// session bound without a document (legacy monitor path).
    pub fn lookup_scoped(
        &self,
        session_id: &str,
        device_id: &str,
        document_id: &str,
        grant_epoch: u64,
    ) -> Result<String, AccessError> {
        let guard = self.sessions.lock().unwrap();
        let Some(entry) = guard.get(session_id) else {
            return Err(AccessError::not_found("Session not found."));
        };
        if entry.device_id != device_id {
            return Err(AccessError::not_found("Session not found."));
        }
        if entry.grant_epoch != grant_epoch {
            return Err(AccessError::grant_changed());
        }
        if entry.document_id != document_id {
            return Err(AccessError::not_found("Session not found."));
        }
        Ok(entry.label.clone())
    }

    pub fn lookup(&self, session_id: &str, device_id: &str) -> Option<String> {
        let guard = self.sessions.lock().unwrap();
        guard
            .get(session_id)
            .filter(|e| e.device_id == device_id)
            .map(|e| e.label.clone())
    }

    /// Whether the session is still live, whichever device owns it. Upload
    /// staging is dropped once its session is gone.
    pub fn has_session(&self, session_id: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(session_id)
    }

    /// The session a relay window hosts, and the device it belongs to. A
    /// download grant made from that page is bound to both.
    pub fn session_for_label(&self, label: &str) -> Option<(String, String)> {
        let session_id = self.label_to_id.lock().unwrap().get(label)?.clone();
        let sessions = self.sessions.lock().unwrap();
        let entry = sessions.get(&session_id)?;
        Some((session_id, entry.device_id.clone()))
    }

    /// The device's tabs that were closed or sleep, inside their grace, the
    /// last one first.
    pub fn closed_tabs(&self, device_id: &str, now: Instant) -> Vec<String> {
        let sessions = self.sessions.lock().unwrap();
        let mut closed: Vec<_> = sessions
            .values()
            .filter(|e| e.device_id == device_id && e.evictable(now))
            .collect();
        closed.sort_by_key(|e| std::cmp::Reverse(e.last_disconnected));
        closed.into_iter().map(|e| e.label.clone()).collect()
    }

    /// The document holding a relay label, and whether its page is connected.
    pub fn client_for_label(&self, label: &str) -> Option<(RelayClient, bool)> {
        let session_id = self.label_to_id.lock().unwrap().get(label)?.clone();
        let sessions = self.sessions.lock().unwrap();
        let entry = sessions.get(&session_id).filter(|entry| entry.ready)?;
        let client = RelayClient {
            label: entry.label.clone(),
            session_id,
            device_id: entry.device_id.clone(),
            document_id: entry.document_id.clone(),
            grant_epoch: entry.grant_epoch,
        };
        Some((client, entry.subscribers > 0))
    }

    pub fn push_callback(&self, label: &str, id: u32, payload: serde_json::Value) -> bool {
        let session_id = {
            let map = self.label_to_id.lock().unwrap();
            match map.get(label) {
                Some(s) => s.clone(),
                None => return false,
            }
        };
        let mut guard = self.sessions.lock().unwrap();
        let Some(entry) = guard.get_mut(&session_id).filter(|e| e.ready) else {
            return false;
        };
        let seq = entry.next_seq;
        entry.next_seq += 1;
        let event = CallbackEvent { seq, id, payload };
        let approx_bytes = serde_json::to_string(&event.payload)
            .map(|s| s.len())
            .unwrap_or(64);
        entry.history.push_back(event.clone());
        entry.history_bytes += approx_bytes;
        while entry.history.len() > REPLAY_MAX_EVENTS || entry.history_bytes > REPLAY_MAX_BYTES {
            if let Some(evicted) = entry.history.pop_front() {
                let evicted_bytes = serde_json::to_string(&evicted.payload)
                    .map(|s| s.len())
                    .unwrap_or(64);
                entry.history_bytes = entry.history_bytes.saturating_sub(evicted_bytes);
            } else {
                break;
            }
        }
        let _ = entry.tx.send(event);
        true
    }

    pub fn subscribe(
        &self,
        session_id: &str,
        device_id: &str,
        last_event_id: Option<u64>,
    ) -> Result<ReplayResult, SessionError> {
        let mut guard = self.sessions.lock().unwrap();
        let entry = guard
            .get_mut(session_id)
            .filter(|e| e.device_id == device_id)
            .ok_or(SessionError::NotFound)?;
        entry.subscribers += 1;
        entry.ever_subscribed = true;
        entry.last_disconnected = None;
        entry.last_activity = Instant::now();
        let rx = entry.tx.subscribe();

        if let Some(last_id) = last_event_id {
            let earliest_seq = entry
                .history
                .front()
                .map(|e| e.seq)
                .unwrap_or(entry.next_seq);
            if last_id + 1 < earliest_seq {
                return Ok(ReplayResult::Reset { rx });
            }
            let events: Vec<CallbackEvent> = entry
                .history
                .iter()
                .filter(|e| e.seq > last_id)
                .cloned()
                .collect();
            Ok(ReplayResult::Events { events, rx })
        } else {
            Ok(ReplayResult::Events {
                events: Vec::new(),
                rx,
            })
        }
    }

    pub fn unsubscribe(&self, session_id: &str) {
        let mut guard = self.sessions.lock().unwrap();
        if let Some(entry) = guard.get_mut(session_id) {
            entry.subscribers = entry.subscribers.saturating_sub(1);
            if entry.subscribers == 0 {
                entry.last_disconnected = Some(Instant::now());
            }
        }
    }

    pub async fn invoke(
        &self,
        session_id: &str,
        device_id: &str,
        cmd: &str,
        body: InvokeRequestBody,
        headers: Vec<(String, String)>,
    ) -> Result<InvokeResult, SessionError> {
        let label = {
            let mut guard = self.sessions.lock().unwrap();
            let entry = guard
                .get_mut(session_id)
                .filter(|e| e.device_id == device_id)
                .ok_or(SessionError::NotFound)?;
            entry.last_activity = Instant::now();
            entry.label.clone()
        };
        let (cb, err) = self.next_callback_pair();
        self.host
            .invoke(&label, cmd, body, headers, cb, err)
            .await
            .map_err(SessionError::HostFailed)
    }

    /// Closes a relay; its spaces go back to main and their shells keep
    /// running, so the monitor lists them and any device can bring a space
    /// back. Never called with a `sessions` guard held: it awaits.
    pub async fn retire(&self, label: &str) {
        retire_label(self.host.clone(), &self.label_to_id, label).await;
        self.note_retired(label);
    }

    /// The sync form of [`Self::retire_device`], for the revoke commands and
    /// the listener stop: the same disposition runs on the async runtime, so
    /// a headless revoke parks and then closes rather than rescuing to a
    /// `main` window nobody can see.
    pub fn close_for_device(&self, device_id: &str) {
        let labels = self.take_device_labels(device_id);
        let discard = self.discard_device(device_id);
        let hook = self.on_retired.lock().unwrap().clone();
        let host = self.host.clone();
        let label_map = self.label_to_id.clone();
        tauri::async_runtime::spawn(async move {
            for label in &labels {
                if label_map.lock().unwrap().contains_key(label) {
                    continue;
                }
                if let Some(hook) = &hook {
                    hook(label);
                }
            }
            retire_labels(host, &label_map, labels, discard).await;
        });
    }

    fn take_device_labels(&self, device_id: &str) -> Vec<String> {
        let mut guard = self.sessions.lock().unwrap();
        let mut label_map = self.label_to_id.lock().unwrap();
        let ids: Vec<String> = guard
            .iter()
            .filter(|(_, e)| e.device_id == device_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut labels = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = guard.remove(&id) {
                label_map.remove(&entry.label);
                labels.push(entry.label);
            }
        }
        labels
    }

    /// The awaited form of [`Self::close_for_device`], for the reaper and
    /// tests: the relays are disposed of and closed before it returns.
    pub(crate) async fn retire_device(&self, device_id: &str) {
        let discard = self.discard_device(device_id);
        let labels = self.take_device_labels(device_id);
        for label in &labels {
            if !self.label_to_id.lock().unwrap().contains_key(label) {
                self.note_retired(label);
            }
        }
        retire_labels(self.host.clone(), &self.label_to_id, labels, discard).await;
    }

    /// A revoked device's shells are closed, not kept: only a headless host
    /// does this, since nobody at the machine could close them.
    fn discard_device(&self, device_id: &str) -> Option<String> {
        self.host
            .closes_revoked_shells()
            .then(|| device_id.to_string())
    }

    pub fn close_all(&self) {
        let labels: Vec<String> = {
            let mut guard = self.sessions.lock().unwrap();
            let mut label_map = self.label_to_id.lock().unwrap();
            label_map.clear();
            guard.drain().map(|(_, e)| e.label).collect()
        };
        for label in &labels {
            self.note_retired(label);
        }
        let host = self.host.clone();
        let label_map = self.label_to_id.clone();
        tauri::async_runtime::spawn(async move {
            retire_labels(host, &label_map, labels, None).await;
        });
    }

    /// Removes and returns the expired sessions' labels; the caller retires
    /// them, because a sweep must not await.
    pub fn sweep_expired(&self, now: Instant) -> Vec<String> {
        let labels: Vec<String> = {
            let mut guard = self.sessions.lock().unwrap();
            let mut label_map = self.label_to_id.lock().unwrap();
            let expired: Vec<String> = guard
                .iter()
                .filter(|(_, e)| {
                    let disconnected_expired = e.subscribers == 0
                        && e.last_disconnected
                            .map(|t| now.saturating_duration_since(t) >= DISCONNECT_GRACE)
                            .unwrap_or(false);
                    let idle_expired =
                        now.saturating_duration_since(e.last_activity) >= SESSION_IDLE_TIMEOUT;
                    disconnected_expired || idle_expired
                })
                .map(|(id, _)| id.clone())
                .collect();
            let mut labels = Vec::with_capacity(expired.len());
            for id in expired {
                if let Some(entry) = guard.remove(&id) {
                    label_map.remove(&entry.label);
                    labels.push(entry.label);
                }
            }
            labels
        };
        labels
    }

    pub fn len(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Closes one relay label; main shows its spaces from now on. A label a
/// newer session holds by now (the tab reloaded meanwhile) is left alone:
/// its relay and spaces are that session's.
async fn retire_label(host: Arc<dyn RelayHost>, label_map: &LabelMap, label: &str) {
    if label_map.lock().unwrap().contains_key(label) {
        return;
    }
    host.close_relay(label);
    host.release_relay(label);
}

/// Retires every label. With `discard` (a revoked device on a headless host)
/// the shells of all that device's tabs are closed first; otherwise they keep
/// running and main shows their spaces.
async fn retire_labels(
    host: Arc<dyn RelayHost>,
    label_map: &LabelMap,
    labels: Vec<String>,
    discard: Option<String>,
) {
    if let Some(device_id) = &discard {
        host.close_device_shells(device_id);
    }
    for label in labels {
        retire_label(host.clone(), label_map, &label).await;
    }
}

/// Spawns the background reaper that closes idle relay sessions after 60 s,
/// closes sessions for devices whose `app` grant was removed or revoked, and
/// closes all sessions when the listener stops.
pub fn spawn_reaper(
    sessions: Arc<SessionManager>,
    devices: Arc<DeviceStore>,
    mut stop: watch::Receiver<bool>,
) {
    let mut dev_rx = devices.subscribe();
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    for label in sessions.sweep_expired(Instant::now()) {
                        sessions.retire(&label).await;
                    }
                }
                changed = dev_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let device_ids: Vec<String> = {
                        let guard = sessions.sessions.lock().unwrap();
                        guard.values().map(|e| e.device_id.clone()).collect()
                    };
                    for dev_id in device_ids {
                        if !devices.has_app(&dev_id) {
                            sessions.retire_device(&dev_id).await;
                        }
                    }
                }
                _ = stop.changed() => {
                    if *stop.borrow() {
                        break;
                    }
                }
            }
        }
        sessions.close_all();
    });
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if getrandom::fill(&mut buf).is_err() {
        return format!("{:016x}", Instant::now().elapsed().as_nanos());
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Forwards every callback (event or channel) received inside a `remote-*`
/// relay webview to Rust. Only callable by `remote-*` webviews.
#[tauri::command]
pub fn remote_relay_push(
    webview: tauri::Webview,
    state: tauri::State<'_, super::super::WebRemoteState>,
    id: u32,
    payload: serde_json::Value,
) -> Result<(), String> {
    if !webview.label().starts_with("remote-") {
        return Err("only relay webviews may call remote_relay_push".into());
    }
    if let Some(sessions) = state.relay_sessions() {
        sessions.push_callback(webview.label(), id, payload);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeHost {
        opened: Mutex<Vec<String>>,
        closed: Mutex<Vec<String>>,
        released: Mutex<Vec<String>>,
        discarded: Mutex<Vec<String>>,
        events: Mutex<Vec<String>>,
        headless: bool,
        /// How long opening a relay takes, so requests can overlap it.
        open_delay: Duration,
        fail_open: std::sync::atomic::AtomicBool,
    }

    impl FakeHost {
        fn note(&self, event: String) {
            self.events.lock().unwrap().push(event);
        }
    }

    impl RelayHost for FakeHost {
        fn open_relay<'a>(
            &'a self,
            label: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async move {
                self.opened.lock().unwrap().push(label.to_string());
                self.note(format!("open:{label}"));
                if !self.open_delay.is_zero() {
                    tokio::time::sleep(self.open_delay).await;
                }
                if self.fail_open.load(Ordering::Relaxed) {
                    return Err("open failed".into());
                }
                Ok(())
            })
        }

        fn release_relay(&self, label: &str) {
            self.released.lock().unwrap().push(label.to_string());
            self.note(format!("release:{label}"));
        }

        fn closes_revoked_shells(&self) -> bool {
            self.headless
        }

        fn close_device_shells(&self, device_id: &str) {
            self.discarded.lock().unwrap().push(device_id.to_string());
            self.note(format!("close-shells:{device_id}"));
        }

        fn close_relay(&self, label: &str) {
            self.closed.lock().unwrap().push(label.to_string());
            self.note(format!("close:{label}"));
        }

        fn invoke<'a>(
            &'a self,
            _label: &'a str,
            _cmd: &'a str,
            _body: InvokeRequestBody,
            _headers: Vec<(String, String)>,
            _callback_id: u32,
            _error_id: u32,
        ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
            Box::pin(async move { Ok(InvokeResult::OkJson("null".into())) })
        }
    }

    const T: &str = "0000000a";
    const T2: &str = "0000000b";

    async fn open(mgr: &SessionManager, device: &str, tab: &str) -> SessionInfo {
        mgr.create_or_reuse(device, Some(tab), None, MAX_APP_TABS_HTTP)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn caps_at_three_sessions_and_reuses_owned_session() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());

        let s0 = open(&mgr, "dev-a", T).await;
        let s1 = open(&mgr, "dev-b", T).await;
        let s2 = open(&mgr, "dev-c", T).await;
        assert_eq!(s0.label, "remote-dev-a-0000000a");
        assert_eq!(s1.label, "remote-dev-b-0000000a");
        assert_eq!(s2.label, "remote-dev-c-0000000a");
        assert_eq!(s0.tab, T);

        // Reusing an owned session succeeds even at cap.
        let reused = mgr
            .create_or_reuse("dev-a", None, Some(&s0.id), MAX_APP_TABS_HTTP)
            .await
            .unwrap();
        assert_eq!(reused.id, s0.id);
        assert_eq!(reused.tab, T);

        // A fourth session is refused, even over HTTPS where the device may
        // run more tabs; a known tab replaces its own session.
        let _live = mgr.subscribe(&s0.id, "dev-a", None).unwrap();
        assert_eq!(
            mgr.create_or_reuse("dev-d", None, None, MAX_APP_TABS_HTTPS)
                .await
                .unwrap_err(),
            SessionError::TooManySessions
        );
        assert_eq!(
            mgr.create_or_reuse("dev-a", Some(T2), None, MAX_APP_TABS_HTTPS)
                .await
                .unwrap_err(),
            SessionError::TooManySessions
        );
        let again = open(&mgr, "dev-b", T).await;
        assert_eq!(again.label, "remote-dev-b-0000000a");
        assert_eq!(mgr.len(), 3);
    }

    #[tokio::test]
    async fn a_second_session_of_one_tab_supersedes_the_first_and_keeps_its_label() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let first = open(&mgr, "dev-a", T).await;
        let other = open(&mgr, "dev-b", T).await;
        let second = open(&mgr, "dev-a", T).await;

        assert_ne!(first.id, second.id, "the session id is per session");
        assert_eq!(first.label, second.label, "the label is per tab");
        assert_ne!(first.label, other.label);
        assert!(mgr.lookup(&first.id, "dev-a").is_none());
        assert!(mgr.lookup(&second.id, "dev-a").is_some());
        assert!(mgr.was_superseded(&first.id));
        assert!(!mgr.was_superseded(&second.id));
        assert_eq!(
            host.events.lock().unwrap().as_slice(),
            &[
                "open:remote-dev-a-0000000a",
                "open:remote-dev-b-0000000a",
                "open:remote-dev-a-0000000a",
            ]
        );

        // Callbacks for the label reach the new session only.
        assert!(mgr.push_callback(&second.label, 7, serde_json::json!(1)));
        assert!(matches!(
            mgr.subscribe(&first.id, "dev-a", None),
            Err(SessionError::NotFound)
        ));
    }

    #[tokio::test]
    async fn two_tabs_of_one_device_run_side_by_side() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let a = open(&mgr, "dev-a", T).await;
        let b = open(&mgr, "dev-a", T2).await;

        assert_ne!(a.label, b.label);
        assert!(!mgr.was_superseded(&a.id));
        assert!(mgr.lookup(&a.id, "dev-a").is_some());
        assert!(mgr.lookup(&b.id, "dev-a").is_some());

        let ReplayResult::Events { mut rx, .. } = mgr.subscribe(&a.id, "dev-a", None).unwrap()
        else {
            panic!("expected a live stream");
        };
        assert!(mgr.push_callback(&b.label, 7, serde_json::json!("b")));
        assert!(mgr.push_callback(&a.label, 8, serde_json::json!("a")));
        assert_eq!(
            rx.try_recv().unwrap().id,
            8,
            "only its own label's callbacks"
        );
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_new_tab_gets_a_minted_id_and_a_bad_one_never_reaches_the_label() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        for bad in [
            None,
            Some("../x"),
            Some("A"),
            Some("0000000A"),
            Some("000000000"),
            Some("main"),
            Some(""),
        ] {
            let s = mgr
                .create_or_reuse("dev-a", bad, None, MAX_APP_TABS_HTTPS)
                .await
                .unwrap();
            assert!(valid_tab(&s.tab), "{bad:?} -> {}", s.tab);
            assert_eq!(s.label, format!("remote-dev-a-{}", s.tab));
            mgr.retire_device("dev-a").await;
        }
    }

    #[tokio::test]
    async fn the_per_device_cap_refuses_a_third_tab_over_http() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let a = open(&mgr, "dev-a", T).await;
        let b = open(&mgr, "dev-a", T2).await;
        let _sa = mgr.subscribe(&a.id, "dev-a", None).unwrap();
        let _sb = mgr.subscribe(&b.id, "dev-a", None).unwrap();

        assert_eq!(
            mgr.create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP)
                .await
                .unwrap_err(),
            SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
        );
        // Another device is not held to this one's share, and a reload of a
        // tab at the cap still works.
        open(&mgr, "dev-b", T).await;
        let reloaded = open(&mgr, "dev-a", T).await;
        assert_eq!(reloaded.label, a.label);
        assert!(mgr.lookup(&b.id, "dev-a").is_some());
    }

    /// The tab had a stream and lost it `ago`.
    fn closed_ago(mgr: &SessionManager, session_id: &str, ago: Duration) {
        let _ = mgr.subscribe(session_id, "dev-a", None).unwrap();
        mgr.unsubscribe(session_id);
        let mut guard = mgr.sessions.lock().unwrap();
        guard.get_mut(session_id).unwrap().last_disconnected = Instant::now().checked_sub(ago);
    }

    #[tokio::test]
    async fn at_the_cap_a_closed_tab_inside_its_grace_makes_room() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let a = open(&mgr, "dev-a", T).await;
        let b = open(&mgr, "dev-a", T2).await;
        let _sb = mgr.subscribe(&b.id, "dev-a", None).unwrap();
        closed_ago(&mgr, &a.id, Duration::from_secs(3));

        let c = mgr
            .create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP)
            .await
            .unwrap();
        assert!(
            mgr.lookup(&a.id, "dev-a").is_none(),
            "the closed tab is retired"
        );
        assert!(mgr.lookup(&b.id, "dev-a").is_some());
        assert!(mgr.lookup(&c.id, "dev-a").is_some());
        assert_eq!(
            host.released.lock().unwrap().as_slice(),
            std::slice::from_ref(&a.label)
        );
    }

    #[tokio::test]
    async fn a_tab_still_booting_or_just_reloading_is_never_evicted() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        // Restored together: neither has its stream yet.
        let a = open(&mgr, "dev-a", T).await;
        let b = open(&mgr, "dev-a", T2).await;
        let third = || mgr.create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP);
        assert_eq!(
            third().await.unwrap_err(),
            SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
        );
        // Lost its stream a moment ago (a reload in flight).
        closed_ago(&mgr, &a.id, Duration::from_millis(100));
        assert_eq!(
            third().await.unwrap_err(),
            SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
        );
        assert!(mgr.lookup(&a.id, "dev-a").is_some());
        assert!(mgr.lookup(&b.id, "dev-a").is_some());
        assert!(host.released.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn closed_tabs_are_the_device_s_own_without_connected_or_reloading_ones() {
        let mgr = SessionManager::new(Arc::new(FakeHost::default()));
        let a = open(&mgr, "dev-a", T).await;
        let b = open(&mgr, "dev-a", T2).await;
        let c = open(&mgr, "dev-b", T).await;
        closed_ago(&mgr, &a.id, Duration::from_secs(3));
        let _ = mgr.subscribe(&c.id, "dev-b", None).unwrap();
        mgr.unsubscribe(&c.id);
        let closed = || mgr.closed_tabs("dev-a", Instant::now());
        assert!(mgr.closed_tabs("dev-b", Instant::now() + Duration::from_secs(3)).contains(&c.label));
        assert_eq!(closed(), std::slice::from_ref(&a.label), "b has no stream yet");
        closed_ago(&mgr, &b.id, Duration::from_millis(100));
        assert_eq!(closed(), std::slice::from_ref(&a.label), "b may be reloading");
        let _back = mgr.subscribe(&a.id, "dev-a", None).unwrap();
        assert!(closed().is_empty());
    }

    #[tokio::test]
    async fn a_closed_tab_is_not_evicted_when_that_would_not_make_room() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let mut tabs = Vec::new();
        for tab in [T, T2, "0000000c"] {
            let s = mgr
                .create_or_reuse("dev-a", Some(tab), None, MAX_APP_TABS_HTTPS)
                .await
                .unwrap();
            tabs.push(s);
        }
        let a = &tabs[0];
        closed_ago(&mgr, &a.id, Duration::from_secs(3));

        // Over HTTP the device would still hold 2 of 2 tabs after one goes.
        assert_eq!(
            mgr.create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP)
                .await
                .unwrap_err(),
            SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
        );
        assert!(mgr.lookup(&a.id, "dev-a").is_some());
        assert_eq!(mgr.len(), 3);
        assert!(host.closed.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn two_requests_for_one_tab_at_once_leave_one_session_holding_the_label() {
        let host = Arc::new(FakeHost {
            open_delay: Duration::from_millis(30),
            ..Default::default()
        });
        let mgr = SessionManager::new(host.clone());
        let (first, second) = tokio::join!(open(&mgr, "dev-a", T), async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            open(&mgr, "dev-a", T).await
        });

        assert_eq!(mgr.len(), 1);
        assert!(mgr.was_superseded(&first.id));
        assert!(mgr.lookup(&second.id, "dev-a").is_some());
        // Expiring the replaced one, or retiring its label, never closes the
        // relay the live session holds.
        sweep_and_retire(&mgr, Instant::now() + Duration::from_secs(1)).await;
        mgr.retire(&first.label).await;
        assert!(host.closed.lock().unwrap().is_empty());
        assert!(mgr.push_callback(&second.label, 1, serde_json::json!(1)));
    }

    #[tokio::test]
    async fn a_relay_that_fails_to_open_on_reload_gives_the_tab_s_spaces_to_main() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let first = open(&mgr, "dev-a", T).await;
        host.fail_open.store(true, Ordering::Relaxed);

        let err = mgr
            .create_or_reuse("dev-a", Some(T), None, MAX_APP_TABS_HTTP)
            .await
            .unwrap_err();
        assert!(matches!(err, SessionError::HostFailed(_)), "{err:?}");
        assert!(mgr.is_empty());
        assert_eq!(
            host.closed.lock().unwrap().as_slice(),
            std::slice::from_ref(&first.label)
        );
        assert_eq!(
            host.released.lock().unwrap().as_slice(),
            std::slice::from_ref(&first.label)
        );
    }

    #[tokio::test]
    async fn a_device_revoked_while_its_relay_opens_keeps_no_session() {
        let host = Arc::new(FakeHost {
            open_delay: Duration::from_millis(30),
            ..Default::default()
        });
        let mgr = SessionManager::new(host.clone());
        let (created, ()) = tokio::join!(
            mgr.create_or_reuse("dev-a", Some(T), None, MAX_APP_TABS_HTTP),
            async {
                tokio::time::sleep(Duration::from_millis(5)).await;
                mgr.retire_device("dev-a").await;
            }
        );

        assert_eq!(created.unwrap_err(), SessionError::NotFound);
        assert!(mgr.is_empty());
        // Closed once by the revoke and again after the relay finished
        // opening, so the window built after the revoke is gone too.
        assert_eq!(
            host.closed.lock().unwrap().as_slice(),
            &["remote-dev-a-0000000a", "remote-dev-a-0000000a"]
        );
    }

    #[tokio::test]
    async fn callbacks_from_the_replaced_page_never_reach_a_session_still_opening() {
        let host = Arc::new(FakeHost {
            open_delay: Duration::from_millis(30),
            ..Default::default()
        });
        let mgr = SessionManager::new(host.clone());
        let (_, pushed) = tokio::join!(open(&mgr, "dev-a", T), async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            mgr.push_callback("remote-dev-a-0000000a", 1, serde_json::json!(1))
        });
        assert!(!pushed);
    }

    #[test]
    fn a_label_belongs_to_its_device_only() {
        assert!(label_is_of_device("remote-ab12-0000000a", "ab12"));
        assert!(label_is_of_device("remote-ab12", "ab12"));
        assert!(!label_is_of_device("remote-ab12x", "ab12"));
        assert!(!label_is_of_device("remote-ab1-0000000a", "ab12"));
        assert!(!label_is_of_device("main", "ab12"));
        assert_eq!(relay_tab_label("AB12", T), "remote-ab12-0000000a");
    }

    #[test]
    fn relay_labels_only_hold_lowercase_letters_digits_and_dashes() {
        assert_eq!(relay_label("a1b2c3d4e5f6a7b8"), "remote-a1b2c3d4e5f6a7b8");
        assert_eq!(relay_label("AB_cd/../x y"), "remote-ab-cd----x-y");
        for label in [relay_label("Zz9-"), relay_label("é:\\0")] {
            assert!(label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
        }
    }

    #[tokio::test]
    async fn callbacks_replay_and_reset_when_evicted() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host);
        let s = open(&mgr, "dev-a", T).await;

        assert!(mgr.push_callback(&s.label, 10, serde_json::json!({"a": 1})));
        assert!(mgr.push_callback(&s.label, 11, serde_json::json!({"a": 2})));

        match mgr.subscribe(&s.id, "dev-a", Some(1)).unwrap() {
            ReplayResult::Events { events, .. } => {
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].seq, 2);
                assert_eq!(events[0].id, 11);
            }
            ReplayResult::Reset { .. } => panic!("expected replay"),
        }
        mgr.unsubscribe(&s.id);

        // Overflow REPLAY_MAX_EVENTS so seq 1 is evicted.
        for i in 0..REPLAY_MAX_EVENTS {
            assert!(mgr.push_callback(&s.label, 20, serde_json::json!(i)));
        }
        match mgr.subscribe(&s.id, "dev-a", Some(1)).unwrap() {
            ReplayResult::Reset { .. } => {}
            ReplayResult::Events { .. } => panic!("expected reset after eviction"),
        }
    }

    async fn sweep_and_retire(mgr: &SessionManager, now: Instant) {
        for label in mgr.sweep_expired(now) {
            mgr.retire(&label).await;
        }
    }

    #[tokio::test]
    async fn a_reload_of_one_tab_keeps_its_label_and_hands_nothing_over() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        open(&mgr, "dev-a", T).await;
        open(&mgr, "dev-a", T).await;

        // The old relay hands its shells to the label itself before the new
        // page is allowed to boot.
        assert_eq!(
            host.events.lock().unwrap().as_slice(),
            &["open:remote-dev-a-0000000a", "open:remote-dev-a-0000000a",]
        );
    }

    #[tokio::test]
    async fn a_retired_relay_only_drops_its_views() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let s = open(&mgr, "dev-a", T).await;

        let expired = mgr.sweep_expired(Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1));
        assert_eq!(expired, vec![s.label.clone()]);
        for label in expired {
            mgr.retire(&label).await;
        }

        assert_eq!(
            host.events.lock().unwrap().as_slice(),
            &[
                "open:remote-dev-a-0000000a",
                "close:remote-dev-a-0000000a",
                "release:remote-dev-a-0000000a",
            ]
        );
    }

    #[tokio::test]
    async fn a_headless_close_leaves_the_shells_to_main() {
        let host = Arc::new(FakeHost {
            headless: true,
            ..Default::default()
        });
        let mgr = SessionManager::new(host.clone());
        let s = open(&mgr, "dev-a", T).await;

        let expired = mgr.sweep_expired(Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1));
        assert_eq!(expired, vec![s.label.clone()]);
        for label in expired {
            mgr.retire(&label).await;
        }

        assert_eq!(
            host.events.lock().unwrap().as_slice(),
            &[
                "open:remote-dev-a-0000000a",
                "close:remote-dev-a-0000000a",
                "release:remote-dev-a-0000000a",
            ]
        );
    }

    #[tokio::test]
    async fn a_headless_revoke_closes_the_set() {
        let host = Arc::new(FakeHost {
            headless: true,
            ..Default::default()
        });
        let mgr = SessionManager::new(host.clone());
        let a = open(&mgr, "dev-a", T).await;
        let b = open(&mgr, "dev-a", T2).await;
        open(&mgr, "dev-b", T).await;

        mgr.retire_device("dev-a").await;

        // The device's shells close once, before any of its tabs goes; then
        // every tab's relay is closed and released, and only those.
        let events = host.events.lock().unwrap().clone();
        assert_eq!(&events[3], "close-shells:dev-a", "{events:?}");
        let mut rest = events[4..].to_vec();
        rest.sort();
        let mut want = vec![
            format!("close:{}", a.label),
            format!("close:{}", b.label),
            format!("release:{}", a.label),
            format!("release:{}", b.label),
        ];
        want.sort();
        assert_eq!(rest, want);
        assert_eq!(mgr.len(), 1);
    }

    async fn wait_for_events(host: &FakeHost, count: usize) {
        for _ in 0..300 {
            if host.events.lock().unwrap().len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "timed out waiting for {count} events, saw {:?}",
            host.events.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn a_headless_revoke_on_the_command_path_closes_the_set() {
        let host = Arc::new(FakeHost {
            headless: true,
            ..Default::default()
        });
        let mgr = SessionManager::new(host.clone());
        open(&mgr, "dev-a", T).await;

        // remote_device_revoke, remote_device_update (app off) and
        // devices_forget all take this sync path.
        mgr.close_for_device("dev-a");
        wait_for_events(&host, 4).await;

        assert_eq!(
            host.events.lock().unwrap().as_slice(),
            &[
                "open:remote-dev-a-0000000a",
                "close-shells:dev-a",
                "close:remote-dev-a-0000000a",
                "release:remote-dev-a-0000000a",
            ]
        );

        // With no live session left, a later revoke still closes the shells
        // the device's last page held.
        mgr.close_for_device("dev-a");
        wait_for_events(&host, 5).await;
        assert_eq!(
            host.discarded.lock().unwrap().as_slice(),
            &["dev-a", "dev-a"]
        );
    }

    #[tokio::test]
    async fn a_revoked_device_s_spaces_go_to_main_and_its_shells_live() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        open(&mgr, "dev-a", T).await;

        mgr.retire_device("dev-a").await;

        assert_eq!(
            host.events.lock().unwrap().as_slice(),
            &[
                "open:remote-dev-a-0000000a",
                "close:remote-dev-a-0000000a",
                "release:remote-dev-a-0000000a",
            ]
        );
    }

    #[tokio::test]
    async fn closes_after_grace_and_on_device_revoke_or_close_all() {
        let host = Arc::new(FakeHost::default());
        let mgr = SessionManager::new(host.clone());
        let s0 = open(&mgr, "dev-a", T).await;
        let s1 = open(&mgr, "dev-b", T).await;

        // Active subscriber prevents expiry.
        let _sub = mgr.subscribe(&s0.id, "dev-a", None).unwrap();
        let future = Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1);
        sweep_and_retire(&mgr, future).await;
        assert!(mgr.lookup(&s0.id, "dev-a").is_some());
        assert!(mgr.lookup(&s1.id, "dev-b").is_none());
        assert_eq!(
            host.released.lock().unwrap().as_slice(),
            &["remote-dev-b-0000000a"]
        );

        // Disconnecting and sweeping after 60s closes s0.
        mgr.unsubscribe(&s0.id);
        let future2 = Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1);
        sweep_and_retire(&mgr, future2).await;
        assert!(mgr.is_empty());

        let s2 = open(&mgr, "dev-c", T).await;
        let _sub2 = mgr.subscribe(&s2.id, "dev-c", None).unwrap();
        // Idle timeout (12h) closes even with an active subscriber.
        sweep_and_retire(
            &mgr,
            Instant::now() + SESSION_IDLE_TIMEOUT + Duration::from_secs(1),
        )
        .await;
        assert!(mgr.lookup(&s2.id, "dev-c").is_none());

        let s3 = open(&mgr, "dev-d", T).await;
        mgr.retire_device("dev-d").await;
        assert!(mgr.lookup(&s3.id, "dev-d").is_none());
        assert_eq!(
            host.closed.lock().unwrap().as_slice(),
            &[
                "remote-dev-b-0000000a",
                "remote-dev-a-0000000a",
                "remote-dev-c-0000000a",
                "remote-dev-d-0000000a"
            ]
        );
        assert_eq!(
            host.released.lock().unwrap().as_slice(),
            host.closed.lock().unwrap().as_slice()
        );
    }
}

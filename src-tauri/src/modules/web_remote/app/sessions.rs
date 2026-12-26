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

mod events;
mod host;
mod opening;
mod retiring;

pub use host::*;
pub use retiring::*;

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
    pub(crate) pages: watch::Sender<crate::windowless::Pages>,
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
            pages: watch::Sender::default(),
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

    pub fn len(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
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
mod tests;

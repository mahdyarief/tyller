//! Remote access: watch and drive every terminal tab from a browser.
//!
//! Off until the user turns it on. Each paired device gets its own token and
//! grant; the HTTP server (`server.rs`) enforces both on every request.

pub mod access;
pub mod app;
pub mod devices;
pub mod http_rules;
pub mod https;
pub mod server;
#[cfg(test)]
pub(crate) mod snapshot;
pub mod sse;
pub mod stream;
pub mod tabs;
pub mod ws;

use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{Emitter, Manager};
use tokio::sync::watch;

pub use devices::{Assignment, DeviceInfo, DeviceInventoryEntry, Grant};
pub use server::{RemoteAccessInfo, RemoteBind};
#[cfg(test)]
use tabs::TabRegistry;
pub use tabs::TabSnapshot;

use devices::{DeviceStore, Pairing, PAIRING_TTL};
use server::{Deps, Running};

mod launch;
mod starting;

pub use launch::serve_at_launch;
use launch::{StartError, Startup};
#[cfg(test)]
use starting::learn_own_name;
use starting::start_listener;

/// The port the Settings UI offers and the server uses when none is given.
pub const DEFAULT_PORT: u16 = 7681;

type RetireHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Everything remote access keeps while Tyller runs.
pub struct WebRemoteState {
    #[cfg(test)]
    pub(crate) tabs: Arc<TabRegistry>,
    startup: Startup,
    pub(crate) running: Mutex<Option<Running>>,
    devices: Mutex<Arc<DeviceStore>>,
    pairing: Arc<Pairing>,
    relay_sessions: Mutex<Option<Arc<app::sessions::SessionManager>>>,
    pub(crate) pages: watch::Sender<crate::windowless::Pages>,
    retire_hook: Mutex<Option<RetireHook>>,
    pub(crate) reported_ports: app::proxy::ReportedPorts,
    pub(crate) access_provider: Mutex<Option<Arc<dyn access::AccessProvider>>>,
    pub(crate) documents: Arc<access::DocumentRegistry>,
    pub(crate) scoped_snapshot: Mutex<Option<TabSnapshot>>,
    pub(crate) audit: Arc<app::audit::AuditLog>,
    pub(crate) rate_limit: Arc<app::audit::RateLimiter>,
    /// Built with the listener: uploads, downloads and their own limiter.
    transfers: Mutex<Option<Arc<app::transfers::Transfers>>>,
}

impl Default for WebRemoteState {
    fn default() -> Self {
        Self {
            #[cfg(test)]
            tabs: Arc::new(TabRegistry::new()),
            startup: Startup::default(),
            running: Mutex::new(None),
            devices: Mutex::new(Arc::new(DeviceStore::memory())),
            pairing: Arc::new(Pairing::default()),
            relay_sessions: Mutex::new(None),
            pages: watch::Sender::default(),
            retire_hook: Mutex::new(None),
            access_provider: Mutex::new(None),
            documents: Arc::new(access::DocumentRegistry::default()),
            scoped_snapshot: Mutex::new(None),
            reported_ports: app::proxy::ReportedPorts::default(),
            audit: Arc::new(app::audit::AuditLog::default()),
            rate_limit: Arc::new(app::audit::RateLimiter::default()),
            transfers: Mutex::new(None),
        }
    }
}

impl WebRemoteState {
    pub(crate) fn status(&self) -> RemoteAccessInfo {
        self.running
            .lock()
            .unwrap()
            .as_ref()
            .map(Running::info)
            .unwrap_or_else(RemoteAccessInfo::off)
    }

    pub(crate) fn devices(&self) -> Arc<DeviceStore> {
        self.devices.lock().unwrap().clone()
    }

    pub fn relay_sessions(&self) -> Option<Arc<app::sessions::SessionManager>> {
        self.relay_sessions.lock().unwrap().clone()
    }

    #[allow(dead_code)] // Used by `fs_download_grant` (Phase 2).
    pub(crate) fn transfers(&self) -> Option<Arc<app::transfers::Transfers>> {
        self.transfers.lock().unwrap().clone()
    }

    /// Loads the paired devices from app data. Called once at setup, before
    /// any listener starts.
    /// I attaches the real `remote_access.rs` provider here. Until then the
    /// default is fail-closed (`DenyAllAccess`).
    pub fn attach_access(&self, provider: Arc<dyn access::AccessProvider>) {
        *self.access_provider.lock().unwrap() = Some(provider);
    }
    /// Runs `hook` with each relay label a session teardown closes.
    pub fn hook_sessions_on_retire(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        let hook: RetireHook = Arc::new(hook);
        if let Some(relay) = self.relay_sessions() {
            relay.set_on_retired(hook);
        } else {
            // Listener not started yet: the start path installs it instead.
            *self.retire_hook.lock().unwrap() = Some(hook);
        }
    }
    pub fn access(&self) -> Arc<dyn access::AccessProvider> {
        self.access_provider
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Arc::new(access::DenyAllAccess))
    }
    pub fn scoped_entries(&self) -> Vec<tabs::RemoteTabEntry> {
        self.scoped_snapshot
            .lock()
            .unwrap()
            .clone()
            .map(|s| s.tabs)
            .unwrap_or_default()
    }
    /// Version of the last scoped snapshot this state published (0 when
    /// none). `remote_access` stamps snapshots with it instead of a
    /// fixed constant so stale-snapshot checks downstream can tell.
    pub fn scoped_snapshot_version(&self) -> u64 {
        self.scoped_snapshot
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.version)
            .unwrap_or(0)
    }

    pub fn set_scoped_snapshot(&self, snap: TabSnapshot) {
        *self.scoped_snapshot.lock().unwrap() = Some(snap);
    }

    pub fn attach_device_store(&self, path: Option<PathBuf>) {
        *self.devices.lock().unwrap() = Arc::new(DeviceStore::load(path));
    }
}

/// What `--remote-serve` asked for. Unknown flags keep their defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(test)]
pub struct ServeOptions {
    pub enabled: bool,
    pub bind: RemoteBind,
    pub port: u16,
    /// The name a reverse proxy (a Cloudflare Tunnel) serves this at over
    /// HTTPS, e.g. `tyller.example.com`.
    pub public_host: Option<String>,
    /// HTTPS through `tailscale serve` (bind tailscale only); `--no-https`
    /// turns it off. HTTP/2 lifts the browser's six-connection cap.
    pub https: bool,
}

#[cfg(test)]
impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: RemoteBind::Loopback,
            port: DEFAULT_PORT,
            public_host: None,
            https: true,
        }
    }
}

#[cfg(test)]
fn bind_from(value: &str) -> Option<RemoteBind> {
    match value {
        "loopback" | "this-computer" | "127.0.0.1" | "::1" | "[::1]" => Some(RemoteBind::Loopback),
        "tailscale" => Some(RemoteBind::Tailscale),
        "all" | "lan" => Some(RemoteBind::All),
        _ => match value.parse::<std::net::Ipv4Addr>() {
            // Bare IP literal (React `--bind <ip>`): map by range only;
            // `server::bind` still owns the actual bind + LAN opt-in.
            Ok(ip) if ip.is_loopback() => Some(RemoteBind::Loopback),
            Ok(ip) if ip.octets()[0] == 100 && (64..=127u8).contains(&ip.octets()[1]) => {
                Some(RemoteBind::Tailscale)
            }
            _ => None,
        },
    }
}

/// A host name as a browser sends it: lowercase letters, digits, dots and
/// hyphens, without a scheme, port or path.
#[cfg(test)]
fn host_name_from(value: &str) -> Option<String> {
    let name = value.trim().trim_end_matches('.').to_ascii_lowercase();
    let valid = !name.is_empty()
        && name.len() <= 253
        && name
            .split('.')
            .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    valid.then_some(name)
}

/// `--remote-serve [--bind loopback|tailscale|all] [--port N]
/// [--public-host NAME] [--no-https]`, also accepting the `--flag=value` spelling.
#[cfg(test)]
pub fn parse_serve_args(args: impl IntoIterator<Item = String>) -> ServeOptions {
    let mut options = ServeOptions::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--remote-serve" {
            options.enabled = true;
        } else if arg == "--no-https" {
            options.https = false;
        } else if arg == "--https" {
            options.https = true;
        } else if arg == "--bind" {
            if let Some(bind) = args.next().as_deref().and_then(bind_from) {
                options.bind = bind;
            }
        } else if let Some(value) = arg.strip_prefix("--bind=") {
            if let Some(bind) = bind_from(value) {
                options.bind = bind;
            }
        } else if arg == "--port" {
            if let Some(port) = args.next().and_then(|value| value.parse().ok()) {
                options.port = port;
            }
        } else if let Some(port) = arg
            .strip_prefix("--port=")
            .and_then(|value| value.parse().ok())
        {
            options.port = port;
        } else if arg == "--public-host" {
            if let Some(name) = args.next().as_deref().and_then(host_name_from) {
                options.public_host = Some(name);
            }
        } else if let Some(name) = arg.strip_prefix("--public-host=").and_then(host_name_from) {
            options.public_host = Some(name);
        }
    }
    options
}

fn emit_status(app: &tauri::AppHandle, info: &RemoteAccessInfo) {
    let _ = app.emit("tyller:remote-access", info);
}

/// Turns remote access on. The listener only binds where the chosen policy
/// allows; binding every interface over plain HTTP needs `allowPlainLan`.
#[tauri::command]
#[specta::specta]
pub async fn remote_access_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, WebRemoteState>,
    bind: RemoteBind,
    port: Option<u16>,
    allow_plain_lan: Option<bool>,
    https: Option<bool>,
) -> Result<RemoteAccessInfo, String> {
    let _guard = state.startup.override_launch().await;
    start_listener(
        &app,
        &state,
        bind,
        port.unwrap_or(DEFAULT_PORT),
        allow_plain_lan.unwrap_or(false),
        https.unwrap_or(false),
        None,
    )
    .await
    .map_err(StartError::message)
}

#[tauri::command]
#[specta::specta]
pub async fn remote_access_stop(app: tauri::AppHandle) {
    let state = app.state::<WebRemoteState>();
    let _guard = state.startup.override_launch().await;
    if let Some(relay) = state.relay_sessions.lock().unwrap().take() {
        relay.close_all();
    }
    if let Some(transfers) = state.transfers.lock().unwrap().take() {
        transfers.uploads.clear_all();
    }
    if let Some(running) = state.running.lock().unwrap().take() {
        let _ = running.stop.send(true);
        // Only release a 443 mount this run claimed itself. An adopted
        // read-only proxy (and unrelated ports such as 18080) stay put.
        if running.serve_claimed {
            tauri::async_runtime::spawn(async {
                if let Err(error) = https::release().await {
                    log::warn!("could not remove the tailscale serve mount: {error}");
                }
            });
        }
    }
    let info = state.status();
    emit_status(&app, &info);
}

#[tauri::command]
#[specta::specta]
pub fn remote_access_status(state: tauri::State<'_, WebRemoteState>) -> RemoteAccessInfo {
    state.status()
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PairingInfo {
    pub code: String,
    /// The URL to open on the new device; the code rides the fragment.
    pub url: String,
    pub expires_in_sec: u64,
}

impl WebRemoteState {
    /// A one-time code, valid for ten minutes and five attempts. Remote
    /// access must be on: the URL points at the running listener.
    pub fn start_pairing(&self) -> Result<PairingInfo, String> {
        let url = self
            .running
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|running| running.urls.first().cloned())
            .ok_or("Turn remote access on first.")?;
        let code = self.pairing.start();
        Ok(PairingInfo {
            url: format!("{url}#pair={code}"),
            code,
            expires_in_sec: PAIRING_TTL.as_secs(),
        })
    }
}

#[tauri::command]
#[specta::specta]
pub fn remote_pairing_start(
    state: tauri::State<'_, WebRemoteState>,
) -> Result<PairingInfo, String> {
    state.start_pairing()
}

#[tauri::command]
#[specta::specta]
pub fn remote_devices_list(state: tauri::State<'_, WebRemoteState>) -> Vec<DeviceInfo> {
    state.devices().list()
}

/// Owner inventory: id, name, lastSeen, grant, grantEpoch, spaceIds.
/// Native-only, raw handler, no specta (bindings.ts stays byte-identical).
#[tauri::command]
pub fn remote_devices_inventory(
    state: tauri::State<'_, WebRemoteState>,
) -> Vec<DeviceInventoryEntry> {
    state.devices().inventory()
}

/// Only the desktop owner can grant orchestration actions for an assigned Space.
#[tauri::command]
pub fn remote_device_set_orchestration(
    state: tauri::State<'_, WebRemoteState>,
    id: String,
    expected_epoch: u64,
    space_id: String,
    grant: devices::OrchestrationGrant,
) -> Result<(), String> {
    state
        .devices()
        .set_orchestration_grant(&id, expected_epoch, &space_id, grant)
}

/// Owner-only CAS replacement of a device's spaces. Bumps epoch (kills older
/// scopes). Native-only, raw handler, no specta.
#[tauri::command]
pub fn remote_device_set_spaces(
    state: tauri::State<'_, WebRemoteState>,
    id: String,
    expected_epoch: u64,
    space_ids: Vec<String>,
    all_spaces: Option<bool>,
) -> Result<Assignment, String> {
    if all_spaces.unwrap_or_default() {
        return state.devices().assign_all(&id, expected_epoch);
    }
    state
        .devices()
        .assign_checked(&id, expected_epoch, space_ids.into_iter().collect())
}

#[tauri::command]
#[specta::specta]
pub fn remote_device_update(
    app: tauri::AppHandle,
    state: tauri::State<'_, WebRemoteState>,
    id: String,
    grant: Grant,
) -> Result<(), String> {
    let all_spaces = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .remote_inventory()?
        .into_iter()
        .map(|space| space.id)
        .collect();
    match state.devices().update_checked(&id, grant, &all_spaces) {
        Ok(true) => {
            if !grant.app {
                if let Some(relay) = state.relay_sessions() {
                    relay.close_for_device(&id);
                }
            }
            Ok(())
        }
        Ok(false) => Err("No such device.".into()),
        Err(error) => Err(error),
    }
}

#[tauri::command]
#[specta::specta]
pub fn remote_device_revoke(
    state: tauri::State<'_, WebRemoteState>,
    id: String,
) -> Result<(), String> {
    match state.devices().revoke_checked(&id) {
        Ok(true) => {
            if let Some(relay) = state.relay_sessions() {
                relay.close_for_device(&id);
            }
            Ok(())
        }
        Ok(false) => Err("No such device.".into()),
        Err(error) => Err(error),
    }
}

/// Forgets a window's tabs when it closes.
static HEADLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--remote-serve`: nobody sits at this machine, so a browser session takes
/// over the spaces the hidden main window holds.
pub fn set_headless(headless: bool) {
    HEADLESS.store(headless, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_headless() -> bool {
    HEADLESS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests;

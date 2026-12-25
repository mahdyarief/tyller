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

/// The port the Settings UI offers and the server uses when none is given.
pub const DEFAULT_PORT: u16 = 7681;

type RetireHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Everything remote access keeps while Tyller runs.
pub struct WebRemoteState {
    #[cfg(test)]
    pub(crate) tabs: Arc<TabRegistry>,
    pub(crate) running: Mutex<Option<Running>>,
    devices: Mutex<Arc<DeviceStore>>,
    pairing: Arc<Pairing>,
    relay_sessions: Mutex<Option<Arc<app::sessions::SessionManager>>>,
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
            running: Mutex::new(None),
            devices: Mutex::new(Arc::new(DeviceStore::memory())),
            pairing: Arc::new(Pairing::default()),
            relay_sessions: Mutex::new(None),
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

/// Asks Tailscale for this machine's name until it answers. `None` once the
/// listener stopped.
async fn learn_own_name<F>(
    ask: impl Fn() -> F,
    stopped: &mut watch::Receiver<bool>,
) -> Option<String>
where
    F: std::future::Future<Output = Result<String, String>>,
{
    let mut wait = Duration::from_secs(2);
    loop {
        tokio::select! {
            _ = stopped.changed() => return None,
            answer = ask() => match answer {
                Ok(name) => return Some(name),
                Err(error) => log::debug!("no Tailscale name yet: {error}"),
            },
        }
        tokio::select! {
            _ = stopped.changed() => return None,
            _ = tokio::time::sleep(wait) => {}
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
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
}

/// Starts (or restarts) the listener. Shared by the Settings command and the
/// `--remote-serve` flag, which has no window in front of it.
pub async fn start_listener(
    app: &tauri::AppHandle,
    state: &WebRemoteState,
    bind: RemoteBind,
    port: u16,
    allow_plain_lan: bool,
    https: bool,
    public_host: Option<String>,
) -> Result<RemoteAccessInfo, String> {
    // `tailscale serve` terminates TLS on 443 and proxies to the listener,
    // which this bind puts on the tailnet address, never on loopback.
    let https = https && bind == RemoteBind::Tailscale;
    if let Some(running) = state.running.lock().unwrap().as_ref() {
        if running.bind == bind
            && running.port == port
            && running.allow_plain_lan == allow_plain_lan
            && running.https == https
        {
            return Ok(running.info());
        }
    }
    let mut extra_names = Vec::new();
    let mut public_urls = None;
    let mut serve_claimed = false;
    let mut own_name = None;
    if https {
        let dns = https::magic_dns().await?;
        let ip = server::tailscale_ipv4()
            .ok_or_else(|| "No Tailscale address on this machine.".to_string())?;
        let target = format!("http://{ip}:{port}");
        let legacy = format!("http://127.0.0.1:{port}");
        match https::claim(&target, &dns, &[target.as_str(), legacy.as_str()]).await? {
            https::ClaimOutcome::Claimed => serve_claimed = true,
            https::ClaimOutcome::AdoptedReadOnly => {
                // Pre-existing verified 443 proxy: never modify or release
                // 443 (or any other port, e.g. an unrelated 18080 serve).
                serve_claimed = false;
            }
        }
        public_urls = Some(vec![format!("https://{dns}/monitor")]);
        own_name = Some(dns.clone());
        extra_names.push(dns);
    }
    // A reverse proxy in front (a Cloudflare Tunnel) asks for this name on 443.
    if let Some(name) = public_host {
        public_urls = Some(vec![format!("https://{name}/monitor")]);
        extra_names.push(name);
    }
    // Restarting: every existing stream ends with the old listener.
    if let Some(old) = state.running.lock().unwrap().take() {
        let _ = old.stop.send(true);
    }
    let bound = server::bind(bind, port, allow_plain_lan, extra_names, https).await?;
    let own = bound.hosts.own.clone();
    // A public address stands alone; otherwise the name joins the IP address.
    let show_name = public_urls.is_none();
    let urls = public_urls.unwrap_or(bound.urls);
    let (stop, stopped) = watch::channel(false);
    let viewers = Arc::new(AtomicUsize::new(0));
    let relay = Arc::new(app::sessions::SessionManager::new(Arc::new(
        app::sessions::AppRelayHost(app.clone()),
    )));
    if let Some(old_relay) = state.relay_sessions.lock().unwrap().replace(relay.clone()) {
        old_relay.close_all();
    }
    if let Some(hook) = state.retire_hook.lock().unwrap().clone() {
        relay.set_on_retired(hook);
    }
    app::sessions::spawn_reaper(relay.clone(), state.devices(), stopped.clone());
    let staging_base = app
        .path()
        .app_cache_dir()
        .map(|dir| dir.join("web-uploads"))
        .unwrap_or_else(|_| std::env::temp_dir().join("tyller-web-uploads"));
    let transfers = Arc::new(app::transfers::Transfers::new(
        Arc::new(app::upload::UploadState::new(
            staging_base,
            Arc::new(app::upload::AppTransferHost(app.clone())),
        )),
        Arc::new(app::download::DownloadGrants::default()),
    ));
    // A previous run may have left staging folders behind.
    transfers.uploads.clear_all();
    if let Some(old) = state.transfers.lock().unwrap().replace(transfers.clone()) {
        old.uploads.clear_all();
    }
    app::transfers::spawn_sweeper(transfers.clone(), state.devices(), stopped.clone());
    let deps = Deps {
        assets: Arc::new(server::BundledAssets(app.clone())),
        #[cfg(test)]
        tabs: state.tabs.clone(),
        hosts: bound.hosts.clone(),
        viewers: viewers.clone(),
        devices: state.devices(),
        pairing: state.pairing.clone(),
        sessions: Arc::new(stream::AppSessions(app.clone())),
        limits: Arc::new(stream::StreamLimits::default()),
        #[cfg(test)]
        events: Arc::new(server::tests::NoEvents),
        https,
        relay: Some(relay),
        schemes: Some(Arc::new(app::schemes::AppSchemeHandler(app.clone()))),
        ports: Some(Arc::new(app::proxy::AppPortAllowlist(app.clone()))),
        audit: Some(state.audit.clone()),
        rate_limit: Some(state.rate_limit.clone()),
        transfers: Some(transfers),
        access: state.access(),
        documents: state.documents.clone(),
        qa_pairing_code: if bind == RemoteBind::Loopback {
            server::qa_pairing_code_from_env()
        } else {
            None
        },
        qa_space_ids: if bind == RemoteBind::Loopback {
            server::qa_space_ids_from_env()
        } else {
            Default::default()
        },
    };
    // Disclosed QA fixture (Phase 4.3): seed the env-gated code when the
    // listener binds loopback. Never armed on a non-loopback bind.
    if let Some(code) = deps.qa_pairing_code.as_deref() {
        if state.pairing.seed(code) {
            log::info!("QA pairing code seeded for loopback listener");
        }
    }
    let running = Running {
        bind,
        port: bound.port,
        urls,
        allow_plain_lan,
        https,
        viewers,
        stop,
        serve_claimed,
        _serve: serve_claimed.then_some(()),
    };
    let info = running.info();
    let mut name_stopped = stopped.clone();
    tauri::async_runtime::spawn(server::accept_loop(bound.listener, deps, stopped));
    *state.running.lock().unwrap() = Some(running);
    if let Some(name) = own_name {
        own.set(&name);
    } else if bind != RemoteBind::Loopback {
        let app = app.clone();
        let port = bound.port;
        tauri::async_runtime::spawn(async move {
            let Some(name) = learn_own_name(https::magic_dns, &mut name_stopped).await else {
                return;
            };
            own.set(&name);
            if !show_name {
                return;
            }
            let state = app.state::<WebRemoteState>();
            let info = {
                let mut running = state.running.lock().unwrap();
                // Stopping happens under this lock: not stopped means ours.
                let Some(running) = running.as_mut().filter(|_| !*name_stopped.borrow()) else {
                    return;
                };
                running.urls.push(format!("http://{name}:{port}/monitor"));
                running.info()
            };
            emit_status(&app, &info);
        });
    }
    if is_headless() && !state.devices().has_full_access() {
        if let Some(url) = info.urls.first() {
            let code = state.pairing.start_full();
            // Lost the only full-access device? Its owner removes it from
            // remote-devices.json while Tyller is stopped, then restarts.
            println!(
                "Pair the first device: {url}#pair={code} (full access, once, 10 minutes)"
            );
        }
    }
    log::info!("remote access listening on port {}", info.port.unwrap_or(0));
    emit_status(app, &info);
    Ok(info)
}

#[tauri::command]
#[specta::specta]
pub fn remote_access_stop(app: tauri::AppHandle, state: tauri::State<'_, WebRemoteState>) {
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
    state.devices().set_orchestration_grant(&id, expected_epoch, &space_id, grant)
}

/// Owner-only CAS replacement of a device's spaces. Bumps epoch (kills older
/// scopes). Native-only, raw handler, no specta.
#[tauri::command]
pub fn remote_device_set_spaces(
    state: tauri::State<'_, WebRemoteState>,
    id: String,
    expected_epoch: u64,
    space_ids: Vec<String>,
) -> Result<Assignment, String> {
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
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn remote_serve_defaults_to_loopback_on_the_usual_port() {
        let options = parse_serve_args(args(&["--remote-serve"]));
        assert!(options.enabled);
        assert_eq!(options.bind, RemoteBind::Loopback);
        assert_eq!(options.port, DEFAULT_PORT);
        assert!(options.https);
        assert!(!parse_serve_args(args(&["--remote-serve", "--no-https"])).https);
    }

    #[test]
    fn the_bind_and_port_follow_the_flags() {
        let options = parse_serve_args(args(&[
            "--remote-serve",
            "--bind",
            "tailscale",
            "--port",
            "7681",
        ]));
        assert_eq!(options.bind, RemoteBind::Tailscale);
        assert_eq!(options.port, 7681);
        assert_eq!(options.port, DEFAULT_PORT);

        let dev = parse_serve_args(args(&[
            "--remote-serve",
            "--bind",
            "loopback",
            "--port",
            "18761",
        ]));
        assert_eq!(dev.bind, RemoteBind::Loopback);
        assert_eq!(dev.port, 18761);

        // Bare IP literals map by range; a LAN IP keeps the default bind.
        assert_eq!(
            parse_serve_args(args(&["--bind", "100.64.0.2"])).bind,
            RemoteBind::Tailscale
        );
        assert_eq!(
            parse_serve_args(args(&["--bind", "192.168.1.4"])).bind,
            RemoteBind::Loopback
        );

        let joined = parse_serve_args(args(&["--remote-serve", "--bind=all", "--port=9000"]));
        assert_eq!(joined.bind, RemoteBind::All);
        assert_eq!(joined.port, 9000);
    }

    #[test]
    fn a_public_host_is_a_bare_host_name() {
        let spaced = parse_serve_args(args(&["--public-host", "Tyller.Example.com."]));
        assert_eq!(spaced.public_host.as_deref(), Some("tyller.example.com"));
        let joined = parse_serve_args(args(&["--public-host=tyller.nimb.us.ci"]));
        assert_eq!(joined.public_host.as_deref(), Some("tyller.nimb.us.ci"));
        for bad in [
            "https://x.com",
            "x.com:443",
            "x.com/monitor",
            "-x.com",
            "a..b",
            "",
        ] {
            let options = parse_serve_args(args(&["--public-host", bad]));
            assert_eq!(options.public_host, None, "{bad}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_own_name_is_asked_for_until_tailscale_answers_or_the_listener_stops() {
        let asked = AtomicUsize::new(0);
        let (stop, mut stopped) = watch::channel(false);
        // Not ready twice, then slow.
        let name = learn_own_name(
            || async {
                if asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2 {
                    return Err("not running".to_string());
                }
                tokio::time::sleep(Duration::from_secs(20)).await;
                Ok("box.tail1.ts.net".to_string())
            },
            &mut stopped,
        )
        .await;
        assert_eq!(name.as_deref(), Some("box.tail1.ts.net"));
        assert_eq!(asked.into_inner(), 3);

        // No Tailscale: a stopped listener ends the asking.
        let (none, ()) = tokio::join!(
            learn_own_name(|| async { Err("no tailscale".to_string()) }, &mut stopped),
            async {
                tokio::time::sleep(Duration::from_secs(300)).await;
                let _ = stop.send(true);
            }
        );
        assert_eq!(none, None);
    }

    #[test]
    fn pairing_needs_a_running_listener() {
        let state = WebRemoteState::default();
        assert!(state.start_pairing().is_err());
    }

    #[test]
    fn a_missing_or_unknown_value_keeps_the_default() {
        let options = parse_serve_args(args(&["--bind", "carrier-pigeon", "--port", "many"]));
        assert!(!options.enabled);
        assert_eq!(options.bind, RemoteBind::Loopback);
        assert_eq!(options.port, DEFAULT_PORT);
    }
}

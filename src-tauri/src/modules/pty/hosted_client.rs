//! The app as a client of the local terminal host (React `hosted.rs`,
//! abdf861b): every new shell opens in `tyller-agent host`, found at its
//! default socket (`$XDG_RUNTIME_DIR/tyller/host-<identifier>.sock`) or
//! started from a copy of the agent (`host_install`), so shells outlive the
//! app. A host that cannot be reached leaves terminals in-process, said
//! once per run. Dropping the app's view of a shell detaches it; only an
//! explicit stop (`reap`) closes it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tyller_remote_protocol::client::RemoteWorkspace;
use tyller_remote_protocol::handshake::CAP_HOST_DETACHED;

use super::{host_install, hosted_ids, PtyState};

/// The `hostId` a pane target names when its shell lives in the host.
pub const HOSTED_HOST: &str = "tyller-host";

/// Also the id saved before the rename, so a restored pane finds its shell.
pub fn is_hosted(host_id: &str) -> bool {
    host_id == HOSTED_HOST || host_id == "terax-host"
}

/// No shells and no client for this long, and the host exits by itself.
const IDLE_EXIT: Duration = Duration::from_secs(600);

pub struct Config {
    pub spec: tyller_remote_protocol::host::start::StartSpec,
    pub version: String,
    #[cfg(unix)]
    pub sha256: Option<String>,
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static CONFIG: OnceLock<Config> = OnceLock::new();
static CONNECTION: Mutex<Option<Arc<RemoteWorkspace>>> = Mutex::new(None);
#[cfg(test)]
static TEST_INSTANCE: Mutex<Option<String>> = Mutex::new(None);
static SAID: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn lock_host_test() -> std::sync::MutexGuard<'static, ()> {
    tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Called from `setup`: discovery, start and attach need the app.
pub fn remember(app: &AppHandle) {
    let _ = APP.set(app.clone());
    start_host_hook_follower(app.clone());
}

fn config() -> Result<&'static Config, String> {
    if let Some(config) = CONFIG.get() {
        return Ok(config);
    }
    let app = APP.get().ok_or("the app is not set up yet")?;
    Ok(CONFIG.get_or_init(|| resolve(app)))
}

fn resolve(app: &AppHandle) -> Config {
    let socket = tyller_remote_protocol::host::runtime_dir()
        .join(format!("host-{}.sock", app.config().identifier));
    let version = env!("CARGO_PKG_VERSION").to_string();
    // A copy is only needed to start a host; finding a running one needs
    // none, so a missing agent fails at start, not at connect.
    let copy = app.path().app_data_dir().ok().and_then(|data| {
        let resources = app.path().resource_dir().ok();
        let source = host_install::source(
            resources.as_deref(),
            crate::modules::remote_agent::dev_root(),
        )?;
        host_install::ensure(&data, &version, &source)
            .inspect_err(|error| log::warn!("terminal host copy failed: {error}"))
            .ok()
    });
    let spec = tyller_remote_protocol::host::start::StartSpec {
        program: copy
            .as_ref()
            .map(|copy| copy.path.clone())
            .unwrap_or_else(|| PathBuf::from(host_install::binary_name())),
        log: Some(socket.with_file_name("host.log")),
        socket,
        idle_exit: IDLE_EXIT,
        app: std::env::current_exe().ok(),
    };
    Config {
        spec,
        version,
        #[cfg(unix)]
        sha256: copy.map(|copy| copy.sha256),
    }
}

/// The one connection to the host, started if nothing is listening.
pub(super) fn connection() -> Result<Arc<RemoteWorkspace>, String> {
    let slot = CONNECTION.lock().unwrap();
    if let Some(ws) = slot.as_ref().filter(|ws| !ws.is_closed()) {
        return Ok(ws.clone());
    }
    #[cfg(unix)]
    {
        let mut slot = slot;
        use tyller_remote_protocol::host::find;
        let config = config()?;
        let (ws, launched) =
            find::connect_workspace(&config.spec, find::WAIT, vec!["/".to_string()])
                .map_err(|error| format!("the terminal host did not answer: {error}"))?;
        if let Some(launched) = launched {
            record(config, launched);
        }
        let ws = Arc::new(ws);
        *slot = Some(ws.clone());
        Ok(ws)
    }
    #[cfg(not(unix))]
    {
        Err("the terminal host needs a Unix socket".into())
    }
}

/// Existing-host connection for reattach and detached controls. Unlike
/// `connection`, this path never starts or replaces the host service.
fn existing_connection() -> Result<Arc<RemoteWorkspace>, String> {
    let slot = CONNECTION.lock().unwrap();
    if let Some(ws) = slot.as_ref().filter(|ws| !ws.is_closed()) {
        return Ok(ws.clone());
    }
    #[cfg(unix)]
    {
        let mut slot = slot;
        let config = config()?;
        let ws = tyller_remote_protocol::host::find::connect_workspace_existing(
            &config.spec,
            vec!["/".to_string()],
        )
        .map_err(|error| format!("the existing terminal host did not answer: {error}"))?;
        let ws = Arc::new(ws);
        *slot = Some(ws.clone());
        Ok(ws)
    }
    #[cfg(not(unix))]
    {
        Err("the terminal host needs a Unix socket".into())
    }
}

#[cfg(unix)]
fn record(config: &Config, launched: tyller_remote_protocol::host::start::Launched) {
    use tyller_remote_protocol::host::start::Launched;
    let Some(data) = APP.get().and_then(|app| app.path().app_data_dir().ok()) else {
        return;
    };
    let (pid, unit) = match launched {
        Launched::Detached { pid } => (Some(pid), None),
        Launched::Systemd { unit } => (None, Some(unit)),
    };
    let sha = config.sha256.as_deref().unwrap_or_default();
    let started = host_install::started_for(&config.spec.socket, sha, pid, unit);
    if let Err(error) = host_install::record_started(&data, &config.version, &started) {
        log::warn!("terminal host started but not recorded: {error}");
    }
}

/// The host's PTY instance (from `control.json` beside its socket): saved
/// panes match on it, so a restart reattaches instead of spawning.
pub(crate) fn instance() -> Option<String> {
    #[cfg(test)]
    if let Some(instance) = TEST_INSTANCE.lock().unwrap().clone() {
        return Some(instance);
    }
    super::hosted::control_instance_at(&config().ok()?.spec.socket).ok()
}

/// Whether a hosted shell is what `pty_open` should try first.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Applies the persisted setting at startup. This only records the choice;
/// it never starts the host, so a disabled setting cannot create a socket.
pub fn apply_setting(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
}

/// Says once per run why a shell opened in-process instead.
pub(super) fn note_once(reason: &str) {
    if !SAID.swap(true, Ordering::SeqCst) {
        log::warn!("terminal host unavailable, using in-process terminals: {reason}");
    }
}

/// The shells the host holds open right now, as app ids, with its instance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostedShells {
    pub instance: String,
    pub ids: HashSet<u32>,
}

/// Connects (starting the host if needed) and lists its open shells.
pub(crate) fn open_shells() -> Result<HostedShells, String> {
    let ws = connection()?;
    let instance = instance().ok_or("the terminal host names no instance")?;
    let ids = ws
        .host_list()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|shell| shell.exit.is_none())
        .filter_map(|shell| hosted_ids::app_id(shell.id).ok())
        .collect();
    Ok(HostedShells { instance, ids })
}

/// What Settings shows about the terminal host.
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    pub running: bool,
    pub version: Option<String>,
    pub instance: Option<String>,
    pub shells: usize,
    pub reason: Option<String>,
}

/// A shell the host holds that no window is showing.
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DetachedActivity {
    Running,
    Unknown,
}

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Detached {
    pub id: u64,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub agent: Option<String>,
    pub started_ms: u64,
    pub instance: String,
    /// A hosted agent hook is the only evidence available here that a
    /// foreground tool is active. Absence of a hook does not prove idleness.
    pub activity: DetachedActivity,
}

#[derive(Clone, Debug, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DetachedSelection {
    pub id: u64,
    pub started_ms: u64,
    pub instance: String,
}

fn protected_hosted_ids() -> HashSet<u64> {
    APP.get()
        .map(|app| {
            app.state::<crate::modules::workspace_state::WorkspaceService>()
                .protected_hosted_ids()
        })
        .unwrap_or_default()
}

/// Turns hosted terminals on or off. On, it starts or finds the host now.
pub fn set_enabled(_state: &PtyState, on: bool) -> Result<Status, String> {
    if !on {
        ENABLED.store(false, Ordering::SeqCst);
        if let Some(ws) = CONNECTION.lock().unwrap().take() {
            drop(ws);
        }
        return Ok(status());
    }
    let ws = connection()?;
    let _ = ws.ping(Duration::from_secs(3));
    ENABLED.store(true, Ordering::SeqCst);
    SAID.store(false, Ordering::SeqCst);
    Ok(status())
}

#[cfg(not(unix))]
fn listening() -> bool {
    false
}

#[cfg(unix)]
/// Whether the host's socket answers right now, without starting it.
fn listening() -> bool {
    let Ok(config) = config() else {
        return false;
    };
    std::os::unix::net::UnixStream::connect(&config.spec.socket).is_ok()
}

pub fn status() -> Status {
    let enabled = self::enabled();
    let config = config().ok();
    let Some(config) = config else {
        return Status {
            enabled,
            running: false,
            version: None,
            instance: None,
            shells: 0,
            reason: Some("the terminal host is not in this build (its agent is missing)".into()),
        };
    };
    let running = listening();
    let shells = if running {
        connection()
            .and_then(|ws| ws.host_list().map_err(|e| e.to_string()))
            .map(|list| list.iter().filter(|pty| pty.exit.is_none()).count())
            .unwrap_or(0)
    } else {
        0
    };
    Status {
        enabled,
        running,
        version: Some(config.version.clone()),
        instance: instance(),
        shells,
        reason: None,
    }
}

/// Asks the host to end every shell it holds.
pub fn stop_all() -> Result<usize, String> {
    let ws = connection()?;
    let shells = ws.host_list().map_err(|e| e.to_string())?;
    let mut closed = 0;
    for shell in shells.iter().filter(|shell| shell.exit.is_none()) {
        if ws.pty_close(shell.id).is_ok() {
            closed += 1;
        }
    }
    Ok(closed)
}

/// Shells the host holds that no window of this app is showing.
pub fn detached(state: &PtyState) -> Vec<Detached> {
    let protected = protected_hosted_ids();
    let viewed: std::collections::HashSet<u64> = state
        .pty_ids()
        .into_iter()
        .filter_map(hosted_ids::wire_id)
        .collect();
    let Some(host_instance) = instance() else {
        return Vec::new();
    };
    existing_connection()
        .and_then(|ws| {
            if !ws.session().has(CAP_HOST_DETACHED) {
                return Err("terminal host does not support safe detached sessions".into());
            }
            ws.host_list().map_err(|e| e.to_string())
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|shell| {
            shell.exit.is_none()
                && shell.clients == 0
                && !viewed.contains(&shell.id)
                && !protected.contains(&shell.id)
        })
        .map(|shell| {
            let activity = if shell.agent.is_some() {
                DetachedActivity::Running
            } else {
                DetachedActivity::Unknown
            };
            Detached {
                id: shell.id,
                cwd: shell.cwd,
                title: shell.title,
                agent: shell.agent,
                started_ms: shell.started_ms,
                instance: host_instance.clone(),
                activity,
            }
        })
        .collect()
}

/// Stops a detached shell only after a fresh inventory confirms that it is
/// live, unobserved by every host client, and not attached in this process.
pub fn stop_detached(
    state: &PtyState,
    protected: &HashSet<u64>,
    id: u64,
    started_ms: u64,
    expected_instance: &str,
) -> Result<bool, String> {
    let ws = existing_connection()?;
    if !ws.session().has(CAP_HOST_DETACHED) {
        return Err("terminal host does not support safe detached sessions".into());
    }
    let viewed: HashSet<u64> = state
        .pty_ids()
        .into_iter()
        .filter_map(hosted_ids::wire_id)
        .collect();
    let list = ws.host_list().map_err(|e| e.to_string())?;
    let Some(shell) = list.iter().find(|shell| shell.id == id) else {
        return Ok(false);
    };
    if shell.started_ms != started_ms
        || shell.exit.is_some()
        || shell.clients != 0
        || viewed.contains(&id)
        || protected.contains(&id)
    {
        return Err("terminal is no longer detached or is in use".into());
    }
    if instance().as_deref() != Some(expected_instance) {
        return Err("terminal host identity changed".into());
    }
    ws.pty_close_detached(id, started_ms, expected_instance.to_owned())
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// The detached stop path is deliberately separate from the global host stop.
pub fn stop_all_detached(
    state: &PtyState,
    selected: Vec<DetachedSelection>,
) -> Result<usize, String> {
    let protected = protected_hosted_ids();
    let mut stopped = 0;
    for selection in selected {
        if stop_detached(
            state,
            &protected,
            selection.id,
            selection.started_ms,
            &selection.instance,
        )? {
            stopped += 1;
        }
    }
    Ok(stopped)
}

mod shells;
pub(crate) use shells::{attach, attach_detached, detach_all};
pub(super) use shells::{open, open_remote, Open};

mod hooks;
use hooks::start_host_hook_follower;
pub use hooks::{remember_host_decision, send_host_decision, take_host_decision};

#[tauri::command]
#[specta::specta]
pub fn host_status() -> Status {
    status()
}

#[tauri::command]
#[specta::specta]
pub fn host_set_enabled(
    state: tauri::State<'_, PtyState>,
    enabled: bool,
) -> Result<Status, String> {
    set_enabled(&state, enabled)
}

#[tauri::command]
#[specta::specta]
pub fn host_stop_all() -> Result<usize, String> {
    stop_all()
}

#[tauri::command]
#[specta::specta]
pub fn host_detached(state: tauri::State<'_, PtyState>) -> Vec<Detached> {
    detached(&state)
}

#[tauri::command]
#[specta::specta]
pub fn host_stop_detached(
    app: tauri::AppHandle,
    state: tauri::State<'_, PtyState>,
    id: u64,
    started_ms: u64,
    instance: String,
) -> Result<bool, String> {
    let protected = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .protected_hosted_ids();
    stop_detached(&state, &protected, id, started_ms, &instance)
}

#[tauri::command]
#[specta::specta]
pub fn host_stop_all_detached(
    state: tauri::State<'_, PtyState>,
    selected: Vec<DetachedSelection>,
) -> Result<usize, String> {
    stop_all_detached(&state, selected)
}

#[tauri::command]
#[specta::specta]
pub fn host_reattach_detached(
    webview: tauri::Webview,
    app: tauri::AppHandle,
    state: tauri::State<'_, PtyState>,
    id: u64,
    started_ms: u64,
    instance: String,
) -> Result<u32, String> {
    let caller = webview.label();
    if caller != "settings" && caller != "main" && crate::space_id_from_label(caller).is_none() {
        return Err("detached terminals can only be reattached from a desktop window".into());
    }
    app.state::<crate::modules::workspace_state::WorkspaceService>()
        .reattach_detached(&app, &state, caller, id, started_ms, &instance)
}

#[cfg(test)]
mod tests;

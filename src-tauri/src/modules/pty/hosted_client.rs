//! The app as a client of the local terminal host (React `hosted.rs`,
//! abdf861b): every new shell opens in `tyller-agent host`, found at its
//! default socket (`$XDG_RUNTIME_DIR/tyller/host-<identifier>.sock`) or
//! started from a copy of the agent (`host_install`), so shells outlive the
//! app. A host that cannot be reached leaves terminals in-process, said
//! once per run. Dropping the app's view of a shell detaches it; only an
//! explicit stop (`reap`) closes it.

use std::collections::HashSet;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use portable_pty::PtySize;
use tauri::{AppHandle, Manager};
use tyller_remote_protocol::client::RemoteWorkspace;
use tyller_remote_protocol::message::{PtyEvent as WireEvent, PtySpec};
use tyller_remote_protocol::handshake::CAP_HOST_DETACHED;

use super::{host_install, hosted_ids, hosted_session, session, PresentationClass, PtyState};
use crate::modules::control::ShellControlEnv;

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
    tests::SERIAL.lock().unwrap_or_else(|error| error.into_inner())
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
        ).map_err(|error| format!("the existing terminal host did not answer: {error}"))?;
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
        .map(|app| app.state::<crate::modules::workspace_state::WorkspaceService>().protected_hosted_ids())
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
    let Some(host_instance) = instance() else { return Vec::new() };
    existing_connection()
        .and_then(|ws| {
            if !ws.session().has(CAP_HOST_DETACHED) {
                return Err("terminal host does not support safe detached sessions".into());
            }
            ws.host_list().map_err(|e| e.to_string())
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|shell| shell.exit.is_none() && shell.clients == 0 && !viewed.contains(&shell.id) && !protected.contains(&shell.id))
        .map(|shell| {
            let activity = if shell.agent.is_some() { DetachedActivity::Running } else { DetachedActivity::Unknown };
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
pub fn stop_detached(state: &PtyState, protected: &HashSet<u64>, id: u64, started_ms: u64, expected_instance: &str) -> Result<bool, String> {
    let ws = existing_connection()?;
    if !ws.session().has(CAP_HOST_DETACHED) { return Err("terminal host does not support safe detached sessions".into()); }
    let viewed: HashSet<u64> = state.pty_ids().into_iter().filter_map(hosted_ids::wire_id).collect();
    let list = ws.host_list().map_err(|e| e.to_string())?;
    let Some(shell) = list.iter().find(|shell| shell.id == id) else { return Ok(false) };
    if shell.started_ms != started_ms || shell.exit.is_some() || shell.clients != 0 || viewed.contains(&id) || protected.contains(&id) {
        return Err("terminal is no longer detached or is in use".into());
    }
    if instance().as_deref() != Some(expected_instance) {
        return Err("terminal host identity changed".into());
    }
    ws.pty_close_detached(id, started_ms, expected_instance.to_owned()).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The detached stop path is deliberately separate from the global host stop.
pub fn stop_all_detached(state: &PtyState, selected: Vec<DetachedSelection>) -> Result<usize, String> {
    let protected = protected_hosted_ids();
    let mut stopped = 0;
    for selection in selected {
        if stop_detached(state, &protected, selection.id, selection.started_ms, &selection.instance)? { stopped += 1; }
    }
    Ok(stopped)
}

/// What a new hosted shell needs from `pty_open`.
pub(super) struct Open {
    pub app: AppHandle,
    pub owner: Arc<str>,
    pub class: PresentationClass,
    pub cols: u16,
    pub rows: u16,
    pub cwd: Option<String>,
    pub blocks: bool,
    pub shell: Option<String>,
    pub control: Option<ShellControlEnv>,
    pub colors: Option<super::TerminalColors>,
    pub pane_id: Option<u32>,
    pub tab_id: Option<u32>,
    pub native_vt: bool,
}

/// The variables a hosted shell gets for the app's control server: the
/// same ones `shell_init` sets on a local shell (React passed the host's
/// socket instead, which nothing in the app follows).
fn control_env(control: Option<&ShellControlEnv>) -> Vec<(String, String)> {
        let Some(control) = control else { return Vec::new(); };
    let Ok(config) = config() else { return Vec::new(); };
    let address = config.spec.socket.with_file_name("control.sock");
    let mut env = vec![
        ("TYLLER_CONTROL_ADDR".to_string(), address.to_string_lossy().into_owned()),
        ("TYLLER_CONTROL_TOKEN".to_string(), control.token.clone()),
        ("TYLLER_PANE_ID".to_string(), control.pane_id.to_string()),
    ];
    if let Some(cli) = &control.cli_path {
        env.push(("TYLLER_CLI".to_string(), cli.clone()));
    }
    if let Some(bin_dir) = &control.cli_bin_dir {
        let path = std::env::var_os("PATH");
        let paths = std::iter::once(bin_dir.clone())
            .chain(path.iter().flat_map(std::env::split_paths));
        if let Ok(path) = std::env::join_paths(paths) {
            env.push(("PATH".to_string(), path.to_string_lossy().into_owned()));
        }
    }
    env
}

/// Tells the host which pty a pane token belongs to, over its control socket.
#[cfg(unix)]
fn grant(wire: u64, token: &str) {
    let Ok(config) = config() else {
        return;
    };
    let descriptor_path = config.spec.socket.with_file_name("control.json");
    let Ok(bytes) = std::fs::read(&descriptor_path) else {
        return;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return;
    };
    let Some(host_token) = body.get("token").and_then(|value| value.as_str()) else {
        return;
    };
    let address = config.spec.socket.with_file_name("control.sock");
    use std::io::Write;
    let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&address) else {
        return;
    };
    let request = serde_json::json!({
        "protocol": 1,
        "id": "grant",
        "token": host_token,
        "method": "grant",
        "params": { "pty": wire, "token": token },
    });
    let _ = stream.write_all(format!("{request}\n").as_bytes());
    let _ = stream.flush();
}

/// Opens a shell in the host and runs it through the app's session, like
/// a local one. The host mints the id: `pending` (the local id `pty_open`
/// reserved) is re-keyed to the hosted app id, which is returned.
pub(super) fn open_remote(state:&PtyState,id:u32,host:&tyller_workspace_core::env::SshHost, request:Open)->Result<u32,String>{
    let registry=crate::modules::remote::registry::global().ok_or("SSH unavailable")?;
    let lease=registry.lease(host).ok_or("SSH disconnected")?;
    let ws=&lease.client;
    let command=match request.shell.filter(|s| !s.is_empty()){
        Some(path) if ws.shells().map_err(|e|e.to_string())?.contains(&path)=>Some(vec![path]),
        Some(_)=>return Err("Shell unavailable on this SSH host".into()),
        None=>None,
    };
    let (wire,program,events)=ws.pty_open(PtySpec{cwd:request.cwd,cols:request.cols,rows:request.rows,command,env:vec![],blocks:request.blocks}).map_err(|e|e.to_string())?;
    let result=(||{
        if !registry.is_current(&lease){return Err("SSH connection changed".into())}
        let mut owner=session::app_host(id,request.app,request.owner,state.hub.clone(),request.class,request.cols,request.rows,request.blocks,request.colors,request.pane_id,request.tab_id,request.native_vt)?;
        let size=PtySize{cols:request.cols,rows:request.rows,pixel_width:0,pixel_height:0};
        owner.local_host=None;
        let mut parts=hosted_session::parts(ws.clone(),wire,events,Vec::new(),size,program);
        parts.hosted=false;
        session::run(owner,parts,None).map(|_|id)
    })();
    if result.is_err(){let _=ws.pty_close(wire);}
    result
}

pub(super) fn open(state: &PtyState, pending: u32, request: Open) -> Result<u32, String> {
    let ws = connection()?;
    let (wire, program, events) = ws
        .pty_open(PtySpec {
            cwd: request.cwd,
            cols: request.cols,
            rows: request.rows,
            command: request.shell.map(|shell| vec![shell]),
            env: control_env(request.control.as_ref()),
            blocks: request.blocks,
        })
        .map_err(|error| format!("the terminal host did not open a shell: {error}"))?;
    #[cfg(unix)]
    if let Some(control) = &request.control {
        grant(wire, &control.token);
    }
    let id = match hosted_ids::app_id(wire) {
        Ok(id) => id,
        Err(error) => {
            let _ = ws.pty_close(wire);
            return Err(error);
        }
    };
    let size = PtySize {
        cols: request.cols,
        rows: request.rows,
        pixel_width: 0,
        pixel_height: 0,
    };
    let host = session::app_host(
        id,
        request.app,
        request.owner,
        state.hub.clone(),
        request.class,
        request.cols,
        request.rows,
        request.blocks,
        request.colors,
        request.pane_id,
        request.tab_id,
        request.native_vt,
    )
    .inspect_err(|_| {
        let _ = ws.pty_close(wire);
    })?;
    if let Err(error) = state.rekey_open(pending, id) {
        let _ = ws.pty_close(wire);
        return Err(error);
    }
    if let Err(error) = session::run(
        host,
        hosted_session::parts(ws.clone(), wire, events, Vec::new(), size, program),
        None,
    ) {
        let _ = ws.pty_close(wire);
        // Hand the reservation back so the in-process fallback can use it.
        let _ = state.rekey_open(id, pending);
        return Err(error);
    }
    log::info!("pty opened in the terminal host id={id} wire={wire}");
    Ok(id)
}

/// Joins a shell the host already owns, from its replay log, as `owner`'s
/// terminal for `pane_id`. Already joined: nothing to do.
pub(crate) fn attach(
    state: &PtyState,
    app: &AppHandle,
    owner: &str,
    id: u32,
    pane_id: Option<u32>,
    tab_id: Option<u32>,
    blocks: bool,
) -> Result<(), String> {
    attach_inner(state, app, owner, id, (pane_id, tab_id), blocks, None)
}

pub(crate) fn attach_detached(
    state: &PtyState,
    app: &AppHandle,
    owner: &str,
    id: u32,
    target: (Option<u32>, Option<u32>),
    blocks: bool,
    identity: (u64, &str),
) -> Result<(), String> {
    let was_attached = state.session_handle(id).is_some();
    let result = attach_inner(state, app, owner, id, target, blocks, Some(identity));
    if result.is_err() && !was_attached {
        state.discard_hosted_session(id);
    }
    result
}

fn attach_inner(
    state: &PtyState,
    app: &AppHandle,
    owner: &str,
    id: u32,
    (pane_id, tab_id): (Option<u32>, Option<u32>),
    blocks: bool,
    detached_identity: Option<(u64, &str)>,
) -> Result<(), String> {
    let wire =
        hosted_ids::wire_id(id).ok_or_else(|| format!("terminal {id} is not a hosted terminal"))?;
    if state.session_handle(id).is_some() {
        return if detached_identity.is_some() { Err("terminal is already attached in this app".into()) } else { Ok(()) };
    }
    let ws = if detached_identity.is_some() { existing_connection()? } else { connection()? };
    if detached_identity.is_some() && !ws.session().has(CAP_HOST_DETACHED) {
        return Err("terminal host does not support safe detached sessions".into());
    }
    let owner: Arc<str> = Arc::from(owner);
    state.begin_open(id, owner.clone(), || true)?;
    let events = match ws.pty_attach_events(wire) {
        Ok(events) => events,
        Err(error) => {
            state.cancel_open(id);
            return Err(format!("the terminal host did not attach terminal {id}: {error}"));
        }
    };
    let attached = match detached_identity {
        Some((started_ms, instance)) => ws.pty_attach_detached(wire, started_ms, instance.to_owned(), 0),
        None => ws.pty_attach(wire, 0),
    };
    let snapshot = match attached {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let _ = ws.pty_detach(wire);
            state.cancel_open(id);
            return Err(format!("the terminal host did not replay terminal {id}: {error}"));
        }
    };
    let first: Vec<u8> = snapshot
        .events
        .iter()
        .filter_map(|event| match event {
            WireEvent::Output { bytes } => Some(bytes.as_slice()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat();
    let _ = ws.pty_credit(wire, first.len() as u64);
    // The host dropped the front of its log, maybe inside a sequence.
    let first = match snapshot.truncated {
        true => first[super::queue::safe_start(&first)..].to_vec(),
        false => first,
    };
    let host = session::app_host(
        id,
        app.clone(),
        owner,
        state.hub.clone(),
        PresentationClass::default(),
        snapshot.cols,
        snapshot.rows,
        blocks,
        None,
        pane_id,
        tab_id,
        cfg!(feature = "native-vt"),
    );
    let size = PtySize {
        cols: snapshot.cols,
        rows: snapshot.rows,
        pixel_width: 0,
        pixel_height: 0,
    };
    let result = match host {
        // The parts' child detaches when the run fails; without them, say so here.
        Err(error) => {
            let _ = ws.pty_detach(wire);
            Err(error)
        }
        Ok(host) => session::run(
            host,
            hosted_session::parts(
                ws.clone(),
                wire,
                events,
                first,
                size,
                super::shell_init::detect_shell_name(),
            ),
            None,
        ),
    };
    state.cancel_open(id);
    result?;
    log::info!("pty attached in the terminal host id={id} wire={wire}");
    Ok(())
}

/// Lets go of every hosted shell this process shows, without ending any:
/// they keep running in the host for the next start.
pub(crate) fn detach_all(state: &PtyState) {
    let Some(ws) = CONNECTION.lock().unwrap().clone() else {
        return;
    };
    for id in state.pty_ids() {
        if let Some(wire) = hosted_ids::wire_id(id) {
            let _ = ws.pty_detach(wire);
        }
    }
}

/// Follows the terminal host's control socket so hook events from hosted
/// shells are displayed in the running app, mirroring the in-process path.
static HOST_HOOK_FOLLOWER_STARTED: AtomicBool = AtomicBool::new(false);

fn start_host_hook_follower(app: AppHandle) {
    if HOST_HOOK_FOLLOWER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("tyller-hosted-hook-follower".into())
        .spawn(move || loop {
            if let Err(error) = follow_host_hooks(&app) {
                log::debug!("hosted hook follower: {error}");
            }
            std::thread::sleep(Duration::from_secs(1));
        });
}

#[cfg(unix)]
fn follow_host_hooks(app: &AppHandle) -> Result<(), String> {
    use serde_json::Value;
    use std::os::unix::net::UnixStream;

    let config = config()?;
    let descriptor_path = config.spec.socket.with_file_name("control.json");
    let bytes = std::fs::read(&descriptor_path)
        .map_err(|error| format!("read host control descriptor: {error}"))?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse host control descriptor: {error}"))?;
    let host_token = body
        .get("token")
        .and_then(Value::as_str)
        .ok_or("host control descriptor has no token")?;
    let control_socket = config.spec.socket.with_file_name("control.sock");

    let stream = UnixStream::connect(&control_socket)
        .map_err(|error| format!("connect host control socket: {error}"))?;
    let mut writer = stream
        .try_clone()
        .map_err(|error| format!("clone host control stream: {error}"))?;
    let request = serde_json::json!({
        "protocol": 1,
        "id": "follow",
        "token": host_token,
        "method": "follow",
    });
    writeln!(writer, "{}", request).map_err(|error| format!("write follow request: {error}"))?;
    writer
        .flush()
        .map_err(|error| format!("flush follow request: {error}"))?;

    let mut reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|error| format!("clone host control reader: {error}"))?,
    );
    let mut first = String::new();
    reader
        .read_line(&mut first)
        .map_err(|error| format!("read follow reply: {error}"))?;
    let reply: Value = serde_json::from_str(&first)
        .map_err(|error| format!("parse follow reply: {error}"))?;
    if reply.get("ok") != Some(&serde_json::Value::Bool(true)) {
        return Err("host control refused the follower".to_string());
    }

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Err("host control follower reached end of stream".to_string()),
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                let Some(wire) = value.get("pty").and_then(Value::as_u64) else {
                    continue;
                };
                if let Some(id) = value.get("public_id").and_then(Value::as_str) {
                    let Ok(pty)=hosted_ids::app_id(wire) else {continue;};
                    let id=id.to_string();
                    let app=app.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let response=crate::modules::control::hosted_public(&app, pty, &id, value);
                        if let Ok(result)=serde_json::to_value(response){send_host_result(&id,&result);}
                    });
                    continue;
                }
                let Some(event) = value.get("event").cloned() else {
                    continue;
                };
                let decision_id = value
                    .get("decision_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let Ok(app_id) = super::hosted_ids::app_id(wire) else {
                    continue;
                };
                crate::modules::agent_events::handle_hosted(app, app_id, event, decision_id);
            }
            Err(error) => return Err(format!("read hosted hook event: {error}")),
        }
    }
}

#[cfg(not(unix))]
fn follow_host_hooks(_app: &AppHandle) -> Result<(), String> {
    Err("hosted hook follower needs a Unix socket".to_string())
}

/// Maps an in-app broker request id to the host control decision id.
static HOST_DECISIONS: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> =
    std::sync::Mutex::new(None);

fn host_decisions() -> std::sync::MutexGuard<'static, Option<std::collections::HashMap<String, String>>> {
    let mut guard = HOST_DECISIONS.lock().unwrap();
    if guard.is_none() {
        *guard = Some(std::collections::HashMap::new());
    }
    guard
}

pub fn remember_host_decision(broker_id: String, host_id: String) {
    host_decisions().as_mut().unwrap().insert(broker_id, host_id);
}

pub fn take_host_decision(broker_id: &str) -> Option<String> {
    host_decisions().as_mut().unwrap().remove(broker_id)
}

#[cfg(not(unix))]
pub fn send_host_decision(_host_id: &str, _decision: &tyller_control_protocol::hook::HookDecision) {}

#[cfg(unix)]
pub fn send_host_decision(host_id: &str, decision: &tyller_control_protocol::hook::HookDecision) {
    // Remove any broker mapping that pointed at this host id.
    {
        let mut guard = host_decisions();
        if let Some(map) = guard.as_mut() {
            map.retain(|_, value| value != host_id);
        }
    }
    if let Ok(result)=serde_json::to_value(decision){send_host_result(host_id,&result);}
}

#[cfg(unix)]
fn send_host_result(host_id:&str, decision:&serde_json::Value){
    let Ok(config) = config() else {
        return;
    };
    let descriptor_path = config.spec.socket.with_file_name("control.json");
    let Ok(bytes) = std::fs::read(&descriptor_path) else {
        return;
    };
    let Ok(body): Result<serde_json::Value, _> = serde_json::from_slice(&bytes) else {
        return;
    };
    let Some(host_token) = body.get("token").and_then(serde_json::Value::as_str) else {
        return;
    };
    let control_socket = config.spec.socket.with_file_name("control.sock");
    let Ok(stream) = std::os::unix::net::UnixStream::connect(&control_socket) else {
        return;
    };
    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let request = serde_json::json!({
        "protocol": 1,
        "id": "decision",
        "token": host_token,
        "method": "decision",
        "params": {
            "id": host_id,
            "decision": decision,
        },
    });
    use std::io::Write;
    let _ = writeln!(writer, "{}", request);
    let _ = writer.flush();
}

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
pub fn host_stop_detached(app: tauri::AppHandle, state: tauri::State<'_, PtyState>, id: u64, started_ms: u64, instance: String) -> Result<bool, String> {
    let protected = app.state::<crate::modules::workspace_state::WorkspaceService>().protected_hosted_ids();
    stop_detached(&state, &protected, id, started_ms, &instance)
}

#[tauri::command]
#[specta::specta]
pub fn host_stop_all_detached(state: tauri::State<'_, PtyState>, selected: Vec<DetachedSelection>) -> Result<usize, String> {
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
mod tests {
    use super::*;

    /// `ENABLED` and `CONFIG` are process-wide.
    pub(super) static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn set_enabled_false_returns_disabled() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let state = PtyState::default();
        let status = set_enabled(&state, false).expect("disable must not fail");
        assert!(!status.enabled);
        assert!(!enabled());
    }

    #[test]
    fn apply_setting_records_choice_without_socket() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // Disabled setting must never create a socket or start a host.
        apply_setting(false);
        assert!(!enabled());
        apply_setting(true);
        assert!(enabled());
        apply_setting(false);
        assert!(!enabled());
    }

    #[test]
    fn host_status_without_config_reports_unavailable() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // When no app/config is present, status must not panic.
        let status = status();
        // Either a real config resolved earlier or the unavailable reason.
        if status.reason.is_some() {
            assert!(!status.running);
            assert_eq!(status.shells, 0);
        }
    }

    #[test]
    fn detached_without_connection_is_empty() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let state = PtyState::default();
        assert!(detached(&state).is_empty());
    }

    #[test]
    fn set_enabled_on_with_temp_socket_fails_closed() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // Point CONFIG at a socket that no host answers; enabling must fail
        // and leave `enabled()` false.
        let dir = tempfile::tempdir().expect("tempdir");
        let socket = dir.path().join("host.sock");
        let config = Config {
            spec: tyller_remote_protocol::host::start::StartSpec {
                program: dir.path().join("no-such-agent"),
                log: None,
                socket: socket.clone(),
                idle_exit: Duration::from_secs(30),
                app: None,
            },
            version: "test".into(),
            #[cfg(unix)]
            sha256: None,
        };
        let _ = CONFIG.set(config);
        let state = PtyState::default();
        let result = set_enabled(&state, true);
        assert!(result.is_err(), "enabling against a dead socket must fail");
        assert!(!enabled(), "a failed start leaves terminals in-process");
        // status reflects not running
        let st = status();
        assert!(!st.running);
    }

    fn wire_info(id: u64, started_ms: u64) -> tyller_remote_protocol::message::PtyInfo {
        tyller_remote_protocol::message::PtyInfo {
            id,
            started_ms,
            cwd: Some("/work".into()),
            title: Some("shell".into()),
            agent: None,
            exit: None,
            clients: 0,
            cols: 80,
            rows: 24,
        }
    }

    struct FakeAgent {
        from_client: std::io::PipeReader,
        to_client: std::io::PipeWriter,
    }

    impl FakeAgent {
        fn recv(&mut self) -> tyller_remote_protocol::message::Envelope {
            use tyller_remote_protocol::frame::{read_frame, MAX_FRAME};
            let frame = read_frame(&mut self.from_client, MAX_FRAME)
                .expect("client frame")
                .expect("client frame present");
            tyller_remote_protocol::message::decode(&frame).expect("client envelope")
        }

        fn send(&mut self, envelope: &tyller_remote_protocol::message::Envelope) {
            use tyller_remote_protocol::frame::{write_frame, MAX_FRAME};
            write_frame(
                &mut self.to_client,
                &tyller_remote_protocol::message::encode(envelope).expect("envelope"),
                MAX_FRAME,
            )
            .expect("agent frame");
        }

        fn request(&mut self) -> (u64, tyller_remote_protocol::message::Call) {
            match self.recv() {
                tyller_remote_protocol::message::Envelope::Request { id, call } => (id, call),
                other => panic!("expected a request, got {other:?}"),
            }
        }

        fn reply(&mut self, id: u64, reply: tyller_remote_protocol::message::Reply) {
            self.send(&tyller_remote_protocol::message::Envelope::Response {
                id,
                result: Ok(reply),
            });
        }
    }

    fn fake_remote_ws(
        script: impl FnOnce(&mut FakeAgent) + Send + 'static,
    ) -> (Arc<RemoteWorkspace>, std::thread::JoinHandle<()>) {
        use std::io;
        use tyller_remote_protocol::client::Options;
        use tyller_remote_protocol::frame::{read_frame, write_frame, MAX_FRAME};
        use tyller_remote_protocol::handshake::{
            Hello, CAP_HOST, CAP_HOST_DETACHED, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY,
            CAP_WORKSPACE,
        };
        use tyller_remote_protocol::message::{decode, encode, Call, Envelope, Reply};

        let caps = [
            CAP_WORKSPACE,
            CAP_PTY,
            CAP_HOST,
            CAP_HOST_DETACHED,
            CAP_HOST_REPLAY,
            CAP_HOST_EXIT_MEMORY,
        ];
        let (client_read, mut agent_write) = io::pipe().unwrap();
        let (mut agent_read, client_write) = io::pipe().unwrap();
        let caps_vec: Vec<String> = caps.iter().map(|cap| cap.to_string()).collect();
        let join = std::thread::spawn(move || {
            let hello = match decode(
                &read_frame(&mut agent_read, MAX_FRAME)
                    .expect("hello frame")
                    .expect("hello frame present"),
            )
            .expect("hello")
            {
                Envelope::Hello(hello) => hello,
                other => panic!("expected Hello, got {other:?}"),
            };
            let mut reply = Hello::local(
                "fake-host",
                "0.0.0-test",
                &caps_vec.iter().map(String::as_str).collect::<Vec<_>>(),
            );
            reply.protocol = hello.protocol;
            write_frame(&mut agent_write, &encode(&Envelope::Hello(reply)).expect("envelope"), MAX_FRAME)
                .unwrap();
            match decode(
                &read_frame(&mut agent_read, MAX_FRAME)
                    .expect("setroots frame")
                    .expect("setroots frame present"),
            )
            .expect("setroots")
            {
                Envelope::Request { id, call: Call::SetRoots { .. } } => {
                    write_frame(
                        &mut agent_write,
                        &encode(&Envelope::Response { id, result: Ok(Reply::Unit) }).expect("envelope"),
                        MAX_FRAME,
                    )
                    .unwrap();
                }
                other => panic!("expected SetRoots, got {other:?}"),
            }
            let mut agent = FakeAgent { from_client: agent_read, to_client: agent_write };
            script(&mut agent);
        });
        let options = Options {
            connect_timeout: Duration::from_secs(5),
            call_timeout: Duration::from_secs(5),
            ..Options::default()
        };
        let ws = RemoteWorkspace::connect(
            client_read,
            client_write,
            tyller_workspace_core::env::WorkspaceEnv::Local,
            vec!["/".to_string()],
            options,
        )
        .expect("negotiate");
        (Arc::new(ws), join)
    }

    #[test]
    fn detached_lists_host_shell_and_stop_detached_closes_exact_identity() {
        use tyller_remote_protocol::message::{Call, Reply};
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        *CONNECTION.lock().unwrap() = None;
        *TEST_INSTANCE.lock().unwrap() = None;
        let shell = wire_info(7, 1234);
        let expected = shell.clone();
        let (ws, join) = fake_remote_ws(move |agent| {
            let (id, call) = agent.request();
            assert!(matches!(call, Call::HostList));
            agent.reply(id, Reply::HostPtys(vec![expected.clone()]));
            let (id, call) = agent.request();
            assert!(matches!(call, Call::HostList));
            agent.reply(id, Reply::HostPtys(vec![expected.clone()]));
            let (id, call) = agent.request();
            match call {
                Call::PtyCloseDetached { id: shell_id, started_ms, instance } => {
                    assert_eq!((shell_id, started_ms, instance), (7, 1234, "inst-test".to_string()));
                }
                other => panic!("expected PtyCloseDetached, got {other:?}"),
            }
            agent.reply(id, Reply::Unit);
        });
        *CONNECTION.lock().unwrap() = Some(ws);
        *TEST_INSTANCE.lock().unwrap() = Some("inst-test".into());
        let state = PtyState::default();
        let listed = detached(&state);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, 7);
        assert_eq!(listed[0].started_ms, 1234);
        let protected = HashSet::new();
        assert!(stop_detached(&state, &protected, 7, 1234, "inst-test").unwrap());
        let _ = CONNECTION.lock().unwrap().take();
        *TEST_INSTANCE.lock().unwrap() = None;
        join.join().unwrap();
    }

    #[test]
    fn stop_detached_refuses_a_protected_shell() {
        use tyller_remote_protocol::message::{Call, Reply};
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        *CONNECTION.lock().unwrap() = None;
        *TEST_INSTANCE.lock().unwrap() = None;
        let shell = wire_info(7, 1234);
        let expected = shell.clone();
        let (ws, join) = fake_remote_ws(move |agent| {
            let (id, call) = agent.request();
            assert!(matches!(call, Call::HostList));
            agent.reply(id, Reply::HostPtys(vec![expected.clone()]));
        });
        *CONNECTION.lock().unwrap() = Some(ws);
        *TEST_INSTANCE.lock().unwrap() = Some("inst-test".into());
        let state = PtyState::default();
        let protected: HashSet<u64> = [7].into_iter().collect();
        let err = stop_detached(&state, &protected, 7, 1234, "inst-test").unwrap_err();
        assert!(err.contains("no longer detached or is in use"), "{err}");
        let _ = CONNECTION.lock().unwrap().take();
        *TEST_INSTANCE.lock().unwrap() = None;
        join.join().unwrap();
    }
}

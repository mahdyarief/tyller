use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::{Emitter, Manager};
use tyller_control_protocol::askpass::{
    classify, AskpassParams, AskpassQuestion, ASKPASS_WAIT, ENV_ASKPASS, METHOD_ASKPASS,
};
use tyller_control_protocol::{
    ControlDescriptor, ControlRequest, ControlResponse, FrontendRequest, FrontendResponse,
    OpenParams, MAX_MESSAGE_BYTES, METHODS, METHOD_CAPABILITIES, METHOD_HOOK, METHOD_IDENTIFY,
    METHOD_OPEN, METHOD_PING, METHOD_REMOTE_ASSIGN, METHOD_REMOTE_INVENTORY, PROTOCOL_VERSION,
    SERVER_RESPONSE_ID,
};

use crate::modules::agent_events::{self, AgentHost, HookState, TauriAgentHost};
use crate::modules::state_stream::StateStream;
use crate::modules::web_remote::WebRemoteState;
use crate::modules::workspace_state::WorkspaceService;
use crate::modules::{fs, workspace};

const CONTROL_EVENT: &str = "tyller:control-request";
const FRONTEND_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(7);
const MAX_PENDING_REQUESTS: usize = 32;
const MAX_CONNECTIONS: usize = 32;
const LISTENER_STACK_BYTES: usize = 256 * 1024;
const REQUEST_STACK_BYTES: usize = 512 * 1024;
const STALE_LAUNCHER_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_ASKPASS_PROMPT: usize = 8 * 1024;

#[derive(Clone)]
struct RuntimeInfo {
    address: String,
    token: String,
    descriptor_path: PathBuf,
    cli_path: Option<PathBuf>,
    launcher_dir: Option<PathBuf>,
}

const RECENT_HOOK_IDS: usize = 4096;

/// One `ssh` process allowed to ask its questions, and those it is asking.
struct AskpassEntry {
    host: String,
    pending: HashSet<String>,
}

struct PaneCredential {
    token: String,
    pty_id: u32,
    seen: HashSet<String>,
    order: VecDeque<String>,
}

struct PendingRequest {
    sender: SyncSender<FrontendResponse>,
    /// Set when an `/app` page must answer instead of a desktop window.
    page: Option<page::PageCall>,
}

struct ControlCore {
    runtime: OnceLock<RuntimeInfo>,
    frontend_ready: AtomicBool,
    shutting_down: AtomicBool,
    active_connections: AtomicUsize,
    pending: Mutex<HashMap<String, PendingRequest>>,
    hooks: HookState,
    panes: Mutex<HashMap<u32, Vec<PaneCredential>>>,
    /// Last contact through a public operation, by pty instance.
    contacts: Mutex<HashMap<u32, u64>>,
    starting: Mutex<HashSet<String>>,
    started: Condvar,
    /// By token; see `AskpassGrant`.
    askpass: Mutex<HashMap<String, AskpassEntry>>,
}

#[derive(Clone)]
pub struct ControlState(Arc<ControlCore>);

impl Default for ControlState {
    fn default() -> Self {
        Self(Arc::new(ControlCore {
            runtime: OnceLock::new(),
            frontend_ready: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            active_connections: AtomicUsize::new(0),
            pending: Mutex::new(HashMap::new()),
            hooks: HookState::default(),
            panes: Mutex::new(HashMap::new()),
            contacts: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashSet::new()),
            started: Condvar::new(),
            askpass: Mutex::new(HashMap::new()),
        }))
    }
}

#[derive(Clone)]
pub struct ShellControlEnv {
    pub address: String,
    pub token: String,
    pub pane_id: u32,
    pub cli_path: Option<String>,
    pub cli_bin_dir: Option<PathBuf>,
}

/// Lets a terminal's hooks report without its token: good for `METHOD_HOOK` and
/// nothing else, and the token cannot be read back from it. CommandCode removes
/// every variable with TOKEN in its name before it runs a hook.
pub(crate) fn hook_key(token: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(format!("tyller-hook:{token}")))
}

/// Whether the request carries `token`, or, for a hook, the key made from it.
fn carries(request: &ControlRequest, token: &str) -> bool {
    constant_time_eq(request.token.as_bytes(), token.as_bytes())
        || request.method == METHOD_HOOK
            && constant_time_eq(request.token.as_bytes(), hook_key(token).as_bytes())
}

pub struct PendingShell {
    state: ControlState,
    token: String,
}

impl Drop for PendingShell {
    fn drop(&mut self) {
        self.state
            .0
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.token);
        self.state.0.started.notify_all();
    }
}

/// Lets one `ssh` process ask its questions (passwords, host keys) in Tyller,
/// with a token of its own that is good for nothing else. Dropping the
/// grant, when the connection attempt ends, revokes the token and gives up
/// any question still open.
pub struct AskpassGrant {
    state: ControlState,
    token: String,
    env: Vec<(OsString, OsString)>,
}

impl AskpassGrant {
    /// The environment for `ssh`: `tyller-cli` as its askpass program, used
    /// even without a terminal (OpenSSH 8.4+).
    pub fn env(&self) -> &[(OsString, OsString)] {
        &self.env
    }
}

impl Drop for AskpassGrant {
    fn drop(&mut self) {
        let entry = self
            .state
            .0
            .askpass
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.token);
        if let Some(entry) = entry {
            let mut pending = self.state.0.pending.lock().unwrap_or_else(|e| e.into_inner());
            for id in entry.pending {
                pending.remove(&id);
            }
        }
    }
}

impl ControlState {
    /// `None` when there is no control server or no bundled CLI to answer.
    pub fn askpass_grant(&self, host: &str) -> Option<AskpassGrant> {
        if self.0.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        let runtime = self.0.runtime.get()?;
        let cli = runtime.cli_path.clone()?;
        let token = generate_token().ok()?;
        self.0
            .askpass
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                token.clone(),
                AskpassEntry {
                    host: host.to_string(),
                    pending: HashSet::new(),
                },
            );
        let env = vec![
            ("SSH_ASKPASS".into(), cli.into_os_string()),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            (ENV_ASKPASS.into(), "1".into()),
            ("TYLLER_CONTROL_ADDR".into(), runtime.address.clone().into()),
            ("TYLLER_CONTROL_TOKEN".into(), token.clone().into()),
        ];
        Some(AskpassGrant {
            state: self.clone(),
            token,
            env,
        })
    }

    pub fn cli_path(&self) -> Option<String> {
        if self.0.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        let runtime = self.0.runtime.get()?;
        runtime.cli_path.as_ref().map(fs::to_canon)
    }

    pub fn shell_env(&self, pane_id: u32) -> Option<ShellControlEnv> {
        if self.0.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        let runtime = self.0.runtime.get()?;
        if self.0.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        Some(ShellControlEnv {
            address: runtime.address.clone(),
            token: generate_token().ok()?,
            pane_id,
            cli_path: runtime.cli_path.as_ref().map(fs::to_canon),
            cli_bin_dir: runtime.launcher_dir.clone(),
        })
    }

    pub fn pending_shell(&self, env: &ShellControlEnv) -> PendingShell {
        self.0
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(env.token.clone());
        PendingShell {
            state: self.clone(),
            token: env.token.clone(),
        }
    }

    pub fn activate_shell(&self, env: &ShellControlEnv, pty_id: u32, host: &dyn AgentHost) {
        let mut panes = self.0.panes.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.shutting_down.load(Ordering::Acquire) {
            return;
        }
        // Pending spawns have no registered credential yet. Prune closed and
        // superseded generations when another terminal becomes live.
        let mut dropped = Vec::new();
        panes.retain(|pane, credentials| {
            credentials.retain(|credential| {
                let keep = host.pane(*pane, Some(credential.pty_id)).is_some();
                if !keep {
                    dropped.push(credential.pty_id);
                }
                keep
            });
            !credentials.is_empty()
        });
        if !dropped.is_empty() {
            self.0
                .contacts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|pty, _| !dropped.contains(pty));
        }
        if host.pane(env.pane_id, Some(pty_id)).is_some() {
            let credentials = panes.entry(env.pane_id).or_default();
            credentials.retain(|credential| credential.pty_id != pty_id);
            credentials.push(PaneCredential {
                token: env.token.clone(),
                pty_id,
                seen: HashSet::new(),
                order: VecDeque::new(),
            });
        }
    }

    /// Records a pane's contact after its credential was accepted; returns the
    /// previous time for the panel hook.
    pub(crate) fn record_contact(&self, pty: u32) -> Option<u64> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.0
            .contacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pty, now)
    }

    #[cfg(test)]
    pub(crate) fn contact_at(&self, pty: u32) -> Option<u64> {
        self.0
            .contacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&pty)
            .copied()
    }

    pub(crate) fn contacts(&self) -> HashMap<u32, u64> {
        self.0
            .contacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn hooks(&self) -> &HookState {
        &self.0.hooks
    }

    pub fn shutdown(&self) {
        self.0.shutting_down.store(true, Ordering::Release);
        self.0.frontend_ready.store(false, Ordering::Release);
        self.0.hooks.broker.reset_all();
        self.0
            .panes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.0
            .contacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.0
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.0.started.notify_all();
        if let Some(runtime) = self.0.runtime.get() {
            remove_own_descriptor(&runtime.descriptor_path, &runtime.token);
            if let Some(dir) = &runtime.launcher_dir {
                remove_launcher_dir(dir);
            }
        }
    }

    fn release_connection(&self) {
        self.0.active_connections.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn start(app: tauri::AppHandle, state: ControlState) -> Result<(), String> {
    if state.0.runtime.get().is_some() {
        return Err("control server already initialized".to_string());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("bind local control socket: {error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("read local control address: {error}"))?
        .to_string();
    let token = generate_token()?;
    let descriptor_path = descriptor_path()?;
    sweep_stale_launcher_dirs(&descriptor_path);
    let cli_path = find_bundled_cli();
    let launcher_dir = cli_path.as_deref().and_then(|cli_path| {
        match prepare_cli_launcher(&descriptor_path, cli_path) {
            Ok(dir) => Some(dir),
            Err(error) => {
                log::warn!("could not prepare tyller CLI launcher: {error}");
                None
            }
        }
    });

    let descriptor = ControlDescriptor {
        protocol: PROTOCOL_VERSION,
        address: address.clone(),
        token: token.clone(),
        pid: std::process::id(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    if let Err(error) = write_descriptor(&descriptor_path, &descriptor) {
        if let Some(dir) = &launcher_dir {
            remove_launcher_dir(dir);
        }
        return Err(error);
    }

    if let Err(runtime) = state.0.runtime.set(RuntimeInfo {
        address,
        token,
        descriptor_path,
        cli_path: cli_path.clone(),
        launcher_dir,
    }) {
        remove_own_descriptor(&runtime.descriptor_path, &runtime.token);
        if let Some(dir) = &runtime.launcher_dir {
            remove_launcher_dir(dir);
        }
        return Err("control server already initialized".to_string());
    }

    if cli_path.is_none() {
        log::warn!("bundled tyller-cli executable not found; shell alias disabled");
    }

    let listener_state = state.clone();
    if let Err(error) = thread::Builder::new()
        .name("tyller-control-listener".into())
        .stack_size(LISTENER_STACK_BYTES)
        .spawn(move || accept_loop(listener, app, listener_state))
    {
        state.shutdown();
        return Err(format!("spawn control listener: {error}"));
    }
    Ok(())
}

fn accept_loop(listener: TcpListener, app: tauri::AppHandle, state: ControlState) {
    for incoming in listener.incoming() {
        if state.0.shutting_down.load(Ordering::Acquire) {
            break;
        }
        let stream = match incoming {
            Ok(stream) => stream,
            Err(error) => {
                if !state.0.shutting_down.load(Ordering::Acquire) {
                    log::warn!("control socket accept failed: {error}");
                }
                continue;
            }
        };

        if state.0.active_connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
            state.release_connection();
            let mut stream = stream;
            let response = ControlResponse::failure(
                SERVER_RESPONSE_ID,
                "server_busy",
                "too many concurrent control requests",
            );
            let _ = write_response(&mut stream, &response);
            continue;
        }

        let app = app.clone();
        let request_state = state.clone();
        if let Err(error) = thread::Builder::new()
            .name("tyller-control-request".into())
            .stack_size(REQUEST_STACK_BYTES)
            .spawn(move || {
                let _guard = ConnectionGuard(request_state.clone());
                handle_connection(stream, &app, &request_state);
            })
        {
            state.release_connection();
            log::warn!("could not spawn control request thread: {error}");
        }
    }
}

struct ConnectionGuard(ControlState);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.release_connection();
    }
}

fn handle_connection(mut stream: TcpStream, app: &tauri::AppHandle, state: &ControlState) {
    serve_connection(&mut stream, state, &TauriAgentHost(app), |request| {
        route_request(request, app, state)
    });
}

/// Reads one request and answers it. Hooks are served here, off the UI path,
/// because they may hold the connection while a decision is pending.
fn serve_connection(
    stream: &mut TcpStream,
    state: &ControlState,
    host: &dyn AgentHost,
    route: impl FnOnce(ControlRequest) -> ControlResponse,
) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let request = match read_request(&mut BufReader::new(&mut *stream)) {
        Ok(request) => request,
        Err(error) => {
            let _ = write_response(
                stream,
                &ControlResponse::failure(error.response_id, error.code, error.message),
            );
            return;
        }
    };
    let response = if request.method == METHOD_HOOK {
        match authenticate(&request, state, host) {
            Ok(Some(pty_id)) => {
                agent_events::handle_bound(stream, &request, state.hooks(), host, pty_id)
            }
            Ok(None) => unreachable!("hook authentication requires a pane credential"),
            Err(response) => response,
        }
    } else {
        route(request)
    };
    let _ = write_response(stream, &response);
}

struct ReadRequestError {
    response_id: String,
    code: &'static str,
    message: String,
}

fn read_request(reader: &mut impl BufRead) -> Result<ControlRequest, ReadRequestError> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((MAX_MESSAGE_BYTES + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| ReadRequestError {
            response_id: SERVER_RESPONSE_ID.to_string(),
            code: "io_error",
            message: format!("read request: {error}"),
        })?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(ReadRequestError {
            response_id: SERVER_RESPONSE_ID.to_string(),
            code: "message_too_large",
            message: format!("request exceeds {MAX_MESSAGE_BYTES} bytes"),
        });
    }
    if bytes.last() != Some(&b'\n') {
        return Err(ReadRequestError {
            response_id: SERVER_RESPONSE_ID.to_string(),
            code: "invalid_request",
            message: "request must end with a newline".to_string(),
        });
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|error| ReadRequestError {
        response_id: SERVER_RESPONSE_ID.to_string(),
        code: "invalid_json",
        message: format!("invalid request JSON: {error}"),
    })?;
    let response_id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| valid_request_id(id))
        .unwrap_or(SERVER_RESPONSE_ID)
        .to_string();
    serde_json::from_value(value).map_err(|error| ReadRequestError {
        response_id,
        code: "invalid_json",
        message: format!("invalid request JSON: {error}"),
    })
}

fn authenticate(
    request: &ControlRequest,
    state: &ControlState,
    host: &dyn AgentHost,
) -> Result<Option<u32>, ControlResponse> {
    if !valid_request_id(&request.id) {
        return Err(ControlResponse::failure(
            SERVER_RESPONSE_ID,
            "invalid_request",
            "request id must be 1-128 safe ASCII characters",
        ));
    }
    if request.protocol != PROTOCOL_VERSION {
        return Err(ControlResponse::failure(
            request.id.clone(),
            "unsupported_protocol",
            format!(
                "protocol {} is unsupported; expected {PROTOCOL_VERSION}",
                request.protocol
            ),
        ));
    }
    let Some(runtime) = state.0.runtime.get() else {
        return Err(ControlResponse::failure(
            request.id.clone(),
            "server_unavailable",
            "control server is not initialized",
        ));
    };
    let unauthorized = || {
        ControlResponse::failure(
            request.id.clone(),
            "unauthorized",
            "invalid or expired control credential",
        )
    };
    if state.0.shutting_down.load(Ordering::Acquire) {
        return Err(unauthorized());
    }
    if constant_time_eq(request.token.as_bytes(), runtime.token.as_bytes()) {
        return if request.method == METHOD_HOOK {
            Err(unauthorized())
        } else {
            Ok(None)
        };
    }
    // Shell startup files may call the CLI before spawn returns. Wait for
    // publication (or failed-spawn cleanup), without admitting a pending token.
    let starting = state.0.starting.lock().unwrap_or_else(|e| e.into_inner());
    let (starting, timeout) = state
        .0
        .started
        .wait_timeout_while(starting, FRONTEND_TIMEOUT, |tokens| {
            tokens.iter().any(|token| carries(request, token))
        })
        .unwrap_or_else(|e| e.into_inner());
    if timeout.timed_out() && starting.iter().any(|token| carries(request, token)) {
        return Err(ControlResponse::failure(
            request.id.clone(),
            "server_unavailable",
            "terminal is still starting",
        ));
    }
    drop(starting);
    if state.0.shutting_down.load(Ordering::Acquire) {
        return Err(unauthorized());
    }
    let pane = request.caller.pane_id.ok_or_else(unauthorized)?;
    let mut panes = state.0.panes.lock().unwrap_or_else(|e| e.into_inner());
    if !METHODS.contains(&request.method.as_str()) {
        return Err(unauthorized());
    }
    let credentials = panes.get_mut(&pane).ok_or_else(unauthorized)?;
    let index = credentials
        .iter()
        .position(|credential| carries(request, &credential.token))
        .ok_or_else(unauthorized)?;
    let credential = &mut credentials[index];
    if host.pane(pane, Some(credential.pty_id)).is_none() {
        let gone = credentials.swap_remove(index).pty_id;
        drop(panes);
        state
            .0
            .contacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&gone);
        return Err(unauthorized());
    }
    let pty_id = credential.pty_id;
    if request.method == METHOD_HOOK {
        if !credential.seen.insert(request.id.clone()) {
            return Err(ControlResponse::failure(
                request.id.clone(),
                "duplicate_request",
                "hook request was already handled",
            ));
        }
        credential.order.push_back(request.id.clone());
        if credential.order.len() > RECENT_HOOK_IDS {
            if let Some(oldest) = credential.order.pop_front() {
                credential.seen.remove(&oldest);
            }
        }
    } else {
        drop(panes);
        state.record_contact(pty_id);
    }
    Ok(Some(pty_id))
}

/// The pane a hosted pty belongs to; accepting it also records contact.
#[cfg(unix)]
fn hosted_pane(ptys: &crate::modules::pty::PtyState, state: &ControlState, pty: u32) -> Option<u32> {
    let pane_id = ptys.session_handle(pty)?.pane_id?;
    state.record_contact(pty);
    Some(pane_id)
}

#[cfg(unix)]
pub(crate) fn hosted_public(app:&tauri::AppHandle, pty:u32, id:&str, mut envelope:Value)->ControlResponse {
    let Some(pane_id)=hosted_pane(&app.state::<crate::modules::pty::PtyState>(), &app.state::<ControlState>(), pty) else {
        return ControlResponse::failure(id,"no_context","Terminal is not attached");
    };
    crate::modules::workspace_state::worker_host::contact_changed(app, pty);
    let request=ControlRequest {
        protocol:PROTOCOL_VERSION,id:id.into(),token:String::new(),
        method:String::new(),params:envelope["args"].take(),
        caller:tyller_control_protocol::CallerContext{pane_id:Some(pane_id)},
    };
    match envelope["operation"].as_str(){
        Some("capabilities")=>ControlResponse::success(id,json!({"protocol":PROTOCOL_VERSION,"host":true,"public_ops":public::operations(app,&request,Some(pty))})),
        Some("public.call")=>public::dispatch(request,app,&app.state::<ControlState>(),Some(pty)),
        _=>ControlResponse::failure(id,"unsupported","Invalid public request")
    }
}

pub(crate) mod page;
mod public;
fn route_request(
    mut request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
) -> ControlResponse {
    if request.method == METHOD_ASKPASS {
        return askpass_request(request, state, app);
    }
    let credential = match authenticate(&request, state, &TauriAgentHost(app)) {
        Ok(credential) => credential,
        Err(response) => return response,
    };
    if let Some(pty_id) = credential {
        if request.method != METHOD_HOOK {
            crate::modules::workspace_state::worker_host::contact_changed(app, pty_id);
        }
    }

    match request.method.as_str() {
        METHOD_REMOTE_INVENTORY | METHOD_REMOTE_ASSIGN => {
            if let Err(response) = require_remote_owner(credential, &request.id) {
                return response;
            }
            match local_remote_admin(&request, app) {
                Ok(result) => ControlResponse::success(request.id, result),
                Err((code, message)) => ControlResponse::failure(request.id, code, message),
            }
        }
        METHOD_PING => ControlResponse::success(
            request.id,
            json!({
                "pong": true,
                "app_version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
            }),
        ),
        METHOD_CAPABILITIES => ControlResponse::success(
            request.id.clone(),
            json!({
                "app_version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
                "methods": METHODS,
                "public_ops": public::operations(app, &request, credential),
            }),
        ),
        "public.call" => public::dispatch(request, app, state, credential),
        METHOD_IDENTIFY => forward_to_frontend(request, app, state),
        METHOD_OPEN => {
            let params: OpenParams = match serde_json::from_value(request.params.clone()) {
                Ok(params) => params,
                Err(error) => {
                    return ControlResponse::failure(
                        request.id,
                        "invalid_params",
                        format!("invalid open parameters: {error}"),
                    );
                }
            };
            match validate_open_params(params, app) {
                Ok(params) => match serde_json::to_value(params) {
                    Ok(params) => {
                        request.params = params;
                        forward_to_frontend(request, app, state)
                    }
                    Err(error) => ControlResponse::failure(
                        request.id,
                        "internal_error",
                        format!("serialize open parameters: {error}"),
                    ),
                },
                Err((code, message)) => ControlResponse::failure(request.id, code, message),
            }
        }
        _ => ControlResponse::failure(request.id, "unknown_method", "unknown control method"),
    }
}

/// Remote device administration is owner-only: the runtime control descriptor
/// authenticates as `Ok(None)`, while pane/hook credentials authenticate as
/// `Ok(Some(pty_id))` and must never mint scopes.
fn require_remote_owner(
    credential: Option<u32>,
    request_id: &str,
) -> Result<(), ControlResponse> {
    match credential {
        None => Ok(()),
        Some(_) => Err(ControlResponse::failure(
            request_id,
            "forbidden",
            "remote administration requires the local owner descriptor credential",
        )),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoteAssignParams {
    device_id: String,
    expected_epoch: u64,
    space_ids: Vec<String>,
}

fn local_remote_admin(
    request: &ControlRequest,
    app: &tauri::AppHandle,
) -> Result<Value, (String, String)> {
    let state = app.try_state::<WebRemoteState>().ok_or_else(|| {
        (
            "internal_error".to_string(),
            "remote access state is unavailable".to_string(),
        )
    })?;
    match request.method.as_str() {
        METHOD_REMOTE_INVENTORY => {
            let devices = state.devices().inventory();
            let spaces = app
                .try_state::<WorkspaceService>()
                .ok_or_else(|| {
                    (
                        "workspace_unavailable".to_string(),
                        "workspace service is unavailable".to_string(),
                    )
                })?
                .remote_inventory()
                .map_err(|message| ("workspace_unavailable".to_string(), message))?;
            let spaces: Vec<Value> = spaces
                .iter()
                .map(|space| {
                    json!({
                        "id": space.id,
                        "name": space.name,
                        "root": space.root,
                    })
                })
                .collect();
            Ok(json!({ "devices": devices, "spaces": spaces }))
        }
        METHOD_REMOTE_ASSIGN => {
            let params: RemoteAssignParams =
                serde_json::from_value(request.params.clone()).map_err(|error| {
                    (
                        "invalid_params".to_string(),
                        format!("invalid remote.assign parameters: {error}"),
                    )
                })?;
            if params.device_id.trim().is_empty() {
                return Err((
                    "invalid_params".to_string(),
                    "deviceId must not be blank".to_string(),
                ));
            }
            let store = state.devices();
            if !store.inventory().iter().any(|device| device.id == params.device_id) {
                return Err((
                    "unknown_device".to_string(),
                    format!("no paired device has id {}", params.device_id),
                ));
            }
            for space in &params.space_ids {
                if space.trim().is_empty() {
                    return Err((
                        "invalid_params".to_string(),
                        "spaceIds must not contain blank IDs".to_string(),
                    ));
                }
            }
            let live = app
                .try_state::<WorkspaceService>()
                .ok_or_else(|| {
                    (
                        "workspace_unavailable".to_string(),
                        "workspace service is unavailable".to_string(),
                    )
                })?
                .remote_inventory()
                .map_err(|message| ("workspace_unavailable".to_string(), message))?;
            let live_ids: HashSet<&str> =
                live.iter().map(|space| space.id.as_str()).collect();
            let mut requested = BTreeSet::new();
            for space in params.space_ids {
                if !live_ids.contains(space.as_str()) {
                    return Err((
                        "unknown_space".to_string(),
                        format!("no live space has id {space}"),
                    ));
                }
                requested.insert(space);
            }
            let assignment = store
                .assign_checked(&params.device_id, params.expected_epoch, requested)
                .map_err(|error| match error.split_once(": ") {
                    Some((code, message))
                        if matches!(
                            code,
                            "unknown_device"
                                | "stale_epoch"
                                | "persist_failed"
                                | "epoch_exhausted"
                                | "invalid_params"
                        ) =>
                    {
                        (code.to_string(), message.to_string())
                    }
                    _ => ("invalid_params".to_string(), error),
                })?;
            if assignment.grant_epoch != params.expected_epoch {
                state.documents.invalidate_device(&params.device_id);
                if let Some(relay) = state.relay_sessions() {
                    relay.close_for_device(&params.device_id);
                }
            }
            serde_json::to_value(assignment)
                .map_err(|error| ("internal_error".to_string(), error.to_string()))
        }
        _ => Err((
            "unknown_method".to_string(),
            "unknown remote administration method".to_string(),
        )),
    }
}

fn validate_open_params(
    params: OpenParams,
    app: &tauri::AppHandle,
) -> Result<OpenParams, (&'static str, String)> {
    let (mut params, canonical) = normalize_open_target(params)?;
    let registry = app
        .try_state::<workspace::WorkspaceRegistry>()
        .ok_or_else(|| {
            (
                "internal_error",
                "workspace registry is unavailable".to_string(),
            )
        })?;
    require_authorized_open_target(&registry, &canonical)?;
    params.path = fs::to_canon(canonical);
    Ok(params)
}

fn require_authorized_open_target(
    registry: &workspace::WorkspaceRegistry,
    canonical: &Path,
) -> Result<(), (&'static str, String)> {
    if !registry.is_authorized(canonical) {
        return Err((
            "path_not_accessible",
            format!(
                "path is outside the authorized workspace: {}",
                canonical.display()
            ),
        ));
    }
    Ok(())
}

fn normalize_open_target(
    params: OpenParams,
) -> Result<(OpenParams, PathBuf), (&'static str, String)> {
    if params.path.is_empty() || params.path.len() > 16 * 1024 {
        return Err((
            "invalid_params",
            "path must contain 1-16384 bytes".to_string(),
        ));
    }
    if params.line == Some(0) || params.column == Some(0) {
        return Err((
            "invalid_params",
            "line and column are one-based and must be greater than zero".to_string(),
        ));
    }
    let canonical = std::fs::canonicalize(&params.path)
        .map_err(|error| ("path_not_found", format!("cannot open path: {error}")))?;
    let metadata = std::fs::metadata(&canonical)
        .map_err(|error| ("path_not_found", format!("cannot stat path: {error}")))?;
    if !metadata.is_file() {
        return Err((
            "not_a_file",
            format!("path is not a regular file: {}", canonical.display()),
        ));
    }
    Ok((params, canonical))
}

fn forward_to_frontend(
    request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
) -> ControlResponse {
    forward_to_frontend_with_timeout(request, app, state, FRONTEND_TIMEOUT)
}

fn forward_to_frontend_with_timeout(
    request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
    timeout: Duration,
) -> ControlResponse {
    let context =
        match crate::modules::workspace_state::control_context(app, request.caller.pane_id) {
            Ok(context) => context,
            Err(error) => return ControlResponse::failure(request.id, "frontend_not_ready", error),
        };

    forward_in_context(request, app, state, timeout, context)
}

fn forward_in_context(
    request: ControlRequest, app: &tauri::AppHandle, state: &ControlState,
    timeout: Duration, mut context: crate::modules::workspace_state::ControlContext,
) -> ControlResponse {
    #[derive(Clone, serde::Serialize)]
    struct UiRequest {
        #[serde(flatten)]
        request: FrontendRequest,
        context: crate::modules::workspace_state::ControlContext,
    }

    let id = request.id;
    let pane = request.caller.pane_id;
    let frontend = FrontendRequest {
        id: id.clone(),
        method: request.method,
        params: request.params,
        caller: request.caller,
    };
    match page::origin(app, pane, &context) {
        Ok(None) => {}
        Ok(Some(client)) => {
            context.window_id = client.label.clone();
            let payload = json!(UiRequest { request: frontend, context: context.clone() });
            let (handle, target) = (app.clone(), client.clone());
            let call = page::PageCall {
                client,
                payload,
                claimed: false,
                still: Arc::new(move || page::unchanged(&handle, pane, &context, &target)),
            };
            return page::ask(state, id, call, timeout, &|| {
                app.state::<StateStream>().touch_remote_topic(page::TOPIC);
            });
        }
        Err(code) => {
            return ControlResponse::failure(id, code, "The page showing this terminal is unavailable")
        }
    }

    if !state.0.frontend_ready.load(Ordering::Acquire) {
        return ControlResponse::failure(
            id,
            "frontend_not_ready",
            "Tyller is still restoring its workspace; try again shortly",
        );
    }
    let receiver = match park(state, &id, None) {
        Ok(receiver) => receiver,
        Err(response) => return *response,
    };
    let window = context.window_id.clone();
    if let Err(error) = app.emit_to(window, CONTROL_EVENT, UiRequest { request: frontend, context }) {
        state
            .0
            .pending
            .lock()
            .expect("control pending poisoned")
            .remove(&id);
        return ControlResponse::failure(
            id,
            "frontend_unavailable",
            format!("could not reach Tyller UI: {error}"),
        );
    }
    settle(state, id, receiver, timeout)
}

fn park(
    state: &ControlState,
    id: &str,
    page: Option<page::PageCall>,
) -> Result<Receiver<FrontendResponse>, Box<ControlResponse>> {
    let mut pending = state.0.pending.lock().expect("control pending poisoned");
    if pending.len() >= MAX_PENDING_REQUESTS {
        return Err(Box::new(ControlResponse::failure(
            id,
            "server_busy",
            "too many pending frontend requests",
        )));
    }
    if pending.contains_key(id) {
        return Err(Box::new(ControlResponse::failure(
            id,
            "duplicate_id",
            "request id is already pending",
        )));
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    pending.insert(id.to_owned(), PendingRequest { sender, page });
    Ok(receiver)
}

fn settle(
    state: &ControlState,
    id: String,
    receiver: Receiver<FrontendResponse>,
    timeout: Duration,
) -> ControlResponse {
    match receiver.recv_timeout(timeout) {
        Ok(response) if response.ok => {
            ControlResponse::success(id, response.result.unwrap_or(Value::Null))
        }
        Ok(response) => {
            let error = response.error.unwrap_or_else(|| {
                tyller_control_protocol::ControlError::new(
                    "frontend_error",
                    "frontend request failed",
                )
            });
            ControlResponse::failure(id, error.code, error.message)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            state
                .0
                .pending
                .lock()
                .expect("control pending poisoned")
                .remove(&id);
            ControlResponse::failure(id, "frontend_timeout", "Tyller UI did not respond in time")
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => ControlResponse::failure(
            id,
            "frontend_unavailable",
            "Tyller UI response channel closed",
        ),
    }
}

fn askpass_request(
    request: ControlRequest,
    state: &ControlState,
    app: &tauri::AppHandle,
) -> ControlResponse {
    if !valid_request_id(&request.id)
        || request.protocol != PROTOCOL_VERSION
        || state.0.runtime.get().is_none()
        || state.0.shutting_down.load(Ordering::Acquire)
    {
        return ControlResponse::failure(
            request.id,
            "unauthorized",
            "invalid or expired askpass credential",
        );
    }
    let (grant, host) = {
        let entries = state.0.askpass.lock().unwrap_or_else(|e| e.into_inner());
        let Some((token, entry)) = entries
            .iter()
            .find(|(token, _)| constant_time_eq(token.as_bytes(), request.token.as_bytes()))
        else {
            return ControlResponse::failure(
                request.id,
                "unauthorized",
                "invalid or expired askpass credential",
            );
        };
        (token.clone(), entry.host.clone())
    };
    let params: AskpassParams = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            return ControlResponse::failure(
                request.id,
                "invalid_params",
                format!("invalid askpass parameters: {error}"),
            );
        }
    };
    if params.prompt.len() > MAX_ASKPASS_PROMPT {
        return ControlResponse::failure(
            request.id,
            "invalid_params",
            "askpass prompt is too long",
        );
    }
    let id = request.id;
    {
        let mut entries = state.0.askpass.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.get_mut(&grant) else {
            return ControlResponse::failure(
                id,
                "unauthorized",
                "invalid or expired askpass credential",
            );
        };
        if !entry.pending.insert(id.clone()) {
            return ControlResponse::failure(id, "duplicate_id", "request id is already pending");
        }
    }
    let kind = classify(&params.prompt, params.hint.as_deref());
    let forwarded = ControlRequest {
        protocol: request.protocol,
        id: id.clone(),
        token: request.token,
        method: METHOD_ASKPASS.to_string(),
        params: serde_json::to_value(AskpassQuestion {
            host,
            prompt: params.prompt,
            kind,
        })
        .expect("askpass question serializes"),
        caller: Default::default(),
    };
    let response = forward_to_frontend_with_timeout(forwarded, app, state, ASKPASS_WAIT);
    if let Some(entry) = state
        .0
        .askpass
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(&grant)
    {
        entry.pending.remove(&id);
    }
    response
}

#[tauri::command]
#[specta::specta]
pub fn control_frontend_ready(state: tauri::State<'_, ControlState>, ready: bool) {
    state.0.frontend_ready.store(ready, Ordering::Release);
}

#[tauri::command]
#[specta::specta]
pub fn control_respond(
    state: tauri::State<'_, ControlState>,
    request_id: String,
    response: FrontendResponse,
) -> bool {
    let mut pending = state.0.pending.lock().expect("control pending poisoned");
    if pending.get(&request_id).is_none_or(|entry| entry.page.is_some()) {
        return false;
    }
    pending
        .remove(&request_id)
        .is_some_and(|entry| entry.sender.send(response).is_ok())
}

fn write_response(stream: &mut TcpStream, response: &ControlResponse) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_MESSAGE_BYTES {
        bytes = serde_json::to_vec(&ControlResponse::failure(&response.id, "message_too_large", "Response exceeds control frame limit")).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
    }
    stream.write_all(&bytes)
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

fn generate_token() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("generate control token: {error}"))?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

fn descriptor_path() -> Result<PathBuf, String> {
    let cache =
        dirs::cache_dir().ok_or_else(|| "could not resolve user cache directory".to_string())?;
    let dir = cache.join("tyller");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("create control directory {}: {error}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("secure control directory {}: {error}", dir.display()))?;
    }
    Ok(dir.join("control.json"))
}

fn write_descriptor(path: &Path, descriptor: &ControlDescriptor) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "control descriptor path has no parent".to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("create control descriptor: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("secure control descriptor: {error}"))?;
    }
    serde_json::to_writer(&mut temp, descriptor)
        .map_err(|error| format!("serialize control descriptor: {error}"))?;
    temp.write_all(b"\n")
        .map_err(|error| format!("write control descriptor: {error}"))?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("sync control descriptor: {error}"))?;
    temp.persist(path)
        .map_err(|error| format!("publish control descriptor: {}", error.error))?;
    Ok(())
}

fn remove_own_descriptor(path: &Path, token: &str) {
    let owned = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ControlDescriptor>(&bytes).ok())
        .is_some_and(|descriptor| constant_time_eq(descriptor.token.as_bytes(), token.as_bytes()));
    if owned {
        let _ = std::fs::remove_file(path);
    }
}

fn find_bundled_cli() -> Option<PathBuf> {
    let filename = if cfg!(windows) {
        "tyller-cli.exe"
    } else {
        "tyller-cli"
    };
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|parent| parent.join(filename)))
        .filter(|path| is_cli_candidate(path))
    {
        return Some(path);
    }

    if cfg!(debug_assertions) {
        let binaries = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
        let target = option_env!("TAURI_ENV_TARGET_TRIPLE")?;
        let candidate = binaries.join(format!(
            "tyller-cli-{target}{}",
            std::env::consts::EXE_SUFFIX
        ));
        return is_cli_candidate(&candidate).then_some(candidate);
    }
    None
}

fn is_cli_candidate(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}

fn sweep_stale_launcher_dirs(descriptor: &Path) {
    let Some(control_dir) = descriptor.parent() else {
        return;
    };
    let run_root = control_dir.join("run");
    let Ok(entries) = std::fs::read_dir(&run_root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let modified = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok());
        if launcher_dir_is_stale(&name, modified, now, process_is_alive) {
            if let Err(error) = std::fs::remove_dir_all(entry.path()) {
                log::warn!(
                    "could not remove stale CLI launcher {}: {error}",
                    entry.path().display()
                );
            }
        }
    }
}

fn launcher_dir_is_stale(
    name: &str,
    modified: Option<SystemTime>,
    now: SystemTime,
    is_alive: impl Fn(u32) -> bool,
) -> bool {
    match name.parse::<u32>() {
        Ok(pid) => !is_alive(pid),
        Err(_) => modified
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= STALE_LAUNCHER_MAX_AGE),
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn process_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            CloseHandle(handle);
            true
        } else {
            GetLastError() == ERROR_ACCESS_DENIED
        }
    }
}

fn prepare_cli_launcher(descriptor: &Path, cli_path: &Path) -> Result<PathBuf, String> {
    let control_dir = descriptor
        .parent()
        .ok_or_else(|| "control descriptor path has no parent".to_string())?;
    let run_dir = control_dir.join("run").join(std::process::id().to_string());
    let bin_dir = run_dir.join("bin");
    std::fs::create_dir_all(&bin_dir)
        .map_err(|error| format!("create CLI launcher directory: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("secure CLI run directory: {error}"))?;
        std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("secure CLI bin directory: {error}"))?;
    }

    let launcher = bin_dir.join(if cfg!(windows) { "tyller.exe" } else { "tyller" });
    if std::fs::symlink_metadata(&launcher).is_ok() {
        std::fs::remove_file(&launcher)
            .map_err(|error| format!("replace stale CLI launcher: {error}"))?;
    }
    if std::fs::hard_link(cli_path, &launcher).is_err() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(cli_path, &launcher)
            .map_err(|error| format!("link CLI launcher: {error}"))?;
        #[cfg(windows)]
        {
            std::fs::copy(cli_path, &launcher)
                .map_err(|error| format!("copy CLI launcher: {error}"))?;
        }
    }
    Ok(bin_dir)
}

fn remove_launcher_dir(bin_dir: &Path) {
    let launcher = bin_dir.join(if cfg!(windows) { "tyller.exe" } else { "tyller" });
    let _ = std::fs::remove_file(launcher);
    let _ = std::fs::remove_dir(bin_dir);
    if let Some(run_dir) = bin_dir.parent() {
        let _ = std::fs::remove_dir(run_dir);
    }
}

#[cfg(test)]
mod reach_contact_tests {
    use super::*;
    use crate::modules::agent_events::test_host::FakeHost;
    #[cfg(unix)]
    use crate::modules::pty::{worker::spawn_probe, PtyState};
    #[cfg(unix)]
    use portable_pty::CommandBuilder;

    fn state_with_runtime() -> ControlState {
        let state = ControlState::default();
        state
            .0
            .runtime
            .set(RuntimeInfo {
                address: "127.0.0.1:0".into(),
                token: "owner-token".into(),
                descriptor_path: PathBuf::from("unused-control.json"),
                cli_path: None,
                launcher_dir: None,
            })
            .ok();
        state
    }

    #[test]
    fn capabilities_over_the_pane_credential_records_contact_for_its_pty() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: "capabilities".into(),
            token: env.token,
            method: METHOD_CAPABILITIES.into(),
            params: json!({}),
            caller: tyller_control_protocol::CallerContext { pane_id: Some(3) },
        };
        assert_eq!(
            authenticate(&request, &state, host.as_ref()).unwrap(),
            Some(9)
        );
        let contact = state.contact_at(9).unwrap();
        assert_eq!(
            crate::modules::workspace_state::worker_host::reach_label(
                true,
                contact,
                Some(contact),
                None,
                contact,
            ),
            Some("connected")
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_hosted_route_acceptance_records_contact_for_its_pty() {
        let ptys = PtyState::default();
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "sleep 2"]);
        let _ended = spawn_probe(&ptys, 9, 3, command);
        let state = ControlState::default();
        assert_eq!(hosted_pane(&ptys, &state, 9), Some(3));
        let contact = state.contact_at(9).unwrap();
        assert_eq!(
            crate::modules::workspace_state::worker_host::reach_label(
                true,
                contact,
                Some(contact),
                None,
                contact,
            ),
            Some("connected")
        );
        assert_eq!(hosted_pane(&ptys, &state, 99), None);
        assert_eq!(state.contact_at(99), None);
    }

    #[test]
    fn a_hook_is_not_a_contact() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: "hook-1".into(),
            token: env.token,
            method: METHOD_HOOK.into(),
            params: json!({"agent":"claude","event":"Stop","payload":{}}),
            caller: tyller_control_protocol::CallerContext { pane_id: Some(3) },
        };
        assert_eq!(
            authenticate(&request, &state, host.as_ref()).unwrap(),
            Some(9)
        );
        assert_eq!(state.contact_at(9), None);
    }

    #[test]
    fn another_panes_token_does_not_record_contact() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: "wrong-pane".into(),
            token: env.token,
            method: METHOD_CAPABILITIES.into(),
            params: json!({}),
            caller: tyller_control_protocol::CallerContext { pane_id: Some(4) },
        };
        assert!(authenticate(&request, &state, host.as_ref()).is_err());
        assert_eq!(state.contact_at(9), None);
    }

    #[test]
    fn contact_is_dropped_with_its_pane() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        state.record_contact(9);
        *host.live.lock().unwrap() = None;
        let next = state.shell_env(3).unwrap();
        state.activate_shell(&next, 10, host.as_ref());
        assert_eq!(state.contact_at(9), None);
    }
}

#[cfg(test)]
#[path = "tests/control.rs"]
pub(crate) mod tests;

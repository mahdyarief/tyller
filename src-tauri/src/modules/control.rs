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
            let mut pending = self
                .state
                .0
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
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

#[cfg(unix)]
pub(crate) mod bot;
mod server;
#[cfg(test)]
use server::read_request;
#[cfg(test)]
use server::serve_connection;
#[cfg(test)]
use server::ReadRequestError;
pub use server::*;

mod auth;
use auth::authenticate;
#[cfg(all(test, unix))]
use auth::hosted_pane;
#[cfg(unix)]
pub(crate) use auth::hosted_public;

pub(crate) mod page;
mod public;
mod routing;
#[cfg(test)]
use routing::normalize_open_target;
#[cfg(test)]
use routing::require_authorized_open_target;
#[cfg(test)]
use routing::require_remote_owner;
use routing::route_request;

mod frontend;
use frontend::askpass_request;
use frontend::forward_in_context;
use frontend::forward_to_frontend;
use frontend::park;
use frontend::settle;
pub use frontend::*;

fn write_response(stream: &mut TcpStream, response: &ControlResponse) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_MESSAGE_BYTES {
        bytes = serde_json::to_vec(&ControlResponse::failure(
            &response.id,
            "message_too_large",
            "Response exceeds control frame limit",
        ))
        .map_err(std::io::Error::other)?;
        bytes.push(b'\n');
    }
    stream.write_all(&bytes)
}

pub(crate) fn valid_request_id(id: &str) -> bool {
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

mod runtime;
use runtime::descriptor_path;
use runtime::find_bundled_cli;
use runtime::generate_token;
#[cfg(test)]
use runtime::launcher_dir_is_stale;
use runtime::prepare_cli_launcher;
use runtime::remove_launcher_dir;
use runtime::remove_own_descriptor;
use runtime::sweep_stale_launcher_dirs;
use runtime::write_descriptor;

#[cfg(test)]
mod reach_contact_tests;

#[cfg(test)]
#[path = "tests/control.rs"]
pub(crate) mod tests;

//! Local PTY startup for orchestration worker tabs.
//!
//! The host has already validated the workspace root, profile, approval and
//! reserved tab ids. This module only starts the agent process directly (no
//! shell, no hosted fallback, no automatic resume); an automatic brief is
//! typed into the terminal later, not here.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize};
use tauri::{AppHandle, Manager};

use super::presentation::PresentationClass;
use super::session;
pub(crate) use super::type_brief::TypeBrief;
use super::PtyState;
use crate::modules::agent_adapters::{trust::trust_folder, Launch};
use crate::modules::agent_events::TauriAgentHost;
use crate::modules::control::{hook_key, ControlState, ShellControlEnv};
use crate::modules::lsp;

const WORKER_COLS: u16 = 120;
const WORKER_ROWS: u16 = 30;

/// Inherited credentials or control settings must never point at another
/// pane's shell; the worker only gets its own launch environment.
const INHERITED_CONTROL_VARS: [&str; 6] = [
    "TYLLER_CONTROL_ADDR",
    "TYLLER_CONTROL_TOKEN",
    "TYLLER_HOOK_KEY",
    "TYLLER_PANE_ID",
    "TYLLER_CLI",
    "TYLLER_TERMINAL",
];

pub(crate) fn command_for(
    launch: &Launch,
    root: &Path,
    login_path: Option<&str>,
    control: Option<&ShellControlEnv>,
) -> Result<CommandBuilder, String> {
    if !root.is_absolute() || !root.is_dir() {
        return Err("workspace root is not an absolute directory".into());
    }
    let (program, args) = launch.argv.split_first().ok_or("missing program")?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    command.cwd(root);
    command.env("TERM", "xterm-256color");
    // A CLI that is a script needs the user's PATH to find node or git. Nothing
    // else of the login environment is passed on.
    if let Some(path) = login_path {
        command.env("PATH", path);
    }
    if crate::modules::git::task_worktree::storage::managed(root) {
        // The registry stays shared. An inherited build directory would mix
        // incompatible builds. Only an explicit launch setting opts into it.
        command.env_remove("CARGO_TARGET_DIR");
        for (key, path) in crate::modules::git::task_worktree::storage::worker_cache_env(root) {
            command.env(key, path);
        }
    }
    // The owner's values replace that PATH, but never the control settings below.
    for (name, value) in &launch.env {
        command.env(name, value);
    }
    // A parent shell or hook may have exported its own Git directory or
    // index. Every worker must let Git discover the checkout from its cwd.
    for key in
        crate::modules::git::inherited_git_env_to_strip(std::env::vars_os().map(|(key, _)| key))
    {
        command.env_remove(key);
    }
    for key in INHERITED_CONTROL_VARS {
        command.env_remove(key);
    }
    if let Some(control) = control {
        command.env("TYLLER_CONTROL_ADDR", &control.address);
        command.env("TYLLER_CONTROL_TOKEN", &control.token);
        command.env("TYLLER_HOOK_KEY", hook_key(&control.token));
        command.env("TYLLER_PANE_ID", control.pane_id.to_string());
        if let Some(cli) = &control.cli_path {
            command.env("TYLLER_CLI", cli);
        }
        if let Some(bin_dir) = &control.cli_bin_dir {
            let base = command.get_env("PATH").map(ToOwned::to_owned);
            let paths = std::iter::once(bin_dir.clone())
                .chain(base.as_deref().into_iter().flat_map(std::env::split_paths));
            if let Ok(path) = std::env::join_paths(paths) {
                command.env("PATH", path);
            }
        }
    }
    Ok(command)
}

/// Wakes the topic when a worker's process ends. A hidden terminal may have no
/// viewer to acknowledge its exit frame, so the waiter's reap can wait for
/// ever; the exit must be told here, on the waiter thread that already runs
/// after the process ends. Only a process group left behind needs a
/// short-lived waiter for the rest of the group.
struct ExitWake {
    ended: OnceLock<Ended>,
    wake: Arc<dyn Fn() + Send + Sync>,
    fired: AtomicBool,
    waiting: AtomicBool,
}

impl ExitWake {
    fn fire(&self) {
        if self.fired.swap(true, Ordering::AcqRel) {
            return;
        }
        (self.wake)();
        if let Some(ended) = self.ended.get() {
            self.wait_group(ended);
        }
    }

    fn wait_group(&self, ended: &Ended) {
        if ended.now() || self.waiting.swap(true, Ordering::AcqRel) {
            return;
        }
        let ended = ended.clone();
        let wake = self.wake.clone();
        let _ = std::thread::Builder::new()
            .name("tyller-worker-wait".into())
            .spawn(move || {
                let _ = ended.wait(STOP_END_LIMIT);
                wake();
            });
    }

    fn armed(&self, ended: Ended) {
        let _ = self.ended.set(ended);
        if self.fired.load(Ordering::Acquire) {
            if let Some(ended) = self.ended.get() {
                self.wait_group(ended);
            }
        }
    }
}

fn with_exit_wake(
    mut host: session::Host,
    wake: impl Fn() + Send + Sync + 'static,
) -> (session::Host, Arc<ExitWake>) {
    let exit = Arc::new(ExitWake {
        ended: OnceLock::new(),
        wake: Arc::new(wake),
        fired: AtomicBool::new(false),
        waiting: AtomicBool::new(false),
    });
    let previous = host.close_agent.take();
    let held = exit.clone();
    host.close_agent = Some(Arc::new(move || {
        if let Some(close) = &previous {
            close();
        }
        held.fire();
    }));
    (host, exit)
}

mod freebuff;

/// Runs on a blocking thread. The tab stays unpublished until the caller
/// commits the staged model; a failed spawn leaves no session registered.
pub(crate) fn spawn_worker(
    app: &AppHandle,
    window: &str,
    tab_id: u32,
    pane_id: u32,
    root: &Path,
    launch: &Launch,
    snapshot: Option<&str>,
) -> Result<(u32, Ended), String> {
    let (control_env, pending) = match app.try_state::<ControlState>() {
        Some(control) => match control.shell_env(pane_id) {
            Some(env) => {
                let pending = control.pending_shell(&env);
                (Some(env), Some(pending))
            }
            None => (None, None),
        },
        None => (None, None),
    };
    let project = freebuff::project(snapshot, launch, control_env.as_ref())?;
    let root = project.as_ref().map_or(root, |d| d.path());
    let command = command_for(launch, root, lsp::login_path(), control_env.as_ref())?;
    // An agent reads its hooks only when it starts.
    if let Some(program) = launch.argv.first() {
        crate::modules::agent::turn_on_hooks(program);
        trust_folder(program, root, |name| command.get_env(name));
    }

    let state = app
        .try_state::<PtyState>()
        .ok_or("PTY state is unavailable")?;
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let owner: Arc<str> = Arc::from(window);
    let live_app = app.clone();
    let live_owner = owner.clone();
    state.begin_open(id, owner.clone(), || {
        live_app.get_webview_window(live_owner.as_ref()).is_some()
    })?;

    let spawned = (|| {
        let host = session::app_host(
            id,
            app.clone(),
            owner,
            state.hub.clone(),
            PresentationClass::Hidden,
            WORKER_COLS,
            WORKER_ROWS,
            false,
            None,
            Some(pane_id),
            Some(tab_id),
            cfg!(feature = "native-vt"),
        )?;
        let wake = freebuff::cleanup(project, state.wake_handle());
        let (host, exit) = with_exit_wake(host, wake);
        let freebuff = freebuff::detected(&launch.argv) && host.link.arm();
        let signal = host.signal.clone();
        session::spawn_with(
            host,
            PtySize {
                rows: WORKER_ROWS,
                cols: WORKER_COLS,
                pixel_width: 0,
                pixel_height: 0,
            },
            move || Ok(command),
        )
        .map(|session| {
            session::name_worker(&session, freebuff, &signal);
            let ended = Ended {
                exited: session.exited.clone(),
                pid: session.shell_pid,
            };
            exit.armed(ended.clone());
            (id, ended)
        })
    })();
    state.cancel_open(id);
    if spawned.is_ok() {
        if let (Some(env), Some(control)) = (&control_env, app.try_state::<ControlState>()) {
            control.activate_shell(env, id, &TauriAgentHost(app));
        }
    }
    drop(pending);
    spawned
}

fn continued_command(
    settings: &tyller_state::settings::Settings,
    root: &Path,
    login_path: Option<&str>,
    identity: &tyller_state::workspace::AgentSessionRef,
) -> Result<CommandBuilder, String> {
    let line = crate::modules::agent_resume::resume_line_for(identity, settings, "local")
        .ok_or("Invalid session identity.")?;
    let (env, argv) = tyller_state::settings::split_command(&line, cfg!(windows))
        .ok_or("Unsupported resume command.")?;
    let launch = Launch {
        command: String::new(),
        argv,
        env,
        manual: true,
        auto: false,
    };
    command_for(&launch, root, login_path, None)
}

/// Starts a past conversation without a shell. It gets no control settings, so
/// the agent's hooks cannot report its session id to this app.
pub(crate) fn spawn_continued(
    app: &AppHandle,
    window: &str,
    tab_id: u32,
    pane_id: u32,
    root: &Path,
    identity: &tyller_state::workspace::AgentSessionRef,
) -> Result<u32, String> {
    let command = app
        .state::<tyller_state::settings_store::SettingsStore>()
        .read_settings(|s| continued_command(s, root, lsp::login_path(), identity))?;
    let state = app.state::<PtyState>();
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let owner: Arc<str> = Arc::from(window);
    state.begin_open(id, owner.clone(), || {
        app.get_webview_window(window).is_some()
    })?;

    let spawned = (|| {
        let host = session::app_host(
            id,
            app.clone(),
            owner,
            state.hub.clone(),
            PresentationClass::Hidden,
            WORKER_COLS,
            WORKER_ROWS,
            false,
            None,
            Some(pane_id),
            Some(tab_id),
            cfg!(feature = "native-vt"),
        )?;
        let signal = host.signal.clone();
        host.link.arm();
        // The model and raw replay both receive bytes from this filtered reader.
        // Do not report spawn errors with argv or the agent's diagnostic text.
        session::spawn_with_redaction(
            host,
            PtySize {
                rows: WORKER_ROWS,
                cols: WORKER_COLS,
                pixel_width: 0,
                pixel_height: 0,
            },
            move || Ok(command),
            identity.session_id.as_bytes(),
        )
        .map_err(|_| "Could not start the agent. Check that it is installed and on PATH.")?;
        signal(super::agent_detect::Transition::Started {
            agent: identity.agent.clone(),
        });
        Ok(id)
    })();
    state.cancel_open(id);
    spawned
}

/// After a stop, the process may ignore the hangup for a while. Wait for its
/// end on a short-lived thread and wake the topic once; a worker that ends on
/// its own already wakes the topic through its waiter's reap.
const STOP_END_LIMIT: Duration = Duration::from_secs(5);

fn watch_ended(ended: Ended, wake: impl FnOnce() + Send + 'static) {
    watch_ended_limited(ended, STOP_END_LIMIT, wake);
}

fn watch_ended_limited(ended: Ended, limit: Duration, wake: impl FnOnce() + Send + 'static) {
    if ended.now() {
        wake();
        return;
    }
    let _ = std::thread::Builder::new()
        .name("tyller-worker-wait".into())
        .spawn(move || {
            let _ = ended.wait(limit);
            wake();
        });
}

pub(crate) fn stop(app: &AppHandle, state: &PtyState, id: u32) -> Result<(), String> {
    let wake_app = app.clone();
    stop_with(state, id, move || {
        if let Some(state) = wake_app.try_state::<PtyState>() {
            state.notify_invalidated();
        }
    })
}

fn stop_with(
    state: &PtyState,
    id: u32,
    wake: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    let session = state.take(id).ok_or("worker exited")?;
    let ended = Ended {
        exited: session.exited.clone(),
        pid: session.shell_pid,
    };
    super::reap(id, session, "worker-stop");
    watch_ended(ended, wake);
    Ok(())
}

/// Tells whether one worker's process is really gone. A stop only sends a
/// hangup, which an agent may handle slowly or ignore.
#[derive(Clone, Default)]
pub(crate) struct Ended {
    /// Set by the waiter thread after the process was reaped.
    exited: Arc<AtomicBool>,
    pid: u32,
}

impl Ended {
    pub(crate) fn now(&self) -> bool {
        self.exited.load(Ordering::Acquire) && group_gone(self.pid)
    }

    /// Sleeps in short steps, so never call it with a lock held.
    pub(crate) fn wait(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while !self.now() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn fake(exited: bool) -> Self {
        Self {
            exited: Arc::new(AtomicBool::new(exited)),
            pid: i32::MAX as u32,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_pid(exited: Arc<AtomicBool>, pid: u32) -> Self {
        Self { exited, pid }
    }

    #[cfg(test)]
    pub(crate) fn fake_flag() -> (Self, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (Self::with_pid(flag.clone(), i32::MAX as u32), flag)
    }
}

/// The worker leads its own process group, so this also sees an agent that a
/// launcher script started. An unknown pid proves nothing.
#[cfg(unix)]
fn group_gone(pid: u32) -> bool {
    let Some(group) = i32::try_from(pid).ok().filter(|pid| *pid > 1) else {
        return false;
    };
    // SAFETY: signal 0 only checks for existence.
    let missing = unsafe { libc::kill(-group, 0) } == -1;
    missing && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(not(unix))]
fn group_gone(_pid: u32) -> bool {
    true
}

/// Spawns a hidden worker-like session into `state`, wired exactly as
/// `spawn_worker` wires it, for real-PTY tests without the app.
#[cfg(all(test, unix))]
pub(crate) fn spawn_probe(state: &PtyState, id: u32, pane: u32, command: CommandBuilder) -> Ended {
    use crate::modules::pty::agent_detect::AgentLink;
    use crate::modules::pty::hub::Hub;
    use crate::modules::pty::session::{spawn_with, Host};
    use crate::modules::pty::PresentationClass;

    let host = Host {
        id,
        owner: Arc::from("main"),
        hub: Hub::new(),
        class: PresentationClass::Hidden,
        signal: Arc::new(|_| {}),
        agent_exited: Arc::new(|_| {}),
        notify: Arc::new(|_| {}),
        cwd: Arc::new(|_| false),
        local_host: None,
        pane_id: Some(pane),
        link: AgentLink::new(),
        close_agent: None,
        commit_open: None,
        reap: Box::new(|| {}),
        colors: None,
        #[cfg(feature = "native-vt")]
        native: None,
    };
    let (host, exit) = with_exit_wake(host, state.wake_handle());
    let session = spawn_with(host, PtySize::default(), || Ok(command)).unwrap();
    let ended = Ended {
        exited: session.exited.clone(),
        pid: session.shell_pid,
    };
    exit.armed(ended.clone());
    state.sessions.write().unwrap().insert(id, session);
    ended
}

/// Reap only the unpublished process created by this admission. A leaf
/// identifier alone can be reused after a failed workspace transaction.
pub(crate) fn rollback(state: &PtyState, id: u32, target: Option<&super::reconcile::Target>) {
    if let Some(target) = target {
        state.reconcile.remove_target(&target.pane, target);
    }
    if let Some(session) = state.take(id) {
        super::reap(id, session, "worker-rollback");
    }
}

#[cfg(test)]
mod tests;

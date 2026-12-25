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
    // The owner's values replace that PATH, but never the control settings below.
    for (name, value) in &launch.env {
        command.env(name, value);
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

fn is_freebuff(argv: &[String]) -> bool {
    use tyller_pty_core::agent_detect::{default_agents, program_agent};
    program_agent(argv.iter().map(String::as_str), &default_agents()).as_deref() == Some("freebuff")
}

/// Runs on a blocking thread. The tab stays unpublished until the caller
/// commits the staged model; a failed spawn leaves no session registered.
pub(crate) fn spawn_worker(
    app: &AppHandle,
    window: &str,
    tab_id: u32,
    pane_id: u32,
    root: &Path,
    launch: &Launch,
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
        let (host, exit) = with_exit_wake(host, state.wake_handle());
        let freebuff = is_freebuff(&launch.argv) && host.link.arm();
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
            let ended = Ended { exited: session.exited.clone(), pid: session.shell_pid };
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
    root: &Path,
    login_path: Option<&str>,
    identity: &tyller_state::workspace::AgentSessionRef,
) -> Result<CommandBuilder, String> {
    use crate::modules::agent_resume::resume_argv;
    use tyller_control_protocol::hook::AgentName;

    let argv = AgentName::parse(&identity.agent)
        .and_then(|name| resume_argv(name, &identity.session_id))
        .ok_or("Invalid session identity.")?;
    let launch = Launch { command: String::new(), argv, env: Vec::new(), manual: true, auto: false };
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
    let command = continued_command(root, lsp::login_path(), identity)?;
    let state = app.state::<PtyState>();
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let owner: Arc<str> = Arc::from(window);
    state.begin_open(id, owner.clone(), || app.get_webview_window(window).is_some())?;

    let spawned = (|| {
        let host = session::app_host(
            id, app.clone(), owner, state.hub.clone(), PresentationClass::Hidden,
            WORKER_COLS, WORKER_ROWS, false, None, Some(pane_id), Some(tab_id),
            cfg!(feature = "native-vt"),
        )?;
        let signal = host.signal.clone();
        host.link.arm();
        // The model and raw replay both receive bytes from this filtered reader.
        // Do not report spawn errors with argv or the agent's diagnostic text.
        session::spawn_with_redaction(
            host,
            PtySize { rows: WORKER_ROWS, cols: WORKER_COLS, pixel_width: 0, pixel_height: 0 },
            move || Ok(command),
            identity.session_id.as_bytes(),
        ).map_err(|_| "Could not start the agent. Check that it is installed and on PATH.")?;
        signal(super::agent_detect::Transition::Started { agent: identity.agent.clone() });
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

fn watch_ended_limited(
    ended: Ended,
    limit: Duration,
    wake: impl FnOnce() + Send + 'static,
) {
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
    let ended = Ended { exited: session.exited.clone(), pid: session.shell_pid };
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
        Self { exited: Arc::new(AtomicBool::new(exited)), pid: i32::MAX as u32 }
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
pub(crate) fn spawn_probe(
    state: &PtyState,
    id: u32,
    pane: u32,
    command: CommandBuilder,
) -> Ended {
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
    let ended = Ended { exited: session.exited.clone(), pid: session.shell_pid };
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
mod tests {
    use super::*;
    use std::ffi::{OsStr, OsString};

    fn launch(argv: &[&str]) -> Launch {
        Launch {
            command: "claude".into(),
            argv: argv.iter().map(|a| a.to_string()).collect(),
            env: vec![],
            manual: false,
            auto: false,
        }
    }

    #[test]
    fn a_continued_session_starts_directly_and_without_hook_settings() {
        let root = std::env::current_dir().unwrap();
        let identity = |agent: &str, id: &str| tyller_state::workspace::AgentSessionRef {
            agent: agent.into(),
            session_id: id.into(),
        };
        for (agent, expected) in [
            ("claude", ["claude", "--resume", "made-up"]),
            ("codex", ["codex", "resume", "made-up"]),
        ] {
            let command = continued_command(&root, None, &identity(agent, "made-up")).unwrap();
            assert_eq!(command.get_argv(), &expected.map(OsString::from));
            for name in INHERITED_CONTROL_VARS {
                assert_eq!(command.get_env(name), None, "{name}");
            }
            assert!(!command.iter_full_env_as_str().any(|(_, value)| value.contains("made-up")));
        }
        assert!(continued_command(&root, None, &identity("claude", "--help")).is_err());
        assert!(continued_command(&root, None, &identity("claude", "a; b")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_has_ended_only_when_its_whole_process_group_is_gone() {
        use std::os::unix::process::CommandExt;
        // The launcher exits at once and leaves a child in its group.
        let mut launcher = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!"])
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let ended = Ended { exited: Arc::default(), pid: launcher.id() };
        let mut child = String::new();
        std::io::Read::read_to_string(launcher.stdout.as_mut().unwrap(), &mut child).unwrap();
        launcher.wait().unwrap();
        let short = Duration::from_millis(60);
        assert!(!ended.wait(short), "the waiter has not reaped it");
        ended.exited.store(true, Ordering::Release);
        assert!(!ended.wait(short), "a child still runs");
        unsafe { libc::kill(child.trim().parse().unwrap(), libc::SIGKILL) };
        assert!(ended.wait(Duration::from_secs(5)));
        assert!(!Ended { pid: 0, ..ended }.wait(short), "an unknown pid proves nothing");
    }

    #[test]
    fn owner_env_is_passed_but_never_replaces_control_settings() {
        let root = std::env::temp_dir();
        let mut agent = launch(&["claude"]);
        let owner_path = root.join("owner-bin");
        agent.env = vec![
            ("MY_FLAG".into(), "a b; $(x)".into()),
            ("TYLLER_CONTROL_TOKEN".into(), "stolen".into()),
            ("PATH".into(), owner_path.to_str().unwrap().into()),
        ];
        let command = command_for(&agent, &root, None, None).unwrap();
        assert_eq!(command.get_env("MY_FLAG"), Some(OsStr::new("a b; $(x)")));
        assert_eq!(command.get_env("TYLLER_CONTROL_TOKEN"), None);
        let env = ShellControlEnv {
            address: "127.0.0.1:4000".into(),
            token: "worker-token".into(),
            pane_id: 17,
            cli_path: None,
            cli_bin_dir: Some(root.clone()),
        };
        let command = command_for(&agent, &root, None, Some(&env)).unwrap();
        assert_eq!(command.get_env("TYLLER_CONTROL_TOKEN"), Some(OsStr::new("worker-token")));
        let path = command.get_env("PATH").unwrap();
        assert_eq!(std::env::split_paths(path).collect::<Vec<_>>(), [root, owner_path]);
    }

    #[test]
    fn path_is_control_bin_then_owner_else_login_else_process() {
        let root = std::env::temp_dir();
        let [bin, own, login] = ["bin", "own", "login"].map(|d| root.join(d));
        let env = ShellControlEnv {
            address: "127.0.0.1:4000".into(),
            token: "worker-token".into(),
            pane_id: 17,
            cli_path: None,
            cli_bin_dir: Some(bin.clone()),
        };
        let paths = |owner: Option<&Path>, login: Option<&Path>, control| {
            let mut agent = launch(&["claude"]);
            agent.env.extend(owner.map(|p| ("PATH".into(), p.to_str().unwrap().into())));
            let login = login.map(|p| p.to_str().unwrap());
            let command = command_for(&agent, &root, login, control).unwrap();
            let path = command.get_env("PATH").map(ToOwned::to_owned).unwrap_or_default();
            std::env::split_paths(&path).collect::<Vec<_>>()
        };
        assert_eq!(paths(Some(&own), Some(&login), Some(&env)), [bin.clone(), own]);
        assert_eq!(paths(None, Some(&login), Some(&env)), [bin.clone(), login.clone()]);
        assert_eq!(paths(None, Some(&login), None), [login]);
        // What any new terminal gets; on Windows that is read from the registry.
        let plain = CommandBuilder::new("claude");
        let process = std::env::split_paths(plain.get_env("PATH").unwrap());
        assert_eq!(
            paths(None, None, Some(&env)),
            std::iter::once(bin).chain(process).collect::<Vec<_>>()
        );
    }

    #[test]
    fn argv_keeps_brief_as_one_argument_and_sets_local_env() {
        let root = std::env::temp_dir();
        let brief = "review the staged tab\nsecond line";
        let command = command_for(&launch(&["claude", brief]), &root, None, None).unwrap();
        assert_eq!(
            command.get_argv(),
            &vec![OsString::from("claude"), OsString::from(brief)]
        );
        assert_eq!(command.get_cwd(), Some(&root.as_os_str().to_os_string()));
        assert_eq!(command.get_env("TERM"), Some(OsStr::new("xterm-256color")));
        for key in INHERITED_CONTROL_VARS {
            assert_eq!(command.get_env(key), None, "{key} must not be inherited");
        }
    }

    #[test]
    fn missing_program_or_invalid_root_is_rejected_without_spawning() {
        let agent = launch(&["codex", "a brief"]);
        let root = std::env::temp_dir();
        assert!(command_for(&launch(&[]), &root, None, None).is_err());
        assert!(command_for(&agent, Path::new("relative/root"), None, None).is_err());
        let missing = root.join("tyller-koma-ui-worker-root-does-not-exist");
        assert!(command_for(&agent, &missing, None, None).is_err());
    }

    #[test]
    fn watch_ended_wakes_once_at_the_end_or_at_the_limit() {
        use std::sync::atomic::AtomicUsize;
        let wakes = Arc::new(AtomicUsize::new(0));
        let exited = Arc::new(AtomicBool::new(false));
        let ended = Ended { exited: exited.clone(), pid: i32::MAX as u32 };
        let count = wakes.clone();
        watch_ended(ended, move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(wakes.load(Ordering::SeqCst), 0, "a running worker waits");
        exited.store(true, Ordering::Release);
        for _ in 0..100 {
            if wakes.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake when the process ended");
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "never twice");

        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        let never = Ended { exited: Arc::new(AtomicBool::new(false)), pid: i32::MAX as u32 };
        watch_ended_limited(never, Duration::from_millis(30), move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake when the limit is over");
    }

    #[cfg(target_os = "linux")]
    fn wait_threads() -> usize {
        std::fs::read_dir("/proc/self/task")
            .map(|tasks| {
                tasks
                    .flatten()
                    .filter(|task| {
                        std::fs::read_to_string(task.path().join("comm"))
                            .map(|name| name.trim() == "tyller-worker-wait")
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_with_starts_no_exit_watcher_and_stop_wakes_when_the_process_ends_late() {
        use crate::modules::pty::agent_detect::AgentLink;
        use crate::modules::pty::hub::Hub;
        use crate::modules::pty::session::{spawn_with, Host};
        use crate::modules::pty::PresentationClass;
        use portable_pty::{CommandBuilder, PtySize};
        use std::sync::atomic::AtomicUsize;

        let hub = Hub::new();
        let host = Host {
            id: 7,
            owner: Arc::from("main"),
            hub,
            class: PresentationClass::Hidden,
            signal: Arc::new(|_| {}),
            agent_exited: Arc::new(|_| {}),
            notify: Arc::new(|_| {}),
            cwd: Arc::new(|_| false),
            local_host: None,
            pane_id: Some(1),
            link: AgentLink::new(),
            close_agent: None,
            commit_open: None,
            reap: Box::new(|| {}),
            colors: None,
            #[cfg(feature = "native-vt")]
            native: None,
        };
        let mut command = CommandBuilder::new("/bin/sh");
        let dir = tempfile::tempdir().unwrap();
        command.cwd(dir.path());
        command.args(["-c", "trap '' HUP; : > ready; sleep 0.4; exit 0"]);
        let session = spawn_with(host, PtySize::default(), || Ok(command)).unwrap();
        // Before the trap is set the hangup ends the shell at once, not late.
        for _ in 0..500 {
            if dir.path().join("ready").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let before = wait_threads();
        let state = Arc::new(PtyState::default());
        state.sessions.write().unwrap().insert(7, session);
        assert_eq!(
            wait_threads(),
            before,
            "a running worker starts no exit watcher thread"
        );
        let mut invalidation = state.subscribe_invalidation();
        let _ = *invalidation.borrow_and_update();
        let wake_state = state.clone();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        stop_with(&state, 7, move || {
            // Counted last: the test reads the topic as soon as it sees the count.
            wake_state.notify_invalidated();
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let base = *invalidation.borrow_and_update();
        for _ in 0..1200 {
            if wakes.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "woken once after the process ends");
        assert!(
            *invalidation.borrow_and_update() != base,
            "stop wakes the topic when the process ends late"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_worker_without_children_still_counts_as_running_until_it_ends() {
        let state = PtyState::default();
        let mut command = CommandBuilder::new("/bin/sleep");
        command.arg("0.4");
        let ended = spawn_probe(&state, 22, 8, command);
        assert!(!state.pane_has_process("main", 8), "as a shell it would be at its prompt");
        let session = state.sessions.read().unwrap()[&22].clone();
        let signal: Arc<dyn Fn(_) + Send + Sync> = Arc::new(|_| {});
        session::name_worker(&session, false, &signal);
        assert!(state.pane_has_process("main", 8));
        for _ in 0..400 {
            if ended.now() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!state.pane_has_process("main", 8), "nothing is left to ask about");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_running_worker_makes_no_wake_and_no_thread() {
        let state = PtyState::default();
        let invalidation = state.subscribe_invalidation();
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "sleep 0.4; exit 0"]);
        let before = wait_threads();
        let _ended = spawn_probe(&state, 21, 7, command);
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(wait_threads(), before, "a running worker starts no exit watcher");
        assert!(
            !invalidation.has_changed().unwrap(),
            "a running worker makes no wake"
        );
    }

    #[test]
    fn fresh_control_env_owns_credentials_and_launcher_path() {
        let root = std::env::temp_dir();
        let bin_dir = root.join("tyller-koma-ui-worker-bin");
        let env = ShellControlEnv {
            address: "127.0.0.1:4000".into(),
            token: "worker-token".into(),
            pane_id: 17,
            cli_path: Some("/opt/tyller/tyller-cli".into()),
            cli_bin_dir: Some(bin_dir.clone()),
        };
        let command = command_for(&launch(&["claude", "a brief"]), &root, None, Some(&env)).unwrap();
        assert_eq!(
            command.get_env("TYLLER_CONTROL_ADDR"),
            Some(OsStr::new("127.0.0.1:4000"))
        );
        assert_eq!(
            command.get_env("TYLLER_CONTROL_TOKEN"),
            Some(OsStr::new("worker-token"))
        );
        assert_eq!(command.get_env("TYLLER_PANE_ID"), Some(OsStr::new("17")));
        assert_eq!(
            command.get_env("TYLLER_CLI"),
            Some(OsStr::new("/opt/tyller/tyller-cli"))
        );
        let path = command.get_env("PATH").unwrap();
        let first = std::env::split_paths(&path).next();
        assert_eq!(first, Some(bin_dir));
    }
}

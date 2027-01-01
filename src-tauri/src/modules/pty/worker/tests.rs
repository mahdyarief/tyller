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
        (
            "claude",
            [
                "claude",
                "--dangerously-skip-permissions",
                "--resume",
                "made-up",
            ],
        ),
        (
            "codex",
            [
                "codex",
                "--dangerously-bypass-approvals-and-sandbox",
                "resume",
                "made-up",
            ],
        ),
    ] {
        let command = continued_command(
            &Default::default(),
            &root,
            None,
            &identity(agent, "made-up"),
        )
        .unwrap();
        assert_eq!(command.get_argv(), &expected.map(OsString::from));
        for name in INHERITED_CONTROL_VARS {
            assert_eq!(command.get_env(name), None, "{name}");
        }
        assert!(!command
            .iter_full_env_as_str()
            .any(|(_, value)| value.contains("made-up")));
    }
    assert!(continued_command(
        &Default::default(),
        &root,
        None,
        &identity("claude", "--help")
    )
    .is_err());
    assert!(continued_command(
        &Default::default(),
        &root,
        None,
        &identity("claude", "a; b")
    )
    .is_err());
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
    let ended = Ended {
        exited: Arc::default(),
        pid: launcher.id(),
        account: None,
    };
    let mut child = String::new();
    std::io::Read::read_to_string(launcher.stdout.as_mut().unwrap(), &mut child).unwrap();
    launcher.wait().unwrap();
    let short = Duration::from_millis(60);
    assert!(!ended.wait(short), "the waiter has not reaped it");
    ended.exited.store(true, Ordering::Release);
    assert!(!ended.wait(short), "a child still runs");
    unsafe { libc::kill(child.trim().parse().unwrap(), libc::SIGKILL) };
    assert!(ended.wait(Duration::from_secs(5)));
    assert!(
        !Ended { pid: 0, ..ended }.wait(short),
        "an unknown pid proves nothing"
    );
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
    assert_eq!(
        command.get_env("TYLLER_CONTROL_TOKEN"),
        Some(OsStr::new("worker-token"))
    );
    let path = command.get_env("PATH").unwrap();
    assert_eq!(
        std::env::split_paths(path).collect::<Vec<_>>(),
        [root, owner_path]
    );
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
        agent
            .env
            .extend(owner.map(|p| ("PATH".into(), p.to_str().unwrap().into())));
        let login = login.map(|p| p.to_str().unwrap());
        let command = command_for(&agent, &root, login, control).unwrap();
        let path = command
            .get_env("PATH")
            .map(ToOwned::to_owned)
            .unwrap_or_default();
        std::env::split_paths(&path).collect::<Vec<_>>()
    };
    assert_eq!(
        paths(Some(&own), Some(&login), Some(&env)),
        [bin.clone(), own]
    );
    assert_eq!(
        paths(None, Some(&login), Some(&env)),
        [bin.clone(), login.clone()]
    );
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
    let ended = Ended {
        exited: exited.clone(),
        pid: i32::MAX as u32,
        account: None,
    };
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
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "one wake when the process ended"
    );
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "never twice");

    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let never = Ended {
        exited: Arc::new(AtomicBool::new(false)),
        pid: i32::MAX as u32,
        account: None,
    };
    watch_ended_limited(never, Duration::from_millis(30), move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "one wake when the limit is over"
    );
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
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "woken once after the process ends"
    );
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
    assert!(
        !state.pane_has_process("main", 8),
        "as a shell it would be at its prompt"
    );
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
    assert!(
        !state.pane_has_process("main", 8),
        "nothing is left to ask about"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_plain_shell_in_a_tab_is_no_agent_but_a_program_with_its_name_is() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("codex");
    std::os::unix::fs::symlink("/bin/sh", &agent).unwrap();
    let state = PtyState::default();
    assert!(!state.pane_has_agent(8), "nothing runs there");
    for (id, program, found) in [(31, "/bin/sh".as_ref(), false), (32, agent.as_path(), true)] {
        let mut command = CommandBuilder::new(program);
        command.args(["-c", "sleep 5; :"]);
        spawn_probe(&state, id, 8, command);
        let mut seen = state.pane_has_agent(8);
        // The program replaces the forked host a moment after the spawn.
        for _ in 0..50 {
            if seen == found {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            seen = state.pane_has_agent(8);
        }
        assert_eq!(seen, found, "{}", program.display());
        state.stop_leaf("main", 8);
    }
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
    assert_eq!(
        wait_threads(),
        before,
        "a running worker starts no exit watcher"
    );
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

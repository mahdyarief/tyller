//! Captures the user's login-shell environment once per process so language
//! servers launched from a GUI app can find tools like `cargo`, `rustc`,
//! `node`, `go`, etc. that live on the interactive PATH.
//! What it does not know is looked up in the PATH of an interactive shell,
//! and only when a program is not found: many installers write only to
//! `.zshrc` or `.bashrc`.

use std::collections::HashMap;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

#[cfg(unix)]
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);
/// Two rows that miss a program at the same moment ask one shell.
const AGAIN: Duration = Duration::from_secs(2);

/// The login PATH with the folders of an interactive shell before it. Leaked,
/// because callers keep `login_path` for the life of the process; it changes
/// only when a look further finds a new folder.
static WIDER: Mutex<Option<&'static str>> = Mutex::new(None);

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// For background probes that must never run a shell profile.
pub(crate) fn cached_path() -> Option<&'static str> {
    let wider = *WIDER.lock().unwrap_or_else(PoisonError::into_inner);
    wider.or_else(|| ENV.get()?.get("PATH").map(String::as_str))
}

/// Resolved once; on Windows returns an empty map (GUI apps inherit user PATH).
pub fn server_env_overlay() -> &'static HashMap<String, String> {
    ENV.get_or_init(login_env)
}

#[cfg(windows)]
fn login_env() -> HashMap<String, String> {
    HashMap::new()
}

#[cfg(unix)]
fn login_env() -> HashMap<String, String> {
    capture(&shell(), &["-l", "-c"], |_| {}).unwrap_or_else(|| {
        log::warn!("lsp: login shell env capture failed, using process env");
        HashMap::new()
    })
}

/// The login shell's PATH; `None` on Windows or if capture failed. The first
/// call can take seconds, so never make it while holding a lock.
pub fn login_path() -> Option<&'static str> {
    let wider = *WIDER.lock().unwrap_or_else(PoisonError::into_inner);
    wider.or_else(|| server_env_overlay().get("PATH").map(String::as_str))
}

pub fn resolve_binary(command: &str) -> Option<PathBuf> {
    resolve_binary_in(command, login_path()).or_else(|| {
        if command.trim().is_empty() {
            return None;
        }
        resolve_for_spawn(command).map(|(binary, _)| binary)
    })
}

/// A visible script can still need a runtime supplied only by the interactive
/// shell. Resolve the executable and its dependencies against the same PATH.
pub fn resolve_for_spawn(command: &str) -> Option<(PathBuf, Option<&'static str>)> {
    look_further(Duration::MAX);
    let path = login_path();
    resolve_binary_in(command, path).map(|binary| (binary, path))
}

/// Also finds what was installed since Tyller opened.
pub fn resolve_new_binary(command: &str) -> Option<PathBuf> {
    look_further(AGAIN);
    resolve_binary_in(command, login_path())
}

/// Searches `login`, or the PATH of this process without one.
pub fn resolve_binary_in(command: &str, login: Option<&str>) -> Option<PathBuf> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let path = login
        .map(str::to_owned)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    which::which_in(command, Some(path), cwd).ok()
}

/// Adds the folders only an interactive shell knows, unless that was done less
/// than `fresh` ago. Only its PATH is taken: other variables of an interactive
/// shell, such as keys, are not for programs that Tyller starts.
fn look_further(fresh: Duration) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_some_and(|at| at.elapsed() < fresh) {
        return;
    }
    if let Some(path) = wider_path() {
        let current = login_path()
            .map(str::to_owned)
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let joined = join(&path, &current);
        if joined != current {
            *WIDER.lock().unwrap_or_else(PoisonError::into_inner) = Some(joined.leak());
        }
    }
    *last = Some(Instant::now());
}

/// `first`, then the folders only `second` has.
fn join(first: &str, second: &str) -> String {
    let mut folders: Vec<PathBuf> = vec![];
    for folder in std::env::split_paths(first).chain(std::env::split_paths(second)) {
        if !folder.as_os_str().is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    std::env::join_paths(folders)
        .ok()
        .and_then(|path| path.into_string().ok())
        .unwrap_or_else(|| second.into())
}

#[cfg(unix)]
fn shell() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .map_or_else(|| "/bin/sh".into(), PathBuf::from)
}

// A test never starts the developer's own interactive shell.
#[cfg(all(unix, not(test)))]
fn wider_path() -> Option<String> {
    let path = capture(&shell(), &["-l", "-i", "-c"], |_| {})?.remove("PATH");
    if path.is_none() {
        log::warn!("lsp: the interactive shell has no PATH");
    }
    path
}

// shortcut: Windows does not read the user's PATH from the registry as
// upstream does; take upstream's `wider_path` when it can be built there.
#[cfg(any(windows, test))]
fn wider_path() -> Option<String> {
    None
}

/// The environment a shell ends up with. It runs in a session of its own, so an
/// interactive one can neither take the terminal nor wait for it.
#[cfg(unix)]
fn capture(
    shell: &Path,
    flags: &[&str],
    prepare: impl FnOnce(&mut std::process::Command),
) -> Option<HashMap<String, String>> {
    use shared_child::SharedChild;
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::sync::Arc;

    // The files a shell reads may print, before the list and after it.
    const MARK: &str = "__TYLLER_ENV__";
    // macOS ships BSD env without GNU's -0. Keep NUL separators even for
    // multiline values, which could otherwise be mistaken for new variables.
    #[cfg(target_os = "macos")]
    const DUMP: &str = r#"/usr/bin/perl -e 'print "$_=$ENV{$_}\0" for keys %ENV'"#;
    #[cfg(not(target_os = "macos"))]
    const DUMP: &str = "/usr/bin/env -0";
    let mut cmd = Command::new(shell);
    cmd.args(flags)
        .arg(format!("printf %s {MARK}; {DUMP}; printf %s {MARK}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    prepare(&mut cmd);
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    let child = Arc::new(SharedChild::spawn(&mut cmd).ok()?);
    let mut stdout = child.take_stdout()?;
    let (tx, rx) = mpsc::channel();
    let shell = Arc::clone(&child);
    std::thread::Builder::new()
        .name("tyller-lsp-env-capture".into())
        .spawn(move || {
            // Something started by those files can hold the pipe open, so the
            // second mark ends the list and not the end of the output.
            let mark = MARK.as_bytes();
            let mut buf = Vec::with_capacity(8 * 1024);
            let mut chunk = [0u8; 4096];
            let end = loop {
                let start = find_bytes(&buf, mark).map(|at| at + mark.len());
                if let Some(start) = start {
                    if let Some(end) = find_bytes(&buf[start..], mark) {
                        break Some(buf[start..start + end].to_vec());
                    }
                }
                match stdout.read(&mut chunk) {
                    Ok(0) | Err(_) => break None,
                    Ok(read) => buf.extend_from_slice(&chunk[..read]),
                }
            };
            let _ = tx.send(end);
            let _ = shell.wait();
        })
        .ok()?;

    let Ok(bytes) = rx.recv_timeout(CAPTURE_TIMEOUT) else {
        log::warn!("lsp: shell env capture timed out after {CAPTURE_TIMEOUT:?}");
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        return None;
    };

    let env: HashMap<String, String> = bytes?
        .split(|&b| b == 0)
        .filter_map(|chunk| {
            let (k, v) = std::str::from_utf8(chunk).ok()?.split_once('=')?;
            (!k.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect();
    (!env.is_empty()).then_some(env)
}

#[cfg(unix)]
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_keep_their_order_and_appear_once() {
        let path = |folders: &[&str]| {
            std::env::join_paths(folders)
                .unwrap()
                .into_string()
                .unwrap()
        };
        assert_eq!(
            join(&path(&["/c", "/a"]), &path(&["/a", "/b", "/c"])),
            path(&["/c", "/a", "/b"])
        );
        assert_eq!(join("", &path(&["/a"])), path(&["/a"]));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_binary_finds_sh() {
        let p = resolve_binary("sh").expect("sh must resolve");
        assert!(p.is_absolute());
    }

    #[test]
    fn resolve_binary_rejects_empty_and_missing() {
        assert!(resolve_binary("").is_none());
        assert!(resolve_binary("   ").is_none());
        assert!(resolve_binary("tyller-definitely-not-a-real-binary").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_path_set_only_for_interactive_shells_is_found_through_noise_and_stray_children() {
        for (shell, file) in [("/bin/zsh", ".zshrc"), ("/bin/bash", ".bash_profile")] {
            if !Path::new(shell).exists() {
                continue;
            }
            let home = tempfile::tempdir().unwrap();
            // Ubuntu's .bashrc stops like this in a shell that is not interactive.
            std::fs::write(
                home.path().join(file),
                "case $- in *i*) ;; *) return;; esac\necho 'Welcome back'\nsleep 30 &\nexport PATH=\"$HOME/.local/bin:$PATH\" SECRET=1\n",
            )
            .unwrap();
            let at_home = |cmd: &mut std::process::Command| {
                cmd.env("HOME", home.path()).env_remove("ZDOTDIR");
            };
            let bin = home.path().join(".local/bin");
            let has = |env: &HashMap<String, String>| {
                std::env::split_paths(&env["PATH"]).any(|folder| folder == bin)
            };
            let started = Instant::now();
            assert!(!has(
                &capture(Path::new(shell), &["-l", "-c"], at_home).unwrap()
            ));
            assert!(has(&capture(
                Path::new(shell),
                &["-l", "-i", "-c"],
                at_home
            )
            .unwrap()));
            assert!(started.elapsed() < Duration::from_secs(8), "{shell}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn absolute_script_needs_the_interactive_path_even_when_already_found() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("manager/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let server = home.path().join("server");
        let runtime = bin.join("tyller-test-runtime");
        for (path, script) in [
            (&server, "#!/usr/bin/env tyller-test-runtime\n"),
            (&runtime, "#!/bin/sh\nprintf ready\n"),
        ] {
            std::fs::write(path, script).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let login = "/usr/bin:/bin";
        let binary = resolve_binary_in(server.to_str().unwrap(), Some(login)).unwrap();
        let launch = |path: &str| {
            std::process::Command::new(&binary)
                .env_clear()
                .env("PATH", path)
                .output()
                .unwrap()
        };
        assert!(!launch(login).status.success());
        let path = join(bin.to_str().unwrap(), login);
        assert_eq!(launch(&path).stdout, b"ready");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_fails_is_no_environment() {
        let missing = Path::new("/nowhere/shell");
        assert!(capture(missing, &["-l", "-c"], |_| {}).is_none());
        assert!(capture(Path::new("/usr/bin/true"), &["-l", "-c"], |_| {}).is_none());
    }
}

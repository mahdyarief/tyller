//! Trusted-PATH CLI inventory for Claude Code and Codex.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PROVIDERS: [&str; 3] = ["claude", "codex", "agy"];
const VERSION_TIMEOUT: Duration = Duration::from_millis(1500);
const AUTH_TIMEOUT: Duration = Duration::from_millis(2000);
const MAX_VERSION_BYTES: usize = 512;
const MAX_AUTH_BYTES: usize = 2048;
const MAX_VERSION_CHARS: usize = 120;
const REFRESH_COOLDOWN: Duration = Duration::from_secs(10);
const PROXY_ENV_KEYS: [&str; 8] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
    "no_proxy",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunError {
    Spawn,
    Timeout,
}

#[derive(Clone)]
struct Entry {
    installed: bool,
    version: Option<String>,
    auth: &'static str,
    last_probe: Option<Instant>,
    auth_probed: bool,
    in_flight: bool,
}

impl Entry {
    fn fresh(&self, now: Instant) -> bool {
        self.last_probe
            .is_some_and(|at| now.saturating_duration_since(at) < REFRESH_COOLDOWN)
    }
}

type Cache = HashMap<String, Entry>;

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

pub(super) fn clients(refresh: bool) -> Vec<Value> {
    clients_at(std::env::var_os("PATH"), home_dir(), refresh, Instant::now())
}

fn clients_at(
    env_path: Option<OsString>,
    home: Option<PathBuf>,
    refresh: bool,
    now: Instant,
) -> Vec<Value> {
    let dirs = trusted_paths(env_path, home.as_deref());
    let scope = format!(
        "{}\0{}",
        home.as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        dirs.iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\0")
    );
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut guard) = cache.lock() else {
        return fallback();
    };
    let mut probes = Vec::new();
    let mut output = Vec::new();
    for provider in PROVIDERS {
        let path = find_tool(provider, &dirs, home.as_deref());
        let key = format!("{scope}\0{provider}");
        let entry = guard.entry(key.clone()).or_insert(Entry {
            installed: false,
            version: None,
            auth: "Unknown",
            last_probe: None,
            auth_probed: false,
            in_flight: false,
        });
        let installed = path.is_some();
        if entry.installed != installed {
            entry.installed = installed;
            if !installed {
                entry.version = None;
                entry.auth = "Unknown";
            }
        }
        if let Some(path) = path {
            if !entry.in_flight {
                let probe = if refresh {
                    !(entry.auth_probed && entry.fresh(now))
                } else {
                    entry.version.is_none() && !entry.fresh(now)
                };
                if probe {
                    entry.in_flight = true;
                    entry.last_probe = Some(now);
                    if refresh {
                        entry.auth_probed = true;
                    }
                    probes.push((key, provider.to_string(), path, dirs.clone(), refresh));
                }
            }
        }
        output.push(client_with_pending(
            provider,
            entry.installed,
            entry.version.as_deref(),
            entry.auth,
            entry.in_flight,
        ));
    }
    drop(guard);
    for (key, provider, path, dirs, probe_auth) in probes {
        let key_for_error = key.clone();
        let spawned = thread::Builder::new().spawn(move || {
            let mut flight = ProbeFlight::new(key);
            let version = probe_version(&path, &dirs);
            let auth = if probe_auth {
                Some(probe_auth_status(&provider, &path, &dirs))
            } else {
                None
            };
            let mut cache = CACHE
                .get()
                .expect("inventory cache")
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = cache.get_mut(&flight.key) {
                if entry.installed {
                    if version.is_some() {
                        entry.version = version;
                    }
                    if let Some(auth) = auth {
                        entry.auth = auth;
                    }
                }
                entry.in_flight = false;
            }
            flight.done = true;
        });
        if spawned.is_err() {
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = cache.get_mut(&key_for_error) {
                entry.in_flight = false;
            }
        }
    }
    output
}

struct ProbeFlight {
    key: String,
    done: bool,
}

impl ProbeFlight {
    fn new(key: String) -> Self {
        Self { key, done: false }
    }
}

impl Drop for ProbeFlight {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Some(cache) = CACHE.get() {
            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get_mut(&self.key) {
                entry.in_flight = false;
            }
        }
    }
}

fn fallback() -> Vec<Value> {
    PROVIDERS
        .iter()
        .map(|provider| client(provider, None, None, None))
        .collect()
}

fn client(
    provider: &str,
    version: Option<String>,
    installed: Option<bool>,
    auth: Option<&'static str>,
) -> Value {
    client_with_pending(provider, installed.unwrap_or(version.is_some()), version.as_deref(), auth.unwrap_or("Unknown"), false)
}

fn client_with_pending(
    provider: &str,
    installed: bool,
    version: Option<&str>,
    auth: &str,
    pending: bool,
) -> Value {
    json!({
        "provider": provider,
        "installed": installed,
        "version": version,
        "auth": auth,
        "quotas": [],
        "inventoryPending": pending,
    })
}

fn home_dir() -> Option<PathBuf> {
    for key in ["HOME", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

/// Known system bin locations and canonical per-user install bin locations.
fn approved_bin_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home {
        dirs.extend([
            home.join(".local").join("bin"),
            home.join(".cargo").join("bin"),
            home.join(".npm-global").join("bin"),
        ]);
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    dirs.iter()
        .filter_map(|path| canonical_dir(path))
        .filter(|path| !is_world_writable(path))
        .collect()
}

/// Install roots a symlink target may resolve into.
fn approved_roots(home: Option<&Path>) -> Vec<PathBuf> {
    let mut seeds: Vec<PathBuf> = [
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/usr/lib",
        "/usr/local",
        "/opt/homebrew",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home {
        seeds.extend([
            home.join(".local"),
            home.join(".cargo"),
            home.join(".npm-global"),
        ]);
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        seeds.push(PathBuf::from(appdata).join("npm"));
    }
    seeds.iter().filter_map(|path| canonical_dir(path)).collect()
}

fn canonical_dir(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().filter(|path| path.is_dir())
}

fn is_world_writable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o002 != 0)
            .unwrap_or(true)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Absolute PATH entry only when it resolves to an approved bin directory and
/// is not world-writable. The working directory plays no part: a folder
/// qualifies only by equalling one of the fixed approved bin locations.
pub(super) fn trusted_paths(env_path: Option<OsString>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let approved = approved_bin_dirs(home);
    let mut push = |candidate: PathBuf| {
        if !candidate.is_absolute() {
            return;
        }
        let Some(resolved) = canonical_dir(&candidate) else {
            return;
        };
        if !approved.iter().any(|dir| dir == &resolved) || is_world_writable(&resolved) {
            return;
        }
        if !dirs.contains(&resolved) {
            dirs.push(resolved);
        }
    };
    if let Some(env_path) = env_path {
        for entry in std::env::split_paths(&env_path) {
            push(entry);
        }
    }
    for path in &approved {
        push(path.clone());
    }
    dirs
}

fn candidate_names(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        vec![format!("{name}.exe"), name.to_string()]
    }
    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

pub(super) fn find_tool(name: &str, dirs: &[PathBuf], home: Option<&Path>) -> Option<PathBuf> {
    let approved = approved_bin_dirs(home);
    let roots = approved_roots(home);
    for dir in dirs {
        let Some(dir) = canonical_dir(dir) else {
            continue;
        };
        if !approved.iter().any(|allowed| allowed == &dir) || is_world_writable(&dir) {
            continue;
        }
        for file_name in candidate_names(name) {
            let candidate = dir.join(&file_name);
            if !is_executable_file(&candidate) {
                continue;
            }
            let Some(resolved) = fs::canonicalize(&candidate).ok() else {
                continue;
            };
            if !is_executable_file(&resolved) {
                continue;
            }
            if symlink_target_trusted(&resolved, &roots) {
                return Some(resolved);
            }
        }
    }
    None
}

fn symlink_target_trusted(resolved: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| resolved.starts_with(root))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Direct spawn (no shell), cleared environment (no PATH injection), safe
/// working directory and a bounded, drained pipe that never blocks the caller.
fn cli_command(path: &Path, dirs: &[PathBuf]) -> Option<Command> {
    let path_env = std::env::join_paths(dirs).ok()?;
    let mut cmd = Command::new(path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear()
        .env("PATH", path_env);
    for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"]
        .into_iter()
        .chain(PROXY_ENV_KEYS)
    {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                cmd.env(key, value);
            }
        }
    }
    if let Some(parent) = path.parent() {
        cmd.current_dir(parent);
    }
    Some(cmd)
}

fn read_bounded(mut pipe: impl Read, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    while buf.len() < max_bytes {
        let room = (max_bytes - buf.len()).min(chunk.len());
        match pipe.read(&mut chunk[..room]) {
            Ok(0) | Err(_) => break,
            Ok(read) => buf.extend_from_slice(&chunk[..read]),
        }
    }
    buf
}

/// Bounded stdout/stderr capture with a wait timeout and process-group kill,
/// so a descendant holding a pipe cannot pin a drain thread or read forever.
pub(super) fn run_command(
    path: &Path,
    dirs: &[PathBuf],
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
    env: &[(&str, &str)],
) -> Result<(i32, String, String), RunError> {
    let mut cmd = cli_command(path, dirs).ok_or(RunError::Spawn)?;
    cmd.args(args).stderr(Stdio::piped());
    for (key, value) in env {
        cmd.env(key, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|_| RunError::Spawn)?;
    #[cfg(unix)]
    let pid = child.id();
    let (sender, receiver) = mpsc::channel();
    let mut readers = 0usize;
    for (is_stderr, pipe) in [
        (
            false,
            child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
        (
            true,
            child.stderr.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
    ] {
        let Some(pipe) = pipe else {
            continue;
        };
        readers += 1;
        let sender = sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send((is_stderr, read_bounded(pipe, max_bytes)));
        });
    }
    drop(sender);
    let deadline = Instant::now() + timeout;
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = Some(exit);
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
    if status.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    for _ in 0..readers {
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok((true, bytes)) => stderr = bytes,
            Ok((false, bytes)) => stdout = bytes,
            Err(_) => break,
        }
    }
    let status = status.ok_or(RunError::Timeout)?;
    Ok((
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    ))
}

fn run_bounded(
    path: &Path,
    dirs: &[PathBuf],
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Option<(String, String)> {
    run_command(path, dirs, args, timeout, max_bytes, &[])
        .ok()
        .map(|(_, out, err)| (out, err))
}

fn probe_version(path: &Path, dirs: &[PathBuf]) -> Option<String> {
    let (stdout, stderr) = run_bounded(path, dirs, &["--version"], VERSION_TIMEOUT, MAX_VERSION_BYTES)?;
    parse_version(&stdout).or_else(|| parse_version(&stderr))
}

fn probe_auth_status(provider: &str, path: &Path, dirs: &[PathBuf]) -> &'static str {
    match provider {
        "claude" => match run_bounded(
            path,
            dirs,
            &["auth", "status", "--json"],
            AUTH_TIMEOUT,
            MAX_AUTH_BYTES,
        ) {
            Some((stdout, _)) => parse_claude_auth(&stdout),
            None => "Unknown",
        },
        "codex" => match run_bounded(
            path,
            dirs,
            &["login", "status"],
            AUTH_TIMEOUT,
            MAX_AUTH_BYTES,
        ) {
            Some((stdout, stderr)) => {
                let auth = parse_codex_auth(&stdout);
                if auth == "Unknown" {
                    parse_codex_auth(&stderr)
                } else {
                    auth
                }
            }
            None => "Unknown",
        },
        _ => "Unknown",
    }
}

/// Only the `loggedIn` boolean from `claude auth status --json`; any other
/// output, field or shape stays Unknown and is never surfaced.
fn parse_claude_auth(text: &str) -> &'static str {
    for line in text.lines().rev() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            if let Some(logged_in) = value.get("loggedIn").and_then(Value::as_bool) {
                return if logged_in { "Authenticated" } else { "NotAuthenticated" };
            }
        }
    }
    "Unknown"
}

/// Recognize only the exact known `codex login status` positive and negative
/// lines; raw output is never returned or logged.
fn parse_codex_auth(text: &str) -> &'static str {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let lower = line.to_ascii_lowercase();
    if lower == "not logged in" {
        "NotAuthenticated"
    } else if lower == "logged in" || lower.starts_with("logged in using ") {
        "Authenticated"
    } else {
        "Unknown"
    }
}

/// User-visible version is numeric only (`2.1.3`, `0.5.0`); anything else is dropped.
pub(super) fn parse_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let bytes = line.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if !bytes[index].is_ascii_digit() {
                index += 1;
                continue;
            }
            let start = index;
            let mut dots = 0;
            while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
                if bytes[index] == b'.' {
                    dots += 1;
                }
                index += 1;
            }
            let token = line[start..index].trim_end_matches('.');
            if dots > 0 && !token.is_empty() && token.len() <= MAX_VERSION_CHARS {
                return Some(token.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn canonical(path: &Path) -> PathBuf {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tyller-usage-inventory-{}-{tag}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_script(path: &Path, body: &str) {
        fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn home_local_bin_is_found_in_approved_bin() {
        let dir = temp_dir("home-local-bin");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let tool = bin.join("claude");
        write_script(&tool, "echo 2.1.3");
        let env = std::env::join_paths([bin.clone()]).unwrap();

        let dirs = trusted_paths(Some(env), Some(&home));
        assert!(dirs.contains(&canonical(&bin)));
        let found = find_tool("claude", &dirs, Some(&home)).expect("found in approved bin");
        assert_eq!(found, canonical(&tool));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn planted_program_in_project_folder_named_in_path_is_refused() {
        let dir = temp_dir("project-path");
        let home = dir.join("home");
        let project = dir.join("project");
        let planted = project.join("bin");
        let local_bin = home.join(".local").join("bin");
        fs::create_dir_all(&planted).unwrap();
        fs::create_dir_all(project.join("node_modules").join(".bin")).unwrap();
        fs::create_dir_all(&local_bin).unwrap();
        write_script(&planted.join("claude"), "echo 1.0.0");
        let env = std::env::join_paths([
            PathBuf::from("relative/bin"),
            PathBuf::from("."),
            project.clone(),
            project.join("node_modules").join(".bin"),
            planted.clone(),
            local_bin.clone(),
        ])
        .unwrap();

        let dirs = trusted_paths(Some(env), Some(&home));
        let canonical_project = canonical(&project);
        assert!(!dirs.iter().any(|d| !d.is_absolute()));
        assert!(!dirs.iter().any(|d| d.starts_with(&canonical_project)));
        assert!(dirs.contains(&canonical(&local_bin)));
        assert!(find_tool("claude", &[canonical(&planted)], Some(&home)).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_tool_resolves_trusted_executable_only() {
        let dir = temp_dir("find");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let tool = bin.join("claude");
        write_script(&tool, "echo 1.0.0");
        let dirs = vec![canonical(&bin)];
        let found = find_tool("claude", &dirs, Some(&home));
        assert_eq!(found.unwrap(), canonical(&tool));
        assert!(find_tool("codex", &dirs, Some(&home)).is_none());
        // Arbitrary directory outside approved install locations is rejected.
        let arbitrary = dir.join("bin");
        fs::create_dir_all(&arbitrary).unwrap();
        let bogus = arbitrary.join("claude");
        write_script(&bogus, "echo 1.0.0");
        assert!(find_tool("claude", &[canonical(&arbitrary)], Some(&home)).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn untrusted_symlink_is_ignored() {
        let dir = temp_dir("symlink");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        let outside = dir.join("outside");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let real = outside.join("codex");
        write_script(&real, "echo 1.0.0");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, bin.join("codex")).unwrap();
            assert!(find_tool("codex", &[canonical(&bin)], Some(&home)).is_none());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn claude_and_npm_symlinks_inside_trusted_installations_resolve() {
        let dir = temp_dir("trusted-links");
        let home = dir.join("home");
        let local_bin = home.join(".local").join("bin");
        let versions = home.join(".local").join("share").join("claude").join("versions");
        fs::create_dir_all(&local_bin).unwrap();
        fs::create_dir_all(&versions).unwrap();
        let binary = versions.join("2.1.3");
        write_script(&binary, "echo '2.1.3 (Claude Code)'");
        std::os::unix::fs::symlink(&binary, local_bin.join("claude")).unwrap();
        let dirs = vec![canonical(&local_bin)];
        let found = find_tool("claude", &dirs, Some(&home)).unwrap();
        assert_eq!(found, canonical(&binary));

        // npm global bin: <prefix>/bin/claude -> <prefix>/lib/node_modules/@anthropic-ai/claude-code/cli.js
        let prefix = home.join(".npm-global");
        let prefix_bin = prefix.join("bin");
        let pkg = prefix.join("lib").join("node_modules").join("@anthropic-ai").join("claude-code");
        fs::create_dir_all(&prefix_bin).unwrap();
        fs::create_dir_all(&pkg).unwrap();
        let cli = pkg.join("cli.js");
        write_script(&cli, "echo 2.1.4");
        std::os::unix::fs::symlink(&cli, prefix_bin.join("claude")).unwrap();
        assert_eq!(find_tool("claude", &[canonical(&prefix_bin)], Some(&home)).unwrap(), canonical(&cli));

        // project node_modules/.bin is never an approved install location.
        let npm_bin = dir.join("node_modules").join(".bin");
        let npm_pkg = dir.join("node_modules").join("claude-code");
        fs::create_dir_all(&npm_bin).unwrap();
        fs::create_dir_all(&npm_pkg).unwrap();
        let npm_cli = npm_pkg.join("cli.js");
        write_script(&npm_cli, "echo 2.1.5");
        std::os::unix::fs::symlink(&npm_cli, npm_bin.join("claude")).unwrap();
        assert!(find_tool("claude", &[canonical(&npm_bin)], Some(&home)).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn world_writable_approved_dir_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("world");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let tool = bin.join("claude");
        write_script(&tool, "echo 1.0.0");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o777)).unwrap();
        let dirs = trusted_paths(None, Some(&home));
        assert!(!dirs.contains(&canonical(&bin)));
        assert!(find_tool("claude", &[canonical(&bin)], Some(&home)).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_parsing_numeric_only_and_bounded() {
        assert_eq!(parse_version("2.1.3 (Claude Code)\n"), Some("2.1.3".to_string()));
        assert_eq!(parse_version("\n  codex-cli 0.5.0  \nmore"), Some("0.5.0".to_string()));
        assert_eq!(parse_version("1.0.0-beta.1"), Some("1.0.0".to_string()));
        assert_eq!(parse_version("   \n"), None);
        assert_eq!(parse_version("no digits here"), None);
        assert_eq!(parse_version("1.0\u{0000}\u{0007}"), Some("1.0".to_string()));
        let long = format!("1.{}", "2".repeat(500));
        assert!(parse_version(&long).is_none());
    }

    #[test]
    fn auth_parsers_only_recognize_known_shapes() {
        assert_eq!(parse_claude_auth("{\"loggedIn\":true,\"email\":\"a@b\"}"), "Authenticated");
        assert_eq!(parse_claude_auth("{\"loggedIn\":false}"), "NotAuthenticated");
        assert_eq!(parse_claude_auth("{\"email\":\"a@b\"}"), "Unknown");
        assert_eq!(parse_claude_auth("not json"), "Unknown");
        assert_eq!(parse_codex_auth("Logged in using ChatGPT\n"), "Authenticated");
        assert_eq!(parse_codex_auth("Logged in using an API key - sk-secret\n"), "Authenticated");
        assert_eq!(parse_codex_auth("Not logged in\n"), "NotAuthenticated");
        assert_eq!(parse_codex_auth("Logged out\n"), "Unknown");
        assert_eq!(parse_codex_auth(""), "Unknown");
    }

    #[cfg(unix)]
    #[test]
    fn probes_fake_cli_without_touching_real_accounts() {
        let dir = temp_dir("fake-cli");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        write_script(
            &claude,
            "if [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":true}'; else echo '2.1.3 (Claude Code)'; fi",
        );
        let codex = bin.join("codex");
        write_script(
            &codex,
            "if [ \"$1\" = \"login\" ]; then echo 'Not logged in'; else echo 'codex-cli 0.5.0'; fi",
        );
        let agy = bin.join("agy");
        write_script(&agy, "echo 'agy 1.5.22'");
        let dirs = vec![canonical(&bin)];
        let claude_path = find_tool("claude", &dirs, Some(&home)).unwrap();
        assert_eq!(probe_version(&claude_path, &dirs), Some("2.1.3".to_string()));
        assert_eq!(probe_auth_status("claude", &claude_path, &dirs), "Authenticated");
        let codex_path = find_tool("codex", &dirs, Some(&home)).unwrap();
        assert_eq!(probe_version(&codex_path, &dirs), Some("0.5.0".to_string()));
        assert_eq!(probe_auth_status("codex", &codex_path, &dirs), "NotAuthenticated");
        let agy_path = find_tool("agy", &dirs, Some(&home)).unwrap();
        assert_eq!(probe_version(&agy_path, &dirs), Some("1.5.22".to_string()));
        assert_eq!(probe_auth_status("agy", &agy_path, &dirs), "Unknown");

        let noisy = bin.join("noisy");
        write_script(
            &noisy,
            "i=0; while [ $i -lt 2000 ]; do echo 'line of bogus output'; i=$((i+1)); done; echo '9.9.9'",
        );
        let noisy_dirs = vec![canonical(&bin)];
        // Output past the byte cap is truncated and yields no version.
        assert_eq!(probe_version(&noisy, &noisy_dirs), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn codex_login_status_reads_stderr() {
        let dir = temp_dir("codex-stderr");
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let codex = bin.join("codex");
        write_script(&codex, "echo 'Logged in using ChatGPT' >&2");
        let dirs = vec![canonical(&bin)];
        assert_eq!(probe_auth_status("codex", &codex, &dirs), "Authenticated");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn spawned_descendant_holding_stdout_does_not_hang() {
        let dir = temp_dir("descendant");
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let tool = bin.join("claude");
        // Parent exits immediately while a background child keeps stdout open.
        write_script(&tool, "(/bin/sleep 30) & echo 1.0.0; exit 0");
        let dirs = vec![canonical(&bin)];
        let started = Instant::now();
        let _ = run_bounded(
            &tool,
            &dirs,
            &["--version"],
            Duration::from_millis(300),
            MAX_VERSION_BYTES,
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn slow_cli_times_out_with_unknown() {
        let dir = temp_dir("timeout");
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        // PATH is cleared for probes, so exec an absolute binary.
        write_script(&claude, "exec /bin/sleep 30");
        let dirs = vec![canonical(&bin)];
        let started = Instant::now();
        let auth = probe_auth_status("claude", &claude, &dirs);
        assert_eq!(auth, "Unknown");
        assert!(started.elapsed() < AUTH_TIMEOUT + Duration::from_secs(2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn wait_idle(env: Option<OsString>, home: Option<PathBuf>, now: Instant) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let values = clients_at(env.clone(), home.clone(), false, now);
            if values.iter().all(|value| value["inventoryPending"] != json!(true)) {
                return values;
            }
            assert!(Instant::now() < deadline, "inventory did not settle");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn rows_appear_at_once_and_versions_fill_without_blocking_lock() {
        let dir = temp_dir("async-inventory");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        write_script(&bin.join("claude"), "sleep 0.6; echo '2.1.3 (Claude Code)'");
        write_script(&bin.join("codex"), "echo 'codex-cli 0.5.0'");
        write_script(&bin.join("agy"), "echo 'agy 1.5.22'");
        let env = std::env::join_paths([bin.clone()]).unwrap();
        let t0 = Instant::now();
        let started = Instant::now();
        let initial = clients_at(Some(env.clone()), Some(home.clone()), false, t0);
        assert!(started.elapsed() < Duration::from_millis(250));
        let claude = initial.iter().find(|row| row["provider"] == json!("claude")).unwrap();
        assert_eq!(claude["installed"], json!(true));
        assert_eq!(claude["version"], Value::Null);
        assert_eq!(claude["inventoryPending"], json!(true));

        let second_started = Instant::now();
        let again = clients_at(
            Some(env.clone()),
            Some(home.clone()),
            false,
            t0 + Duration::from_millis(10),
        );
        assert!(second_started.elapsed() < Duration::from_millis(150));
        let claude_again = again.iter().find(|row| row["provider"] == json!("claude")).unwrap();
        assert_eq!(claude_again["inventoryPending"], json!(true));

        let settled = wait_idle(Some(env), Some(home), t0);
        let version_of = |provider: &str| {
            settled
                .iter()
                .find(|row| row["provider"] == json!(provider))
                .unwrap()
                .clone()
        };
        assert_eq!(version_of("claude")["version"], json!("2.1.3"));
        assert_eq!(version_of("codex")["version"], json!("0.5.0"));
        assert_eq!(version_of("agy")["version"], json!("1.5.22"));
        assert_eq!(version_of("claude")["inventoryPending"], json!(false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cooldown_limits_explicit_refresh_and_auth_is_probed_once() {
        let dir = temp_dir("async-cooldown");
        let home = dir.join("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("claude.log");
        write_script(
            &bin.join("claude"),
            &"echo \"$*\" >> \"LOGFILE\"\nif [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":true}'; else echo '2.1.3 (Claude Code)'; fi"
                .replace("LOGFILE", &log.to_string_lossy()),
        );
        let env = std::env::join_paths([bin]).unwrap();
        let t0 = Instant::now();
        clients_at(Some(env.clone()), Some(home.clone()), false, t0);
        let settled = wait_idle(Some(env.clone()), Some(home.clone()), t0);
        let claude = settled.iter().find(|row| row["provider"] == json!("claude")).unwrap();
        assert_eq!(claude["version"], json!("2.1.3"));
        assert_eq!(claude["auth"], json!("Unknown"));
        let lines = || fs::read_to_string(&log).unwrap().lines().count();
        assert_eq!(lines(), 1);

        // First explicit refresh after a passive read checks auth once.
        let refreshed = clients_at(
            Some(env.clone()),
            Some(home.clone()),
            true,
            t0 + Duration::from_millis(50),
        );
        assert_eq!(
            refreshed.iter().find(|row| row["provider"] == json!("claude")).unwrap()["inventoryPending"],
            json!(true)
        );
        let settled = wait_idle(Some(env.clone()), Some(home.clone()), t0 + Duration::from_millis(50));
        let claude = settled.iter().find(|row| row["provider"] == json!("claude")).unwrap();
        assert_eq!(claude["auth"], json!("Authenticated"));
        assert_eq!(lines(), 3);

        // Inside the cooldown an explicit refresh reuses the cache.
        clients_at(
            Some(env.clone()),
            Some(home.clone()),
            true,
            t0 + Duration::from_millis(100),
        );
        assert_eq!(lines(), 3);

        // After the cooldown it probes again.
        clients_at(
            Some(env.clone()),
            Some(home.clone()),
            true,
            t0 + REFRESH_COOLDOWN + Duration::from_secs(1),
        );
        let _ = wait_idle(
            Some(env),
            Some(home),
            t0 + REFRESH_COOLDOWN + Duration::from_secs(1),
        );
        assert_eq!(lines(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_shape_auth_unknown_by_default() {
        let c = client("claude", Some("1.0".to_string()), Some(true), None);
        assert_eq!(c["provider"], json!("claude"));
        assert_eq!(c["installed"], json!(true));
        assert_eq!(c["version"], json!("1.0"));
        assert_eq!(c["auth"], json!("Unknown"));
        assert_eq!(c["quotas"], json!([]));
        assert_eq!(c["inventoryPending"], json!(false));
        let missing = client("codex", None, Some(false), None);
        assert_eq!(missing["installed"], json!(false));
        assert_eq!(missing["version"], Value::Null);
        assert_eq!(fallback().len(), 3);
    }
}

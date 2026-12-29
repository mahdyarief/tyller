//! Trusted-PATH CLI inventory for Claude Code and Codex.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PROVIDERS: [&str; 4] = ["claude", "codex", "agy", "commandcode"];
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
    clients_at(
        std::env::var_os("PATH"),
        home_dir(),
        refresh,
        Instant::now(),
    )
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
    client_with_pending(
        provider,
        installed.unwrap_or(version.is_some()),
        version.as_deref(),
        auth.unwrap_or("Unknown"),
        false,
    )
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
            child
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
        (
            true,
            child
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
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
    let (stdout, stderr) = run_bounded(
        path,
        dirs,
        &["--version"],
        VERSION_TIMEOUT,
        MAX_VERSION_BYTES,
    )?;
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
                return if logged_in {
                    "Authenticated"
                } else {
                    "NotAuthenticated"
                };
            }
        }
    }
    "Unknown"
}

/// Recognize only the exact known `codex login status` positive and negative
/// lines; raw output is never returned or logged.
fn parse_codex_auth(text: &str) -> &'static str {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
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

mod paths;

use paths::{cli_command, home_dir, read_bounded};
pub(super) use paths::{find_tool, trusted_paths};

#[cfg(test)]
mod tests;

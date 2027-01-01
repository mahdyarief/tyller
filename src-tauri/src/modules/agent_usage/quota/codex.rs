use super::super::agents::{accounts, CODEX_DATA, CODEX_FOLDER};
use super::super::{inventory, profiles};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

use serde_json::json;

use super::*;

// ---------------------------------------------------------------------------
// Codex

fn codex_command(path: &Path, dirs: &[PathBuf], deps: &Deps) -> Option<Command> {
    let path_env = std::env::join_paths(dirs).ok()?;
    let mut command = Command::new(path);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("PATH", path_env)
        .arg("app-server")
        .arg("-c")
        .arg("approval_policy=\"never\"")
        .arg("-c")
        .arg("sandbox_mode=\"read-only\"");
    for key in [
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        CODEX_FOLDER,
        CODEX_DATA,
        "XDG_CONFIG_HOME",
    ] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                command.env(key, value);
            }
        }
    }
    if let Some(home) = &deps.home {
        command.env("HOME", home);
    }
    if let Some(folder) = &deps.folder {
        command.env(CODEX_FOLDER, folder);
        // As at a start: a place the person chose is shared already.
        let chosen = std::env::var_os(CODEX_DATA).is_some_and(|set| !set.is_empty());
        let (_, agent) = accounts("codex")?;
        let data = profiles::data(agent, deps.home.as_deref()?);
        if let Some((name, folder)) = data.filter(|_| !chosen) {
            command.env(name, folder);
        }
    }
    for (key, value) in &deps.proxy_env {
        command.env(key, value);
    }
    if let Some(parent) = path.parent() {
        command.current_dir(parent);
    }
    Some(command)
}

fn kill_child(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            kill_child(&mut child);
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

fn codex_send(stdin: &mut impl Write, message: &Value) {
    let _ = writeln!(stdin, "{message}");
    let _ = stdin.flush();
}

/// The sentence for an error, which itself is never shown: it can name the
/// account or a folder. `signed_in` is what `account/read` said before.
fn codex_failure(text: &str, signed_in: bool) -> &'static str {
    let lower = text.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    if has(&["429", "too many requests"]) {
        return CODEX_RATE_LIMITED;
    }
    let refused = has(&[
        "not logged in",
        "login",
        "sign in",
        "signin",
        "unauthorized",
        "authentication",
        "api key",
        "401",
        "chatgpt session",
        "could not be refreshed",
    ]);
    match (refused, signed_in) {
        (true, true) => CODEX_EXPIRED,
        (true, false) => CODEX_SIGNED_OUT,
        _ => CODEX_FAILED,
    }
}

/// What `account/read` says. Its email is never taken.
#[derive(Default)]
struct CodexAccount {
    signed_in: bool,
    signed_out: bool,
    plan: Option<String>,
}

fn codex_account(result: Option<&Value>) -> CodexAccount {
    let Some(result) = result else {
        return CodexAccount::default();
    };
    let account = result.get("account").filter(|account| account.is_object());
    let needs_login = result.get("requiresOpenaiAuth") == Some(&Value::Bool(true));
    CodexAccount {
        signed_in: account.is_some(),
        signed_out: account.is_none() && needs_login,
        plan: account.and_then(codex_plan),
    }
}

fn codex_plan(value: &Value) -> Option<String> {
    plan_name(value.get("planType")?.as_str()?)
}

pub(in crate::modules::agent_usage) fn fetch_codex(deps: &Deps, now: u64) -> Stored {
    let dirs = deps.dirs();
    let Some(path) = inventory::find_tool("codex", &dirs, deps.home.as_deref()) else {
        return failure(CODEX_FAILED, now);
    };
    let Some(mut command) = codex_command(&path, &dirs, deps) else {
        return failure(CODEX_FAILED, now);
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let Ok(child) = command.spawn() else {
        return failure(CODEX_FAILED, now);
    };
    let mut guard = ChildGuard::new(child);
    #[cfg(test)]
    if PANIC_CODEX.swap(false, Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
        panic!("injected codex child panic");
    }
    let child = guard.child.as_mut().expect("codex child present");
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return failure(CODEX_FAILED, now);
    };
    let (sender, receiver) = mpsc::sync_channel::<String>(64);
    let capped = stdout.take(MAX_CODEX_BYTES as u64);
    let reader = std::thread::Builder::new().spawn(move || {
        let reader = BufReader::new(capped);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    if reader.is_err() {
        return failure(CODEX_FAILED, now);
    }
    let (stderr_sender, stderr_receiver) = mpsc::sync_channel::<String>(1);
    let stderr_reader = std::thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.take(64 * 1024).read_to_end(&mut bytes);
        let _ = stderr_sender.send(String::from_utf8_lossy(&bytes).into_owned());
    });

    let deadline = Instant::now() + deps.codex_timeout;
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "clientInfo": { "name": "tyller", "version": "1.0.0" } }
    });
    codex_send(&mut stdin, &init);

    let mut initialized = false;
    let mut result: Option<Value> = None;
    let mut error_message: Option<String> = None;
    let mut timed_out = false;
    let mut account = CodexAccount::default();
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            timed_out = true;
            break;
        };
        match receiver.recv_timeout(remaining) {
            Ok(line) => {
                let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let Some(id) = message.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                if id == 3 {
                    account = codex_account(message.get("result"));
                    if account.signed_out {
                        break;
                    }
                    continue;
                }
                if message.get("error").is_some() {
                    error_message = message
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    break;
                }
                if id == 1 {
                    initialized = true;
                    codex_send(
                        &mut stdin,
                        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                    );
                    // An older Codex refuses this one; the quota is read anyway.
                    codex_send(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "account/read",
                            "params": { "refreshToken": false }
                        }),
                    );
                    codex_send(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "account/rateLimits/read",
                            "params": {}
                        }),
                    );
                } else if id == 2 && initialized {
                    result = message.get("result").cloned();
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(stdin);
    drop(receiver);
    // A grandchild that leaves the process group can keep the reader thread until
    // it exits; the reader still holds at most MAX_CODEX_BYTES.
    guard.kill();
    let stderr_text = stderr_receiver
        .recv_timeout(Duration::from_millis(200))
        .unwrap_or_default();
    drop(stderr_reader);
    // The usage reply asks the provider; the account reply is what the login says.
    let plan = result
        .as_ref()
        .and_then(|result| codex_plan(result.get("rateLimits")?))
        .or(account.plan);
    let windows = result
        .as_ref()
        .map(|result| map_codex_usage(result, now))
        .unwrap_or_default();
    let stored = if account.signed_out {
        failure(CODEX_SIGNED_OUT, now)
    } else if timed_out {
        failure(CODEX_TIMEOUT_NOTE, now)
    } else if result.is_none() {
        let combined = format!("{} {}", error_message.as_deref().unwrap_or(""), stderr_text);
        failure(codex_failure(&combined, account.signed_in), now)
    } else if windows.is_empty() {
        failure(CODEX_FAILED, now)
    } else {
        stored_windows(windows, now)
    };
    Stored { plan, ..stored }
}

fn codex_duration_kind(raw: &Value) -> Option<u8> {
    let minutes = raw.get("windowDurationMins").and_then(Value::as_f64)?;
    if !minutes.is_finite() {
        return None;
    }
    if (minutes - 300.0).abs() <= 1.0 {
        Some(0)
    } else if (minutes - 10080.0).abs() <= 1.0 {
        Some(1)
    } else {
        None
    }
}

fn codex_usable(raw: Option<&Value>) -> Option<&Value> {
    let raw = raw?;
    raw.get("usedPercent")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map(|_| raw)
}

fn codex_window_minutes(raw: &Value, fallback: u64) -> u64 {
    raw.get("windowDurationMins")
        .and_then(Value::as_f64)
        .filter(|minutes| minutes.is_finite() && *minutes > 0.0)
        .map(|minutes| minutes.round().clamp(1.0, u64::MAX as f64) as u64)
        .unwrap_or(fallback)
}

fn map_codex_window(raw: &Value, fallback_minutes: u64, at: u64) -> Option<Window> {
    let percent = raw.get("usedPercent").and_then(Value::as_f64)?;
    if !percent.is_finite() {
        return None;
    }
    Some(Window {
        window_minutes: codex_window_minutes(raw, fallback_minutes),
        used_percent: percent.clamp(0.0, 100.0),
        resets_at: raw.get("resetsAt").and_then(parse_resets_at),
        at,
        label: None,
    })
}

pub(super) fn map_codex_usage(result: &Value, at: u64) -> Vec<Window> {
    let limits = match result.get("rateLimits").and_then(Value::as_object) {
        Some(limits) => limits,
        None => return Vec::new(),
    };
    let primary = codex_usable(limits.get("primary"));
    let secondary = codex_usable(limits.get("secondary"));
    let mut session: Option<&Value> = None;
    let mut weekly: Option<&Value> = None;
    for window in [primary, secondary].into_iter().flatten() {
        match codex_duration_kind(window) {
            Some(0) if session.is_none() => session = Some(window),
            Some(1) if weekly.is_none() => weekly = Some(window),
            Some(_) => {}
            None => {}
        }
    }
    if session.is_none() {
        if let Some(primary) = primary {
            if codex_duration_kind(primary).is_none() {
                session = Some(primary);
            }
        }
    }
    if weekly.is_none() {
        if let Some(secondary) = secondary {
            if codex_duration_kind(secondary).is_none() {
                weekly = Some(secondary);
            }
        }
    }
    let mut windows = Vec::new();
    if let Some(window) = session.and_then(|raw| map_codex_window(raw, 300, at)) {
        windows.push(window);
    }
    if let Some(window) = weekly.and_then(|raw| map_codex_window(raw, 10080, at)) {
        windows.push(window);
    }
    windows
}

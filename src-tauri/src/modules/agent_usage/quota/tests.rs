use super::agy::*;
use super::codex::*;
use super::*;
use serde_json::json;
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

#[cfg(unix)]
mod accounts;
mod commandcode;
#[cfg(unix)]
mod default_login;
mod status;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_home(tag: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tyller-quota-{}-{tag}-{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

/// Unix only: the fake programs are shell scripts.
#[cfg(unix)]
fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    write_file(path, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn credential(token: &str, expires_at: u64) -> String {
    json!({
        "claudeAiOauth": { "accessToken": token, "expiresAt": expires_at }
    })
    .to_string()
}

fn config(home: &Path, endpoint: &str) -> Deps {
    Deps {
        home: Some(home.to_path_buf()),
        path_env: None,
        config_dir: None,
        account: None,
        folder: None,
        claude_endpoint: endpoint.to_string(),
        commandcode_endpoint: endpoint.trim_end_matches("/api/oauth/usage").to_string(),
        commandcode_key: None,
        claude_timeout: Duration::from_millis(400),
        codex_timeout: Duration::from_millis(500),
        agy_version_timeout: Duration::from_millis(400),
        agy_timeout: Duration::from_millis(500),
        keychain_program: None,
        keychain_timeout: Duration::from_millis(300),
        proxy_env: Vec::new(),
    }
}

struct Server {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
    count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

type HttpReply = (u16, Vec<(String, String)>, String, u64);

impl Server {
    fn start(responses: Vec<HttpReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (req_log, hits, stop_flag) =
            (Arc::clone(&requests), Arc::clone(&count), Arc::clone(&stop));
        thread::spawn(move || {
            let mut index = 0usize;
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // On macOS an accepted socket inherits O_NONBLOCK from the listener.
                        stream.set_nonblocking(false).unwrap();
                        use std::io::Read as _;
                        use std::time::Duration as StdDuration;
                        let _ = stream.set_read_timeout(Some(StdDuration::from_millis(500)));
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 1024];
                        while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let request = String::from_utf8_lossy(&buffer).to_lowercase();
                        hits.fetch_add(1, Ordering::SeqCst);
                        req_log.lock().unwrap().push(request);
                        let Some(response) = responses.get(index) else {
                            break;
                        };
                        index += 1;
                        if response.3 > 0 {
                            thread::sleep(StdDuration::from_millis(response.3));
                        }
                        let mut payload = format!(
                            "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                            response.0,
                            response.2.len()
                        );
                        for (name, value) in &response.1 {
                            payload.push_str(&format!("{name}: {value}\r\n"));
                        }
                        payload.push_str("Connection: close\r\n\r\n");
                        let _ = stream.write_all(payload.as_bytes());
                        let _ = stream.write_all(response.2.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Server {
            url: format!("http://{address}/api/oauth/usage"),
            requests,
            count,
            stop,
        }
    }

    fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(
            self.url
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap(),
        );
    }
}

fn wait_done(deps: &Deps, provider: &str, now: u64) -> Reading {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let reading = reading_with(deps, provider, false, now);
        if !reading.pending {
            return reading;
        }
        assert!(Instant::now() < deadline, "quota reading did not finish");
        thread::sleep(Duration::from_millis(5));
    }
}

fn assert_no_token(reading: &Reading, token: &str) {
    assert!(!format!("{reading:?}").contains(token));
    assert!(!serde_json::to_string(&reading.quotas)
        .unwrap()
        .contains(token));
    assert!(!format!("{:?}", reading.note).contains(token));
}

#[test]
fn claude_request_headers_and_window_mapping() {
    let home = temp_home("claude-request");
    let token = "sk-ant-oat-secret-123";
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential(token, 9_000_000_000_000),
    );
    let body = json!({
        "five_hour": { "utilization": 42.5, "resets_at": "2027-01-15T08:00:00Z" },
        "seven_day": { "used_percentage": 10, "resets_at": 1_800_000_000u64 },
        "limits": [{
            "kind": "weekly_scoped",
            "percent": 12,
            "resets_at": 1_800_000_000u64,
            "scope": { "model": { "display_name": "Fable" } }
        }]
    })
    .to_string();
    let server = Server::start(vec![(200, vec![], body, 0)]);
    let deps = config(&home, &server.url);
    let now = 1_700_000_000_000u64;
    let reading = wait_done(&deps, "claude", now);
    assert_eq!(reading.quotas.len(), 3);
    assert_eq!(reading.quotas[0]["windowMinutes"], json!(300));
    assert_eq!(reading.quotas[0]["usedPercent"], json!(42.5));
    assert_eq!(reading.quotas[0]["resetsAt"], json!(1_800_000_000_000u64));
    assert_eq!(reading.quotas[1]["windowMinutes"], json!(10080));
    assert_eq!(reading.quotas[2]["label"], json!("Fable"));
    assert_eq!(reading.quotas[2]["usedPercent"], json!(12.0));
    assert_eq!(server.count(), 1);
    let request = &server.requests()[0];
    assert!(request.starts_with("get /api/oauth/usage http/"));
    assert!(request.contains(&format!("authorization: bearer {}", token.to_lowercase())));
    assert!(request.contains("anthropic-beta: oauth-2025-04-20"));
    assert!(request.contains("accept: application/json"));
    assert_no_token(&reading, token);
    let stored = fs::read_to_string(home.join(".claude").join(".credentials.json")).unwrap();
    assert!(stored.contains(token));
    drop(server);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn claude_mapping_missing_null_and_out_of_range() {
    let at = 1234u64;
    let value = json!({
        "five_hour": null,
        "seven_day": { "utilization": 150, "resets_at": -5 },
        "fable_weekly": { "utilization": -20, "resets_at": "not-a-date" },
        "limits": [{ "kind": "weekly_scoped", "percent": null }]
    });
    let windows = map_claude_usage(&value, at).unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].window_minutes, 10080);
    assert_eq!(windows[0].used_percent, 100.0);
    assert_eq!(windows[0].resets_at, None);
    assert_eq!(windows[1].label.as_deref(), Some("Fable"));
    assert_eq!(windows[1].used_percent, 0.0);
    assert_eq!(windows[1].resets_at, None);

    let empty = map_claude_usage(&json!({ "five_hour": {}, "seven_day": null }), at).unwrap();
    assert!(empty.is_empty());
}

#[test]
fn claude_expired_and_refused_holds_until_credentials_change() {
    let home = temp_home("claude-expired");
    let token = "token-expired-abc";
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential(token, 9_000_000_000_000),
    );
    let server = Server::start(vec![
        (401, vec![], String::new(), 0),
        (
            200,
            vec![],
            json!({ "five_hour": { "utilization": 5 } }).to_string(),
            0,
        ),
    ]);
    let deps = config(&home, &server.url);
    let now = 1_700_000_000_000u64;
    let reading = wait_done(&deps, "claude", now);
    assert_eq!(reading.note.as_deref(), Some(CLAUDE_EXPIRED));

    // While the credentials file is unchanged the refused token causes no new request.
    let held = reading_with(&deps, "claude", true, now + 600_000);
    assert_eq!(held.note.as_deref(), Some(CLAUDE_EXPIRED));
    assert!(!held.pending);
    assert_eq!(server.count(), 1);

    // Renewed credentials lift the hold and are fetched with the new token.
    let fresh = "token-renewed-xyz";
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential(fresh, 9_000_000_000_000),
    );
    let retried = reading_with(&deps, "claude", false, now + 700_000);
    assert!(retried.pending);
    let done = wait_done(&deps, "claude", now + 700_001);
    assert_eq!(done.quotas[0]["usedPercent"], json!(5.0));
    assert_eq!(server.count(), 2);
    assert!(server.requests()[1].contains(&format!("bearer {}", fresh.to_lowercase())));
    assert_no_token(&done, token);
    assert_no_token(&done, fresh);

    // Locally expired token never reaches the server.
    let local = temp_home("claude-local-expired");
    write_file(
        &local.join(".claude").join(".credentials.json"),
        &credential("tok", 1_000),
    );
    let local_deps = config(&local, &server.url);
    let expired = wait_done(&local_deps, "claude", now);
    assert_eq!(expired.note.as_deref(), Some(CLAUDE_EXPIRED));
    assert_eq!(server.count(), 2);
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&local);
}

#[test]
fn claude_rate_limit_timeout_garbage_and_signed_out() {
    let now = 1_700_000_000_000u64;

    // 429 waits for Retry-After before asking again.
    let home = temp_home("claude-429");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("t429", 9_000_000_000_000),
    );
    let server = Server::start(vec![
        (
            429,
            vec![("Retry-After".into(), "2".into())],
            "{}".into(),
            0,
        ),
        (
            200,
            vec![],
            json!({ "five_hour": { "utilization": 7 } }).to_string(),
            0,
        ),
    ]);
    let deps = config(&home, &server.url);
    let limited = wait_done(&deps, "claude", now);
    assert_eq!(limited.note.as_deref(), Some(CLAUDE_RATE_LIMITED));
    assert_eq!(server.count(), 1);
    let after = reading_with(&deps, "claude", false, now + 1_000);
    assert!(!after.pending);
    assert_eq!(server.count(), 1);
    let before_end = reading_with(&deps, "claude", false, now + MIN_RETRY_HOLD_MS - 1);
    assert!(!before_end.pending);
    assert_eq!(server.count(), 1);
    let at_end = reading_with(&deps, "claude", false, now + MIN_RETRY_HOLD_MS);
    assert!(at_end.pending);
    let recovered = wait_done(&deps, "claude", now + MIN_RETRY_HOLD_MS + 1);
    assert_eq!(recovered.quotas[0]["usedPercent"], json!(7.0));

    // Timeout maps to a fixed sentence and never raw detail.
    let slow = Server::start(vec![(200, vec![], "{}".into(), 1_500)]);
    let timeout_home = temp_home("claude-timeout");
    write_file(
        &timeout_home.join(".claude").join(".credentials.json"),
        &credential("tt", 9_000_000_000_000),
    );
    let mut timeout_deps = config(&timeout_home, &slow.url);
    timeout_deps.claude_timeout = Duration::from_millis(120);
    let timed = wait_done(&timeout_deps, "claude", now);
    assert_eq!(timed.note.as_deref(), Some(CLAUDE_TIMEOUT_NOTE));

    // Garbage 200 body maps to a fixed sentence.
    let garbage = Server::start(vec![(200, vec![], "not json at all".into(), 0)]);
    let garbage_home = temp_home("claude-garbage");
    write_file(
        &garbage_home.join(".claude").join(".credentials.json"),
        &credential("tg", 9_000_000_000_000),
    );
    let garbage_deps = config(&garbage_home, &garbage.url);
    let bad = wait_done(&garbage_deps, "claude", now);
    assert_eq!(bad.note.as_deref(), Some(CLAUDE_GARBAGE));

    // No credentials file and an API-key-only record both say signed out, with no request.
    let none_home = temp_home("claude-none");
    let none_server = Server::start(vec![(200, vec![], "{}".into(), 0)]);
    let none_deps = config(&none_home, &none_server.url);
    let signed_out = wait_done(&none_deps, "claude", now);
    assert_eq!(signed_out.note.as_deref(), Some(CLAUDE_SIGNED_OUT));
    assert_eq!(none_server.count(), 0);
    write_file(
        &none_home.join(".claude").join(".credentials.json"),
        "{\"claudeAiOauth\":{}}",
    );
    let api_key = wait_done(&none_deps, "claude", now);
    assert_eq!(api_key.note.as_deref(), Some(CLAUDE_SIGNED_OUT));
    assert_eq!(none_server.count(), 0);
    let _ = fs::remove_dir_all(&none_home);
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&timeout_home);
    let _ = fs::remove_dir_all(&garbage_home);
}

#[test]
fn claude_redirects_are_not_followed() {
    let home = temp_home("claude-redirect");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("tok", 9_000_000_000_000),
    );
    let target = Server::start(vec![(
        200,
        vec![],
        json!({ "five_hour": { "utilization": 1 } }).to_string(),
        0,
    )]);
    let redirector = Server::start(vec![(
        302,
        vec![("Location".into(), target.url.clone())],
        "".into(),
        0,
    )]);
    let deps = config(&home, &redirector.url);
    let reading = wait_done(&deps, "claude", 1_700_000_000_000);
    assert_eq!(reading.note.as_deref(), Some(CLAUDE_GARBAGE));
    assert_eq!(redirector.count(), 1);
    assert_eq!(target.count(), 0);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn two_callers_cause_one_request_and_refresh_is_capped() {
    let home = temp_home("claude-flight");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("t", 9_000_000_000_000),
    );
    let body = json!({ "five_hour": { "utilization": 11 } }).to_string();
    let server = Server::start(vec![
        (200, vec![], body.clone(), 150),
        (200, vec![], body, 0),
    ]);
    let deps = config(&home, &server.url);
    let now = 1_700_000_000_000u64;
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let deps = deps.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            reading_with(&deps, "claude", false, now)
        }));
    }
    for handle in handles {
        assert!(handle.join().unwrap().pending);
    }
    let done = wait_done(&deps, "claude", now);
    assert_eq!(done.quotas[0]["usedPercent"], json!(11.0));
    assert_eq!(server.count(), 1);

    // Forced refreshes inside a minute reuse the reading.
    let early = reading_with(&deps, "claude", true, now + 30_000);
    assert!(!early.pending);
    assert_eq!(server.count(), 1);

    // After a minute a forced refresh asks again.
    let later = reading_with(&deps, "claude", true, now + 61_000);
    assert!(later.pending);
    let _ = wait_done(&deps, "claude", now + 61_000);
    assert_eq!(server.count(), 2);
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn codex_probe_maps_windows_and_kills_child() {
    let home = temp_home("codex-ok");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let pid_file = home.join("codex.pid");
    let child_file = home.join("codex.child");
    write_script(
        &bin.join("codex"),
        &"echo \"$$\" > \"PIDFILE\"\n\
          (/bin/sleep 30) & echo \"$!\" > \"CHILDFILE\"\n\
          while IFS= read -r line; do\n\
            case \"$line\" in\n\
              *initialize*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}' ;;\n\
              *rateLimits/read*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"rateLimits\":{\"primary\":{\"usedPercent\":25,\"windowDurationMins\":300,\"resetsAt\":1800000000},\"secondary\":{\"usedPercent\":60,\"windowDurationMins\":10080}}}}' ;;\n\
            esac\n\
          done"
            .replace("PIDFILE", &pid_file.to_string_lossy())
            .replace("CHILDFILE", &child_file.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin.clone()]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    let now = 1_700_000_000_000u64;
    let reading = wait_done(&cfg, "codex", now);
    assert_eq!(reading.quotas.len(), 2);
    assert_eq!(reading.quotas[0]["windowMinutes"], json!(300));
    assert_eq!(reading.quotas[0]["usedPercent"], json!(25.0));
    assert_eq!(reading.quotas[1]["windowMinutes"], json!(10080));
    assert_eq!(reading.quotas[1]["resetsAt"], json!(Value::Null));
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let child: i32 = fs::read_to_string(&child_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_pid_gone(pid), "codex child {pid} is still running");
    assert!(
        wait_pid_gone(child),
        "codex group child {child} is still running"
    );
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn codex_timeout_kills_child_and_maps_sentence() {
    let home = temp_home("codex-timeout");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let pid_file = home.join("codex.pid");
    let child_file = home.join("codex.child");
    write_script(
        &bin.join("codex"),
        &"echo \"$$\" > \"PIDFILE\"\n\
          (/bin/sleep 30) & echo \"$!\" > \"CHILDFILE\"\n\
          exec /bin/sleep 30"
            .replace("PIDFILE", &pid_file.to_string_lossy())
            .replace("CHILDFILE", &child_file.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin.clone()]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    cfg.codex_timeout = Duration::from_millis(150);
    let started = Instant::now();
    let reading = wait_done(&cfg, "codex", 1_700_000_000_000);
    assert_eq!(reading.note.as_deref(), Some(CODEX_TIMEOUT_NOTE));
    assert!(started.elapsed() < Duration::from_secs(5));
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let child: i32 = fs::read_to_string(&child_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        wait_pid_gone(pid),
        "timed out codex child {pid} is still running"
    );
    assert!(
        wait_pid_gone(child),
        "timed out codex group child {child} is still running"
    );
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
fn wait_pid_gone(pid: i32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if !alive {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn codex_mapping_missing_null_and_out_of_range() {
    let at = 5u64;
    let value = json!({
        "rateLimits": {
            "primary": { "usedPercent": 120, "windowDurationMins": 299, "resetsAt": 1_700_000_000 },
            "secondary": { "usedPercent": null, "windowDurationMins": 10080 },
            "individualLimit": { "remainingPercent": 50 }
        }
    });
    let windows = map_codex_usage(&value, at);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].window_minutes, 299);
    assert_eq!(windows[0].used_percent, 100.0);
    assert_eq!(windows[0].resets_at, Some(1_700_000_000_000));

    let long_window = json!({
        "rateLimits": {
            "primary": { "usedPercent": 10, "windowDurationMins": 43200 }
        }
    });
    let windows = map_codex_usage(&long_window, at);
    assert_eq!(windows[0].window_minutes, 43200);

    // Missing duration keeps legacy primary/secondary mapping.
    let legacy = json!({
        "rateLimits": {
            "primary": { "usedPercent": 30 },
            "secondary": { "usedPercent": 40 }
        }
    });
    let windows = map_codex_usage(&legacy, at);
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].window_minutes, 300);
    assert_eq!(windows[1].window_minutes, 10080);

    let null_value = json!({ "rateLimits": null });
    assert!(map_codex_usage(&null_value, at).is_empty());
}

#[cfg(unix)]
#[test]
fn agy_old_version_is_not_called() {
    for version in ["1.1.10", "1.2.0", "1.5.21"] {
        let home = temp_home(&format!("agy-old-{version}"));
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("agy.log");
        write_script(
            &bin.join("agy"),
            &format!("echo \"$*\" >> \"LOGFILE\"\nif [ \"$1\" = \"--version\" ]; then echo 'agy {version}'; exit 0; fi\necho 'usage called'")
                .replace("LOGFILE", &log.to_string_lossy()),
        );
        let path_env = std::env::join_paths([bin.clone()]).unwrap();
        let mut cfg = config(&home, "http://127.0.0.1:1/unused");
        cfg.path_env = Some(path_env);
        let reading = wait_done(&cfg, "agy", 1_700_000_000_000);
        assert_eq!(
            reading.note.as_deref(),
            Some(AGY_UPDATE),
            "version {version}"
        );
        let log = fs::read_to_string(home.join("agy.log")).unwrap();
        assert_eq!(log.trim(), "--version", "version {version}");
        let _ = fs::remove_dir_all(&home);
    }
}

#[cfg(unix)]
#[test]
fn agy_version_picks_exact_arguments_and_parses_buckets() {
    let envelope = json!({
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [{
                    "name": "Gemini",
                    "buckets": [
                        { "id": "gemini-weekly", "name": "Weekly", "window": "weekly", "remaining_fraction": 0.75, "reset_time": "2027-01-15T08:00:00Z" },
                        { "id": "gemini-5h", "name": "5 hour", "window": "5h", "remaining_fraction": 0.4, "reset_time": "1970-01-01T00:00:00Z" },
                        { "id": "off", "name": "Off", "window": "5h", "remaining_fraction": 0, "disabled": true }
                    ]
                }]
            }
        }
    })
    .to_string();
    let home = temp_home("agy-1.5.22");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = home.join("agy.log");
    write_script(
        &bin.join("agy"),
        &format!(
            "echo \"$*\" >> \"LOGFILE\"\nif [ \"$1\" = \"--version\" ]; then echo 'agy 1.5.22'; exit 0; fi\necho '{envelope}'"
        )
        .replace("LOGFILE", &log.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin.clone()]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    let reading = wait_done(&cfg, "agy", 1_700_000_000_000);
    assert_eq!(reading.quotas.len(), 2, "{:?}", reading.note);
    assert_eq!(reading.quotas[0]["windowMinutes"], json!(10080));
    assert_eq!(reading.quotas[0]["usedPercent"], json!(25.0));
    assert_eq!(reading.quotas[0]["resetsAt"], json!(1_800_000_000_000u64));
    assert_eq!(reading.quotas[0]["label"], json!("Gemini weekly"));
    assert_eq!(reading.quotas[1]["windowMinutes"], json!(300));
    assert_eq!(reading.quotas[1]["usedPercent"], json!(60.0));
    assert_eq!(reading.quotas[1]["resetsAt"], json!(Value::Null));
    assert_eq!(reading.quotas[1]["label"], json!("Gemini 5-hour"));
    let log = fs::read_to_string(home.join("agy.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines[0], "--version");
    assert_eq!(lines[1], "usage --output-format json");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn agy_version_rule_and_missing_envelope() {
    assert!(version_at_least("1.5.22", "1.5.22"));
    assert!(!version_at_least("1.5.21", "1.5.22"));
    assert!(version_at_least("2.0", "1.5.22"));
    assert!(agy_usage_args("1.1.10").is_none());
    assert!(agy_usage_args("1.2.0").is_none());
    assert!(agy_usage_args("1.5.21").is_none());
    assert_eq!(
        agy_usage_args("1.5.22"),
        Some(&["usage", "--output-format", "json"][..])
    );
    assert!(parse_agy_stdout("{\"status\":\"ERROR\",\"error\":\"boom\"}", 1).is_none());
    assert!(parse_agy_stdout(
        "noise\n{\"status\":\"SUCCESS\",\"command\":{\"name\":\"usage\",\"data\":{\"groups\":[]}}}",
        1
    )
    .unwrap()
    .is_empty());
}

#[test]
fn agy_labels_are_fixed_or_cleaned_and_bounded() {
    let huge = "x".repeat(100_000);
    let value = json!({
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Group",
                        "buckets": [
                            { "id": "3p-5h", "name": "whatever", "window": "5h", "remaining_fraction": 0.9 }
                        ]
                    },
                    {
                        "name": format!("bad\u{202e}dir\u{2066}\u{0007}{huge}"),
                        "buckets": [
                            { "id": "custom", "name": "evil\u{200f}name", "window": "weekly", "remaining_fraction": 0.5 },
                            { "id": "custom2", "name": huge, "window": "5h", "remaining_fraction": 0.5 }
                        ]
                    }
                ]
            }
        }
    });
    let windows = map_agy_envelope(&value, 1).unwrap();
    assert_eq!(windows[0].label.as_deref(), Some("Partner 5-hour"));
    for window in &windows[1..] {
        let label = window.label.as_deref().unwrap_or("");
        assert!(!label.is_empty());
        assert!(label.chars().count() <= MAX_LABEL_CHARS, "{label:?}");
        assert!(!label
            .chars()
            .any(|ch| ch.is_control() || is_direction_char(ch)));
    }
    assert!(!windows[1].label.as_deref().unwrap().contains('\u{202e}'));
    let too_long = "x".repeat(MAX_LABEL_CHARS + 1);
    assert!(!windows[2].label.as_deref().unwrap().contains(&too_long));
}

#[test]
fn absurd_reset_times_are_dropped() {
    assert_eq!(parse_reset_number(1e16), None);
    assert_eq!(parse_resets_at(&json!(1e16)), None);
    assert_eq!(parse_resets_at(&json!("10000000000000000")), None);
    assert_eq!(
        parse_resets_at(&json!(1_800_000_000u64)),
        Some(1_800_000_000_000)
    );
    assert_eq!(
        parse_reset_number(1_800_000_000_000.0),
        Some(1_800_000_000_000)
    );
}

#[test]
fn agy_that_cannot_start_says_so() {
    let home = temp_home("agy-cannot-start");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join("agy");
    write_file(&path, "#!/no/such/interpreter\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path_env = std::env::join_paths([bin.clone()]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    let reading = wait_done(&cfg, "agy", 1_700_000_000_000);
    assert_eq!(reading.note.as_deref(), Some(AGY_CANNOT_START));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn retry_after_is_clamped_to_five_minutes_and_24_hours() {
    let now = 1_700_000_000_000u64;
    let home = temp_home("claude-retry-clamp");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("t", 9_000_000_000_000),
    );
    let ok = json!({ "five_hour": { "utilization": 8 } }).to_string();
    let server = Server::start(vec![
        (
            429,
            vec![("Retry-After".into(), "1".into())],
            "{}".into(),
            0,
        ),
        (
            429,
            vec![("Retry-After".into(), "1e300".into())],
            "{}".into(),
            0,
        ),
        (200, vec![], ok, 0),
    ]);
    let deps = config(&home, &server.url);
    let first = wait_done(&deps, "claude", now);
    assert_eq!(first.note.as_deref(), Some(CLAUDE_RATE_LIMITED));
    assert_eq!(server.count(), 1);
    assert!(!reading_with(&deps, "claude", false, now + MIN_RETRY_HOLD_MS - 1).pending);
    assert_eq!(server.count(), 1);
    assert!(reading_with(&deps, "claude", false, now + MIN_RETRY_HOLD_MS).pending);
    let second = wait_done(&deps, "claude", now + MIN_RETRY_HOLD_MS);
    assert_eq!(second.note.as_deref(), Some(CLAUDE_RATE_LIMITED));
    assert_eq!(server.count(), 2);
    let second_end = now + MIN_RETRY_HOLD_MS + MAX_RETRY_HOLD_MS;
    let held = reading_with(&deps, "claude", false, second_end - 1);
    assert!(!held.pending);
    assert_eq!(server.count(), 2);
    assert!(reading_with(&deps, "claude", false, second_end).pending);
    let recovered = wait_done(&deps, "claude", second_end);
    assert_eq!(recovered.quotas[0]["usedPercent"], json!(8.0));
    assert_eq!(server.count(), 3);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn forbidden_403_has_its_own_sentence_and_hold() {
    let home = temp_home("claude-403");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("tok403", 9_000_000_000_000),
    );
    let server = Server::start(vec![
        (403, vec![], "{}".into(), 0),
        (
            200,
            vec![],
            json!({ "five_hour": { "utilization": 3 } }).to_string(),
            0,
        ),
    ]);
    let deps = config(&home, &server.url);
    let now = 1_700_000_000_000u64;
    let refused = wait_done(&deps, "claude", now);
    assert_eq!(refused.note.as_deref(), Some(CLAUDE_FORBIDDEN));
    assert_ne!(refused.note.as_deref(), Some(CLAUDE_EXPIRED));
    assert_eq!(server.count(), 1);
    assert!(!reading_with(&deps, "claude", true, now + 600_000).pending);
    assert_eq!(server.count(), 1);
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("tok403b", 9_000_000_000_000),
    );
    assert!(reading_with(&deps, "claude", false, now + 700_000).pending);
    let done = wait_done(&deps, "claude", now + 700_000);
    assert_eq!(done.quotas[0]["usedPercent"], json!(3.0));
    assert_eq!(server.count(), 2);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn token_header_is_marked_sensitive() {
    tauri::async_runtime::block_on(async {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().build().unwrap();
        let request = claude_request(
            &client,
            "https://example.invalid/api/oauth/usage",
            "tok-sensitive",
        )
        .unwrap();
        let header = request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .unwrap();
        assert!(header.is_sensitive());
        assert_eq!(header.to_str().unwrap(), "Bearer tok-sensitive");
    });
}

#[test]
fn failure_keeps_previous_windows_with_their_own_time_and_shows_reason() {
    let home = temp_home("claude-keep-windows");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("tkeep", 9_000_000_000_000),
    );
    let server = Server::start(vec![
        (
            200,
            vec![],
            json!({ "five_hour": { "utilization": 42 } }).to_string(),
            0,
        ),
        (500, vec![], "{}".into(), 0),
    ]);
    let deps = config(&home, &server.url);
    let now = 1_700_000_000_000u64;
    let good = wait_done(&deps, "claude", now);
    assert_eq!(good.quotas[0]["usedPercent"], json!(42.0));
    assert_eq!(good.quotas[0]["at"], json!(now));

    assert!(reading_with(&deps, "claude", true, now + 61_000).pending);
    let failed = wait_done(&deps, "claude", now + 61_000);
    assert_eq!(failed.quotas.len(), 1);
    assert_eq!(failed.quotas[0]["usedPercent"], json!(42.0));
    assert_eq!(failed.quotas[0]["at"], json!(now));
    assert_eq!(failed.note.as_deref(), Some(CLAUDE_GARBAGE));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn panic_and_spawn_failure_release_in_flight() {
    let now = 1_700_000_000_000u64;
    let body = json!({ "five_hour": { "utilization": 9 } }).to_string();
    let home = temp_home("claude-panic");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("tpanic", 9_000_000_000_000),
    );
    let server = Server::start(vec![(200, vec![], body.clone(), 0)]);
    let mut deps = config(&home, &server.url);
    // The first request of a process can be slow; this is not about timeouts.
    deps.claude_timeout = Duration::from_secs(5);
    panic_fetch_once("claude");
    assert!(reading_with(&deps, "claude", false, now).pending);
    let recovered = wait_done(&deps, "claude", now);
    assert_eq!(recovered.quotas[0]["usedPercent"], json!(9.0));
    assert_eq!(server.count(), 1);

    let home2 = temp_home("claude-spawn-fail");
    write_file(
        &home2.join(".claude").join(".credentials.json"),
        &credential("tspawn", 9_000_000_000_000),
    );
    let server2 = Server::start(vec![(200, vec![], body, 0)]);
    let mut deps2 = config(&home2, &server2.url);
    deps2.claude_timeout = Duration::from_secs(5);
    fail_spawn_once();
    let failed = reading_with(&deps2, "claude", false, now);
    assert!(!failed.pending);
    assert_eq!(server2.count(), 0);
    assert!(reading_with(&deps2, "claude", false, now).pending);
    let recovered = wait_done(&deps2, "claude", now);
    assert_eq!(recovered.quotas[0]["usedPercent"], json!(9.0));
    assert_eq!(server2.count(), 1);
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&home2);
}

#[test]
fn clock_set_back_treats_future_reading_and_attempt_as_old() {
    let home = temp_home("claude-clock");
    write_file(
        &home.join(".claude").join(".credentials.json"),
        &credential("tclock", 9_000_000_000_000),
    );
    let server = Server::start(vec![
        (
            200,
            vec![],
            json!({ "five_hour": { "utilization": 1 } }).to_string(),
            0,
        ),
        (
            200,
            vec![],
            json!({ "five_hour": { "utilization": 2 } }).to_string(),
            0,
        ),
    ]);
    let deps = config(&home, &server.url);
    let now = 1_700_000_000_000u64;
    let _ = wait_done(&deps, "claude", now);
    assert_eq!(server.count(), 1);
    let earlier = now - 86_400_000;
    let after_back = reading_with(&deps, "claude", true, earlier);
    assert!(after_back.pending);
    let _ = wait_done(&deps, "claude", earlier);
    assert_eq!(server.count(), 2);
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn codex_signed_out_sentence_and_panic_kills_child() {
    let home = temp_home("codex-signed-out");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_script(&bin.join("codex"), "echo 'Not logged in' >&2; exit 1");
    let path_env = std::env::join_paths([bin.clone()]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    let reading = wait_done(&cfg, "codex", 1_700_000_000_000);
    assert_eq!(reading.note.as_deref(), Some(CODEX_SIGNED_OUT));
    let _ = fs::remove_dir_all(&home);

    let home = temp_home("codex-panic");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let pid_file = home.join("codex.pids");
    write_script(
        &bin.join("codex"),
        &"echo \"$$\" >> \"PIDFILE\"\nexec /bin/sleep 30"
            .replace("PIDFILE", &pid_file.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    cfg.codex_timeout = Duration::from_millis(250);
    panic_codex_once();
    let reading = wait_done(&cfg, "codex", 1_700_000_000_000);
    assert_eq!(reading.note.as_deref(), Some(CODEX_TIMEOUT_NOTE));
    let pids = fs::read_to_string(&pid_file).unwrap();
    for line in pids.lines() {
        let pid: i32 = line.trim().parse().unwrap();
        assert!(wait_pid_gone(pid), "codex child {pid} survived a panic");
    }
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn proxy_env_reaches_codex_and_agy() {
    let home = temp_home("proxy-codex");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let env_file = home.join("env.txt");
    write_script(
        &bin.join("codex"),
        &"echo \"$HTTPS_PROXY|$https_proxy|$NO_PROXY\" > \"ENVFILE\"\n\
          while IFS= read -r line; do\n\
            case \"$line\" in\n\
              *initialize*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}' ;;\n\
              *rateLimits/read*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"rateLimits\":{\"primary\":{\"usedPercent\":5,\"windowDurationMins\":300}}}}' ;;\n\
            esac\n\
          done"
            .replace("ENVFILE", &env_file.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin.clone()]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    cfg.proxy_env = vec![
        ("HTTPS_PROXY".into(), "http://proxy:1".into()),
        ("https_proxy".into(), "http://low:1".into()),
        ("NO_PROXY".into(), "localhost".into()),
    ];
    let reading = wait_done(&cfg, "codex", 1_700_000_000_000);
    assert_eq!(reading.quotas[0]["usedPercent"], json!(5.0));
    assert_eq!(
        fs::read_to_string(&env_file).unwrap().trim(),
        "http://proxy:1|http://low:1|localhost"
    );
    let _ = fs::remove_dir_all(&home);

    let home = temp_home("proxy-agy");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let env_file = home.join("agy-env.txt");
    write_script(
        &bin.join("agy"),
        &"if [ \"$1\" = \"--version\" ]; then echo 'agy 1.5.22'; exit 0; fi\n\
          echo \"$HTTPS_PROXY|$http_proxy\" > \"ENVFILE\"\n\
          echo '{\"status\":\"SUCCESS\",\"command\":{\"name\":\"usage\",\"data\":{\"groups\":[]}}}'"
            .replace("ENVFILE", &env_file.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    cfg.proxy_env = vec![
        ("HTTPS_PROXY".into(), "http://proxy:2".into()),
        ("http_proxy".into(), "http://low:2".into()),
    ];
    let _ = wait_done(&cfg, "agy", 1_700_000_000_000);
    assert_eq!(
        fs::read_to_string(&env_file).unwrap().trim(),
        "http://proxy:2|http://low:2"
    );
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn codex_output_is_capped() {
    let home = temp_home("codex-output-cap");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let pid_file = home.join("codex.pid");
    write_script(
        &bin.join("codex"),
        &"echo \"$$\" > \"PIDFILE\"\n\
          (head -c 1100000 /dev/zero | tr '\\0' ' '; echo)\n\
          while IFS= read -r line; do\n\
            case \"$line\" in\n\
              *initialize*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}' ;;\n\
              *rateLimits/read*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"rateLimits\":{\"primary\":{\"usedPercent\":5,\"windowDurationMins\":300}}}}' ;;\n\
            esac\n\
          done"
            .replace("PIDFILE", &pid_file.to_string_lossy()),
    );
    let path_env = std::env::join_paths([bin]).unwrap();
    let mut cfg = config(&home, "http://127.0.0.1:1/unused");
    cfg.path_env = Some(path_env);
    cfg.codex_timeout = Duration::from_millis(400);
    let started = Instant::now();
    let reading = wait_done(&cfg, "codex", 1_700_000_000_000);
    assert!(reading.quotas.is_empty());
    assert!(reading.note.is_some());
    assert!(started.elapsed() < Duration::from_secs(5));
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_pid_gone(pid), "codex child {pid} survived output cap");
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn keychain_is_scoped_and_fresher_login_wins() {
    let now = 1_000_000u64;
    let ok = json!({ "five_hour": { "utilization": 6 } }).to_string();
    // File login is fresher than the scoped keychain item.
    {
        let home = temp_home("keychain-file-fresher");
        let custom = home.join("claude-profile");
        fs::create_dir_all(&custom).unwrap();
        let log = home.join("security.log");
        let service = keychain_service(&custom);
        let script = home.join("security");
        write_script(
            &script,
            &format!(
                "echo \"$3\" >> \"{}\"\nif [ \"$3\" = \"{}\" ]; then echo '{}'; exit 0; fi\nexit 1",
                log.display(),
                service,
                credential("token-key", 2_000_000)
            ),
        );
        write_file(
            &custom.join(".credentials.json"),
            &credential("token-file", 9_000_000),
        );
        let server = Server::start(vec![(200, vec![], ok.clone(), 0)]);
        let mut cfg = config(&home, &server.url);
        cfg.home = Some(home.clone());
        cfg.config_dir = Some(custom);
        cfg.keychain_program = Some(script);
        cfg.keychain_timeout = Duration::from_millis(500);
        let reading = wait_done(&cfg, "claude", now);
        assert_eq!(reading.quotas[0]["usedPercent"], json!(6.0));
        assert!(server.requests()[0].contains("bearer token-file"));
        assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
        let _ = fs::remove_dir_all(&home);
    }
    // Scoped keychain item is fresher than the file.
    {
        let home = temp_home("keychain-key-fresher");
        let custom = home.join("claude-profile");
        fs::create_dir_all(&custom).unwrap();
        let log = home.join("security.log");
        let service = keychain_service(&custom);
        let script = home.join("security");
        write_script(
            &script,
            &format!(
                "echo \"$3\" >> \"{}\"\nif [ \"$3\" = \"{}\" ]; then echo '{}'; exit 0; fi\nexit 1",
                log.display(),
                service,
                credential("token-key", 9_000_000)
            ),
        );
        write_file(
            &custom.join(".credentials.json"),
            &credential("token-file", 2_000_000),
        );
        let server = Server::start(vec![(200, vec![], ok.clone(), 0)]);
        let mut cfg = config(&home, &server.url);
        cfg.home = Some(home.clone());
        cfg.config_dir = Some(custom.clone());
        cfg.keychain_program = Some(script);
        cfg.keychain_timeout = Duration::from_millis(500);
        let _ = wait_done(&cfg, "claude", now);
        assert!(server.requests()[0].contains("bearer token-key"));
        let services = fs::read_to_string(&log).unwrap();
        assert_eq!(services.trim(), service);
        assert!(!services.contains("Claude Code-credentials\n"));
        let _ = fs::remove_dir_all(&home);
    }
    // Default login falls back to the unsuffixed item; explicit config dir does not.
    {
        let home = temp_home("keychain-fallback");
        let log = home.join("security.log");
        let config_dir = home.join(".claude");
        let scoped = keychain_service(&config_dir);
        let script = home.join("security");
        write_script(
            &script,
            &format!(
                "echo \"$3\" >> \"{}\"\nif [ \"$3\" = \"Claude Code-credentials\" ]; then echo '{}'; exit 0; fi\nexit 1",
                log.display(),
                credential("token-legacy", 9_000_000)
            ),
        );
        let server = Server::start(vec![(200, vec![], ok, 0)]);
        let mut cfg = config(&home, &server.url);
        cfg.home = Some(home.clone());
        cfg.keychain_program = Some(script.clone());
        cfg.keychain_timeout = Duration::from_millis(500);
        let reading = wait_done(&cfg, "claude", now);
        assert_eq!(reading.quotas.len(), 1);
        assert!(server.requests()[0].contains("bearer token-legacy"));
        let lines: Vec<String> = fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            lines,
            vec![scoped.clone(), "Claude Code-credentials".to_string()]
        );
        let _ = fs::remove_dir_all(&home);

        let home = temp_home("keychain-explicit");
        let custom = home.join("custom");
        fs::create_dir_all(&custom).unwrap();
        let log = home.join("security.log");
        let script = home.join("security");
        write_script(
            &script,
            &format!(
                "echo \"$3\" >> \"{}\"\nif [ \"$3\" = \"Claude Code-credentials\" ]; then echo '{}'; exit 0; fi\nexit 1",
                log.display(),
                credential("token-legacy", 9_000_000)
            ),
        );
        let server = Server::start(vec![(200, vec![], "{}".into(), 0)]);
        let mut cfg = config(&home, &server.url);
        cfg.home = Some(home.clone());
        cfg.config_dir = Some(custom.clone());
        cfg.keychain_program = Some(script);
        cfg.keychain_timeout = Duration::from_millis(500);
        let reading = wait_done(&cfg, "claude", now);
        assert_eq!(reading.note.as_deref(), Some(CLAUDE_SIGNED_OUT));
        assert_eq!(server.count(), 0);
        let services = fs::read_to_string(&log).unwrap();
        assert_eq!(services.trim(), keychain_service(&custom));
        let _ = fs::remove_dir_all(&home);
    }
}

#[cfg(unix)]
#[test]
fn keychain_program_times_out_and_is_killed() {
    let home = temp_home("keychain-timeout");
    let custom = home.join("custom");
    fs::create_dir_all(&custom).unwrap();
    write_file(
        &custom.join(".credentials.json"),
        &credential("token-file", 9_000_000_000_000),
    );
    let pid_file = home.join("security.pid");
    let script = home.join("security");
    write_script(
        &script,
        &"echo \"$$\" > \"PIDFILE\"\nexec /bin/sleep 30"
            .replace("PIDFILE", &pid_file.to_string_lossy()),
    );
    let server = Server::start(vec![(
        200,
        vec![],
        json!({ "five_hour": { "utilization": 4 } }).to_string(),
        0,
    )]);
    let mut cfg = config(&home, &server.url);
    cfg.home = Some(home.clone());
    cfg.config_dir = Some(custom);
    cfg.keychain_program = Some(script);
    cfg.keychain_timeout = Duration::from_millis(150);
    let started = Instant::now();
    let reading = wait_done(&cfg, "claude", 1_700_000_000_000);
    assert_eq!(reading.quotas[0]["usedPercent"], json!(4.0));
    assert!(started.elapsed() < Duration::from_secs(3));
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_pid_gone(pid), "security child {pid} still running");
    let _ = fs::remove_dir_all(&home);
}

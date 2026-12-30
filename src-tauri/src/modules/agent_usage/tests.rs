use super::*;
use serde_json::json;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const SESSION: &str = "12345678-1234-1234-1234-123456789abc";
const OTHER_SESSION: &str = "12345678-1234-1234-1234-123456789abd";
const ACTIVATION: u64 = 1_799_999_000_000;
const SAMPLE_AT: &str = "2027-01-15T08:00:00Z";
const SAMPLE_MS: u64 = 1_800_000_000_000;
static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "tyller-agent-usage-{}-{tag}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn claude_path(home: &Path, root: &Path, session: &str) -> PathBuf {
    let encoded: String = root
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let dir = home.join(".claude").join("projects").join(encoded);
    fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{session}.jsonl"))
}

fn claude_line(session: &str, message_id: &str, at: &str, input: u64, output: u64) -> String {
    json!({
        "type": "assistant",
        "sessionId": session,
        "timestamp": at,
        "requestId": format!("req-{message_id}"),
        "message": {
            "id": message_id,
            "model": "claude-sonnet-4",
            "usage": {
                "input_tokens": input,
                "output_tokens": output,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 4
            }
        }
    })
    .to_string()
}

fn codex_meta(cwd: &Path) -> String {
    json!({
        "timestamp": SAMPLE_AT,
        "type": "session_meta",
        "payload": {
            "id": SESSION,
            "cwd": cwd.to_string_lossy(),
            "originator": "codex_cli_rs"
        }
    })
    .to_string()
}

fn codex_path(home: &Path, session: &str) -> PathBuf {
    let dir = home.join(".codex").join("sessions").join("2027").join("01");
    fs::create_dir_all(&dir).unwrap();
    dir.join(format!("rollout-2027-01-15T08-00-00-{session}.jsonl"))
}

fn fake_inventory(_refresh: bool) -> Vec<Value> {
    vec![
        json!({"provider": "claude", "installed": false, "version": null, "auth": "Unknown", "quotas": []}),
        json!({"provider": "codex", "installed": false, "version": null, "auth": "Unknown", "quotas": []}),
    ]
}

fn call(
    path: &Path,
    root: &Path,
    home: &Path,
    bindings: Vec<Binding>,
    action: &str,
    show_quota: bool,
    now: u64,
) -> Value {
    execute_inner(
        path,
        root,
        Some(home),
        bindings,
        action,
        show_quota,
        now,
        &fake_inventory,
    )
    .unwrap()
}

fn binding(provider: &str, session: &str, worker: Option<&str>) -> Binding {
    Binding {
        provider: provider.to_string(),
        session: session.to_string(),
        worker: worker.map(str::to_string),
        worker_name: None,
        folder: None,
        host: None,
        pane: None,
        account: None,
        shared: false,
    }
}

#[test]
fn timestamp_parses_rfc3339_offsets_and_fractions() {
    assert_eq!(timestamp_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(timestamp_ms(SAMPLE_AT), Some(SAMPLE_MS));
    assert_eq!(
        timestamp_ms("2027-01-15T08:00:00.123Z"),
        Some(SAMPLE_MS + 123)
    );
    assert_eq!(timestamp_ms("2027-01-15T15:00:00+07:00"), Some(SAMPLE_MS));
    assert_eq!(timestamp_ms("2027-01-15T03:00:00-05:00"), Some(SAMPLE_MS));
    assert_eq!(timestamp_ms("2027-02-30T00:00:00Z"), None);
    assert_eq!(timestamp_ms("not-a-date"), None);
}

#[test]
fn opaque_is_stable_and_hides_session() {
    let hashed = opaque(SESSION);
    assert_eq!(hashed, opaque(SESSION));
    assert_ne!(hashed, SESSION);
    assert_eq!(hashed.len(), 64);
}

#[test]
fn saved_off_stays_off_without_reading_logs() {
    let dir = temp_dir("disabled");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];

    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "disable",
        false,
        ACTIVATION,
    );
    assert!(ledger_path.exists());
    let snap = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(snap["enabled"], json!(false));
    assert_eq!(snap["rows"].as_array().unwrap().len(), 0);
    assert!(cached_quotas(&ledger_path, "claude").is_empty());
}

#[test]
fn default_collection_is_on_without_a_saved_choice() {
    let dir = temp_dir("default-on");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];

    let read = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "read",
        false,
        ACTIVATION,
    );
    assert_eq!(read["enabled"], json!(true));
    let snap = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(snap["enabled"], json!(true));
    assert_eq!(snap["rows"].as_array().unwrap().len(), 1);
    assert!(ledger_path.exists());
}

#[test]
fn device_without_quota_right_causes_no_request_and_hides_login() {
    let dir = temp_dir("no-quota-right");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&root).unwrap();
    let ledger_path = dir.join("ledger.json");
    let mut cfg = quota::Deps::for_home(Some(&home));
    cfg.claude_endpoint = "http://127.0.0.1:9/unused".to_string();
    cfg.claude_timeout = std::time::Duration::from_millis(100);
    quota::set_test_deps(cfg);
    let probed = AtomicU64::new(0);
    let refresh_flag = AtomicBool::new(false);
    let clients = |refresh: bool| {
        probed.fetch_add(1, Ordering::SeqCst);
        refresh_flag.store(refresh, Ordering::SeqCst);
        vec![json!({
            "provider": "claude",
            "installed": true,
            "version": "2.1.0",
            "auth": "Authenticated",
            "quotas": []
        })]
    };
    let denied = execute_inner(
        &ledger_path,
        &root,
        Some(&home),
        vec![],
        "read",
        false,
        ACTIVATION,
        &clients,
    )
    .unwrap();
    assert_eq!(probed.load(Ordering::SeqCst), 1);
    assert!(!refresh_flag.load(Ordering::SeqCst));
    assert_eq!(denied["clients"][0]["quotas"], json!([]));
    assert_eq!(denied["clients"][0]["auth"], json!("Unknown"));
    assert_eq!(denied["clients"][0]["quotaNote"], Value::Null);
    assert_eq!(denied["clients"][0]["quotaPending"], json!(false));

    // Refresh without the quota right must not start login probes or a quota request.
    let denied_refresh = execute_inner(
        &ledger_path,
        &root,
        Some(&home),
        vec![],
        "refresh",
        false,
        ACTIVATION + 1,
        &clients,
    )
    .unwrap();
    assert!(!refresh_flag.load(Ordering::SeqCst));
    assert_eq!(denied_refresh["clients"][0]["auth"], json!("Unknown"));
    assert_eq!(denied_refresh["clients"][0]["quotas"], json!([]));
    assert_eq!(denied_refresh["clients"][0]["quotaPending"], json!(false));

    let allowed = execute_inner(
        &ledger_path,
        &root,
        Some(&home),
        vec![],
        "read",
        true,
        ACTIVATION,
        &clients,
    )
    .unwrap();
    assert_eq!(allowed["clients"][0]["quotaPending"], json!(true));
    quota::clear_test_deps();
}

#[test]
fn background_leaf_changes_read_no_quota() {
    let dir = temp_dir("no-panel-panel");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&root).unwrap();
    let ledger_path = dir.join("ledger.json");
    let mut cfg = quota::Deps::for_home(Some(&home));
    cfg.claude_endpoint = "http://127.0.0.1:9/unused".to_string();
    quota::set_test_deps(cfg);
    let probes = AtomicU64::new(0);
    let clients = |_: bool| {
        probes.fetch_add(1, Ordering::SeqCst);
        vec![json!({
            "provider": "claude",
            "installed": true,
            "version": "2.1.0",
            "auth": "Authenticated",
            "quotas": []
        })]
    };
    let result = execute_inner(
        &ledger_path,
        &root,
        Some(&home),
        vec![binding("claude", SESSION, None)],
        "bind",
        true,
        ACTIVATION,
        &clients,
    )
    .unwrap();
    assert!(result.is_null());
    assert_eq!(probes.load(Ordering::SeqCst), 0);
    quota::clear_test_deps();
}

#[test]
fn refresh_when_disabled_refreshes_inventory_without_scanning() {
    let dir = temp_dir("refresh-off");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    call(
        &ledger_path,
        &root,
        &home,
        vec![],
        "disable",
        false,
        ACTIVATION - 10,
    );
    let refresh_flag = AtomicBool::new(false);
    let probe = |refresh: bool| {
        refresh_flag.store(refresh, Ordering::SeqCst);
        fake_inventory(refresh)
    };
    let snap = execute_inner(
        &ledger_path,
        &root,
        Some(&home),
        vec![binding("claude", SESSION, None)],
        "refresh",
        true,
        ACTIVATION,
        &probe,
    )
    .unwrap();
    assert!(refresh_flag.load(Ordering::SeqCst));
    assert_eq!(snap["enabled"], json!(false));
    assert_eq!(snap["rows"].as_array().unwrap().len(), 0);
    assert!(ledger_path.exists());
}

#[test]
fn finish_returns_before_inventory_and_snapshot() {
    let dir = temp_dir("finish-early");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let probes = AtomicU64::new(0);
    let probe = |_refresh: bool| {
        probes.fetch_add(1, Ordering::SeqCst);
        fake_inventory(false)
    };
    let result = execute_inner(
        &ledger_path,
        &root,
        Some(&home),
        bindings,
        "finish",
        true,
        SAMPLE_MS + 1,
        &probe,
    )
    .unwrap();
    assert_eq!(probes.load(Ordering::SeqCst), 0);
    assert!(result.is_null());
    let loaded = ledger::Ledger::load(&ledger_path).unwrap();
    assert_eq!(loaded.rows.len(), 1);
}

fn codex_quota_line() -> String {
    json!({
        "timestamp": SAMPLE_AT,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {
                    "input_tokens": 100,
                    "cached_input_tokens": 0,
                    "output_tokens": 10,
                    "reasoning_output_tokens": 0,
                    "total_tokens": 110
                }
            },
            "rate_limits": {
                "primary": {
                    "used_percent": 42.5,
                    "window_minutes": 321,
                    "resets_at": 1_800_000_500_000u64
                }
            }
        }
    })
    .to_string()
}

fn codex_token_line(at: &str, total_input: u64) -> String {
    json!({
        "timestamp": at,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {
                    "input_tokens": total_input,
                    "cached_input_tokens": 0,
                    "output_tokens": 10,
                    "reasoning_output_tokens": 0,
                    "total_tokens": total_input + 10
                }
            }
        }
    })
    .to_string()
}

#[test]
fn quota_cache_is_isolated_per_workspace_and_expires() {
    let dir = temp_dir("quota-isolation");
    let home = dir.join("home");
    let root_a = dir.join("root-a");
    let root_b = dir.join("root-b");
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    let file = codex_path(&home, SESSION);
    fs::write(
        &file,
        format!("{}\n{}\n", codex_meta(&root_a), codex_quota_line()),
    )
    .unwrap();
    let path_a = dir.join("a").join("ledger.json");
    let path_b = dir.join("b").join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];

    call(
        &path_a,
        &root_a,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    call(
        &path_a,
        &root_a,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert!(!cached_quotas(&path_a, "codex").is_empty());

    let other = call(
        &path_b,
        &root_b,
        &home,
        vec![],
        "read",
        true,
        ACTIVATION + 2,
    );
    let codex = other["clients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["provider"] == json!("codex"))
        .unwrap();
    assert_eq!(codex["quotas"], json!([]));

    call(
        &path_a,
        &root_a,
        &home,
        vec![],
        "disable",
        false,
        ACTIVATION + 3,
    );
    assert!(cached_quotas(&path_a, "codex").is_empty());

    call(
        &path_a,
        &root_a,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION + 4,
    );
    call(
        &path_a,
        &root_a,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 5,
    );
    assert!(!cached_quotas(&path_a, "codex").is_empty());
    call(
        &path_a,
        &root_a,
        &home,
        vec![],
        "clear",
        false,
        ACTIVATION + 6,
    );
    assert!(cached_quotas(&path_a, "codex").is_empty());
}

#[test]
fn disable_and_reenable_does_not_count_disabled_period() {
    let dir = temp_dir("resume");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = codex_path(&home, SESSION);
    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let first = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(first["rows"].as_array().unwrap().len(), 0);

    let mut content = fs::read_to_string(&file).unwrap();
    content.push_str(&codex_token_line("2027-01-15T08:00:01Z", 140));
    content.push('\n');
    fs::write(&file, content).unwrap();
    let active = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 2,
    );
    assert_eq!(active["rows"].as_array().unwrap().len(), 1);
    assert_eq!(active["rows"][0]["input"], json!(40));

    call(
        &ledger_path,
        &root,
        &home,
        vec![],
        "disable",
        false,
        SAMPLE_MS + 2000,
    );
    let mut content = fs::read_to_string(&file).unwrap();
    content.push_str(&codex_token_line("2027-01-15T08:00:02Z", 140));
    content.push('\n');
    content.push_str(&codex_token_line("2027-01-15T08:00:03Z", 170));
    content.push('\n');
    fs::write(&file, content).unwrap();

    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        SAMPLE_MS + 4000,
    );
    let mut content = fs::read_to_string(&file).unwrap();
    content.push_str(&codex_token_line("2027-01-15T08:00:05Z", 200));
    content.push('\n');
    fs::write(&file, content).unwrap();
    let resumed = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        SAMPLE_MS + 6000,
    );
    let rows = resumed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["input"], json!(30));
    let total: u64 = rows.iter().map(|r| r["input"].as_u64().unwrap()).sum();
    assert_eq!(total, 70);
}

fn evidence_binding(
    provider: &str,
    session: &str,
    worker: Option<&str>,
    host: Option<&str>,
    pane: Option<&str>,
) -> Binding {
    Binding {
        provider: provider.into(),
        session: session.into(),
        worker: worker.map(str::to_string),
        worker_name: None,
        folder: None,
        host: host.map(str::to_string),
        pane: pane.map(str::to_string),
        account: None,
        shared: false,
    }
}

#[test]
fn rows_record_host_and_pane_evidence() {
    let dir = temp_dir("evidence");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![evidence_binding(
        "claude",
        SESSION,
        Some("run-1"),
        Some("host-1"),
        Some("pane-1"),
    )];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 1,
    );
    let loaded = ledger::Ledger::load(&ledger_path).unwrap();
    assert_eq!(loaded.rows.len(), 1);
    assert_eq!(loaded.rows[0].host.as_deref(), Some("host-1"));
    assert_eq!(loaded.rows[0].pane.as_deref(), Some("pane-1"));
    assert_eq!(loaded.rows[0].worker.as_deref(), Some("run-1"));
}

#[test]
fn finish_closes_window_and_keeps_cursor() {
    let dir = temp_dir("finish-window");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = codex_path(&home, SESSION);
    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );

    // Workspace A finishes: the window closes but the cursor survives, so a
    // resume here never re-reads the log from byte 0.
    call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "finish",
        false,
        ACTIVATION + 2,
    );
    let loaded = ledger::Ledger::load(&ledger_path).unwrap();
    assert!(
        loaded
            .cursors
            .contains_key(&ledger::cursor_key("codex", SESSION)),
        "finish must keep the cursor so a same-workspace resume is incremental"
    );
    assert!(
        !loaded.inside_window(
            &ledger::owner_key("codex", &opaque(SESSION)),
            ACTIVATION + 3
        ),
        "finish must close the ownership window"
    );
}

#[test]
fn cross_workspace_codex_windows_do_not_double_count() {
    let dir = temp_dir("cross-codex");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = codex_path(&home, SESSION);
    fs::write(
        &file,
        format!(
            "{}
{}
",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100)
        ),
    )
    .unwrap();
    let path_a = dir.join("a").join("ledger.json");
    let path_b = dir.join("b").join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];

    // Both workspaces enabled before the first sample.
    call(&path_a, &root, &home, vec![], "enable", false, ACTIVATION);
    call(
        &path_b,
        &root,
        &home,
        vec![],
        "enable",
        false,
        ACTIVATION + 1,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        ACTIVATION + 2,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 10,
    );
    fs::write(
        &file,
        format!(
            "{}
{}
{}
",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100),
            codex_token_line("2027-01-15T08:00:01Z", 140)
        ),
    )
    .unwrap();
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 1010,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "finish",
        false,
        SAMPLE_MS + 1500,
    );
    // B binds after A finished; A's two samples are already on disk.
    call(
        &path_b,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        SAMPLE_MS + 1600,
    );
    call(
        &path_b,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 2010,
    );

    let a = ledger::Ledger::load(&path_a).unwrap();
    let b = ledger::Ledger::load(&path_b).unwrap();
    // A owns 100->140 = 40 input. B's window opens after A's samples, so B
    // reads them only to set its baseline and attributes nothing.
    assert_eq!(a.rows.iter().map(|r| r.input).sum::<u64>(), 40);
    assert!(
        b.rows.is_empty(),
        "B must not claim samples A already owned"
    );
    assert!(!b.partial());
}

#[test]
fn cross_workspace_claude_windows_do_not_double_count() {
    let dir = temp_dir("cross-claude");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!(
            "{}
",
            claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)
        ),
    )
    .unwrap();
    let path_a = dir.join("a").join("ledger.json");
    let path_b = dir.join("b").join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];

    call(&path_a, &root, &home, vec![], "enable", false, ACTIVATION);
    call(
        &path_b,
        &root,
        &home,
        vec![],
        "enable",
        false,
        ACTIVATION + 1,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        ACTIVATION + 2,
    );
    // A reads m1 and m2 while it owns the session.
    fs::write(
        &file,
        format!(
            "{}
{}
",
            claude_line(SESSION, "m1", "2027-01-15T08:00:00Z", 10, 5),
            claude_line(SESSION, "m2", "2027-01-15T08:00:01Z", 20, 5)
        ),
    )
    .unwrap();
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 1010,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "finish",
        false,
        SAMPLE_MS + 1500,
    );
    // B binds over the same log: m1 and m2 predate B's window.
    call(
        &path_b,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        SAMPLE_MS + 1600,
    );
    call(
        &path_b,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 2010,
    );

    let a = ledger::Ledger::load(&path_a).unwrap();
    let b = ledger::Ledger::load(&path_b).unwrap();
    // Per-message input: A owns m1+m2 = 30. B sees both but attributes none.
    assert_eq!(a.rows.iter().map(|r| r.input).sum::<u64>(), 30);
    assert_eq!(a.rows.len(), 2);
    assert!(b.rows.is_empty(), "B must not re-count messages A owned");
    assert!(!b.partial());
}

#[test]
fn same_workspace_finish_then_resume_counts_once() {
    let dir = temp_dir("resume-window");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = codex_path(&home, SESSION);
    fs::write(
        &file,
        format!(
            "{}
{}
",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100)
        ),
    )
    .unwrap();
    let path = dir.join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];

    call(&path, &root, &home, vec![], "enable", false, ACTIVATION);
    call(
        &path,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        ACTIVATION + 2,
    );
    call(
        &path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 10,
    );
    fs::write(
        &file,
        format!(
            "{}
{}
{}
",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100),
            codex_token_line("2027-01-15T08:00:01Z", 140)
        ),
    )
    .unwrap();
    call(
        &path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 1010,
    );
    call(
        &path,
        &root,
        &home,
        bindings.clone(),
        "finish",
        false,
        SAMPLE_MS + 1500,
    );

    // Finished leaf: a new line is scanned but not attributed; the cursor
    // survives so the resume below never re-reads from byte 0.
    fs::write(
        &file,
        format!(
            "{}
{}
{}
{}
",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100),
            codex_token_line("2027-01-15T08:00:01Z", 140),
            codex_token_line("2027-01-15T08:00:02Z", 170)
        ),
    )
    .unwrap();
    call(
        &path,
        &root,
        &home,
        vec![],
        "refresh",
        false,
        SAMPLE_MS + 1700,
    );
    let closed = ledger::Ledger::load(&path).unwrap();
    assert_eq!(closed.rows.len(), 1);
    assert_eq!(closed.rows.iter().map(|r| r.input).sum::<u64>(), 40);
    assert!(closed
        .cursors
        .contains_key(&ledger::cursor_key("codex", SESSION)));

    // Resume the same session: baseline is 170, so only 170->200 = 30 new.
    call(
        &path,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        SAMPLE_MS + 2500,
    );
    fs::write(
        &file,
        format!(
            "{}
{}
{}
{}
{}
",
            codex_meta(&root),
            codex_token_line(SAMPLE_AT, 100),
            codex_token_line("2027-01-15T08:00:01Z", 140),
            codex_token_line("2027-01-15T08:00:02Z", 170),
            codex_token_line("2027-01-15T08:00:03Z", 200)
        ),
    )
    .unwrap();
    call(
        &path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        SAMPLE_MS + 3010,
    );
    let resumed = ledger::Ledger::load(&path).unwrap();
    // 40 from A's ownership + 30 from the resume, the 170 read while closed
    // only moved the baseline.
    assert_eq!(resumed.rows.iter().map(|r| r.input).sum::<u64>(), 70);
    assert_eq!(resumed.rows.len(), 2);
}

#[test]
fn tokens_from_previous_owner_never_land_in_new_ledger() {
    let dir = temp_dir("takeover");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = codex_path(&home, SESSION);
    let first = format!(
        "{}
{}
",
        codex_meta(&root),
        codex_token_line(SAMPLE_AT, 100)
    );
    fs::write(&file, &first).unwrap();
    let path_a = dir.join("a").join("ledger.json");
    let path_b = dir.join("b").join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];

    call(&path_a, &root, &home, vec![], "enable", false, ACTIVATION);
    call(
        &path_b,
        &root,
        &home,
        vec![],
        "enable",
        false,
        ACTIVATION + 1,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        ACTIVATION + 2,
    );
    // A grows its own usage before finishing.
    fs::write(
        &file,
        format!(
            "{}
",
            first.trim_end()
        ) + &format!(
            "{}
",
            codex_token_line("2027-01-15T08:00:01Z", 140)
        ),
    )
    .unwrap();
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 1010,
    );
    call(
        &path_a,
        &root,
        &home,
        bindings.clone(),
        "finish",
        false,
        SAMPLE_MS + 1500,
    );
    // B binds before any new tokens exist.
    call(
        &path_b,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        SAMPLE_MS + 1600,
    );
    // Only after B took over does the log gain its own tokens.
    fs::write(
        &file,
        format!(
            "{}
{}
{}
",
            codex_meta(&root),
            codex_token_line("2027-01-15T08:00:01Z", 140),
            codex_token_line("2027-01-15T08:00:02Z", 200)
        ),
    )
    .unwrap();
    call(
        &path_b,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        SAMPLE_MS + 3010,
    );

    let a = ledger::Ledger::load(&path_a).unwrap();
    let b = ledger::Ledger::load(&path_b).unwrap();
    assert_eq!(a.rows.iter().map(|r| r.input).sum::<u64>(), 40);
    assert_eq!(b.rows.iter().map(|r| r.input).sum::<u64>(), 60);
    assert!(a.rows.iter().all(|r| r.at <= SAMPLE_MS + 1500));
    assert!(b.rows.iter().all(|r| r.at > SAMPLE_MS + 1600));
}

#[test]
fn legacy_ledger_keeps_rows_and_never_attributes_the_past() {
    let dir = temp_dir("legacy-ledger");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!(
            "{}
",
            claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    // Rows from an older build: no windows, no recorded map.
    fs::write(
        &ledger_path,
        json!({
            "enabledSince": ACTIVATION,
            "partial": false,
            "rows": [{
                "at": SAMPLE_MS, "provider": "claude",
                "session": opaque(SESSION), "model": "claude-sonnet-4",
                "input": 7, "output": 1, "cacheRead": 0, "cacheWrite": 0
            }],
            "cursors": { ledger::cursor_key("claude", SESSION): 0 }
        })
        .to_string(),
    )
    .unwrap();
    let bindings = vec![binding("claude", SESSION, None)];
    // Refresh happens after the already saved row and log line.
    let snap = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        SAMPLE_MS + 5000,
    );
    // The old row survives untouched and the prior line is not re-counted.
    assert_eq!(snap["rows"].as_array().unwrap().len(), 1);
    assert_eq!(snap["rows"][0]["input"], json!(7));
    assert_eq!(
        snap["partial"],
        json!(true),
        "unknown past ownership is partial"
    );
}

#[test]
fn cold_resume_clear_then_rebind_counts_once() {
    // pty/mod.rs types the resume line then clears the leaf binding before
    // the provider hook binds again. Samples logged in that gap belong to
    // the resuming workspace, not to a lost window.
    let dir = temp_dir("cold-resume");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!(
            "{}
",
            claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];

    call(
        &ledger_path,
        &root,
        &home,
        vec![],
        "enable",
        false,
        ACTIVATION,
    );
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        ACTIVATION + 2,
    );
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 10,
    );

    // pty/mod.rs clears the leaf session once the resume line is typed,
    // which runs the finish scan; the provider hook rebinds a moment later.
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "finish",
        false,
        ACTIVATION + 20,
    );
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "bind",
        false,
        ACTIVATION + 21,
    );
    fs::write(
        &file,
        format!(
            "{}
{}
",
            claude_line(SESSION, "m1", SAMPLE_AT, 10, 5),
            claude_line(SESSION, "m2", SAMPLE_AT, 25, 5)
        ),
    )
    .unwrap();
    call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 30,
    );

    let loaded = ledger::Ledger::load(&ledger_path).unwrap();
    assert_eq!(loaded.rows.len(), 2, "m1 once, m2 once");
    assert_eq!(loaded.rows.iter().map(|r| r.input).sum::<u64>(), 35);
}

#[test]
fn overlong_line_makes_progress_without_stalling() {
    let dir = temp_dir("longline");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    let long = "x".repeat(SCAN_PIECE_BYTES as usize + 8);
    fs::write(
        &file,
        format!("{long}\n{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 10, 5)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let snap = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 2,
    );
    assert_eq!(snap["partial"], json!(true));
    assert_eq!(snap["rows"].as_array().unwrap().len(), 1);
    assert_eq!(snap["rows"][0]["input"], json!(10));
}

#[cfg(unix)]
#[test]
fn broken_symlink_log_is_refused() {
    let dir = temp_dir("symlink");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    std::os::unix::fs::symlink(dir.join("missing.jsonl"), &file).unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let snap = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(snap["rows"].as_array().unwrap().len(), 0);
    assert_eq!(snap["partial"], json!(false));
}

#[test]
fn enable_scan_dedupes_and_increments_cursor() {
    let dir = temp_dir("scan");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!(
            "not json\n{}\n{}\n",
            claude_line(SESSION, "m1", SAMPLE_AT, 10, 5),
            claude_line(SESSION, "m2", SAMPLE_AT, 20, 7)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, Some("worker-1"))];

    let enabled = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    assert_eq!(enabled["enabled"], json!(true));
    assert_eq!(enabled["rows"].as_array().unwrap().len(), 0);

    let first = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );
    let rows = first["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["session"], json!(opaque(SESSION)));
    assert_eq!(rows[0]["worker"], json!("worker-1"));
    assert_eq!(rows[0]["input"], json!(10));
    assert_eq!(rows[0]["cacheRead"], json!(3));
    assert_eq!(rows[0]["costMicros"], Value::Null);
    assert!(first.get("updatedAt").is_some());
    assert!(first.get("partial").is_some());

    let second = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 2,
    );
    assert_eq!(second["rows"].as_array().unwrap().len(), 2);

    let mut content = fs::read_to_string(&file).unwrap();
    content.push_str(&claude_line(SESSION, "m3", "2027-01-15T08:00:01Z", 30, 9));
    content.push('\n');
    fs::write(&file, content).unwrap();
    let third = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 3,
    );
    assert_eq!(third["rows"].as_array().unwrap().len(), 3);
    assert_eq!(third["rows"][2]["input"], json!(30));
}

#[test]
fn snapshot_estimates_supported_model_from_scanned_fields() {
    let dir = temp_dir("estimate");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    let line = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": SAMPLE_AT,
        "message": {
            "id": "m-est",
            "model": "claude-sonnet-4-5-20250929",
            "usage": {
                "input_tokens": 1_000_000,
                "output_tokens": 0,
                "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0
            }
        }
    })
    .to_string();
    fs::write(&file, format!("{line}\n")).unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let snap = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 1,
    );
    let row = &snap["rows"][0];
    assert_eq!(row["model"], json!("claude-sonnet-4-5-20250929"));
    assert_eq!(row["input"], json!(1_000_000));
    assert_eq!(row["estimatedCostMicros"], json!(3_000_000));
    assert_eq!(row["rateVersion"], json!(rate::RATE_VERSION));
}

#[test]
fn finish_scans_binding_and_clear_resets_history() {
    let dir = temp_dir("finish-clear");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(SESSION, "m1", SAMPLE_AT, 11, 2)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );

    let finished = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "finish",
        false,
        SAMPLE_MS + 1,
    );
    assert_eq!(finished, Value::Null);
    let read = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "read",
        false,
        ACTIVATION + 2,
    );
    assert_eq!(read["rows"].as_array().unwrap().len(), 1);

    let cleared = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "clear",
        false,
        SAMPLE_MS + 10_000,
    );
    assert_eq!(cleared["enabled"], json!(true));
    assert_eq!(cleared["rows"].as_array().unwrap().len(), 0);
    let after = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        SAMPLE_MS + 10_001,
    );
    assert_eq!(after["rows"].as_array().unwrap().len(), 0);

    let disabled = call(
        &ledger_path,
        &root,
        &home,
        vec![],
        "disable",
        false,
        SAMPLE_MS + 10_002,
    );
    assert_eq!(disabled["enabled"], json!(false));
}

#[test]
fn truncation_marks_partial_and_resets_cursor() {
    let dir = temp_dir("truncate");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            claude_line(SESSION, "m1", SAMPLE_AT, 10, 1),
            claude_line(SESSION, "m2", SAMPLE_AT, 12, 2)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("claude", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let first = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(first["rows"].as_array().unwrap().len(), 2);
    assert_eq!(first["partial"], json!(false));

    fs::write(
        &file,
        format!(
            "{}\n",
            claude_line(SESSION, "m9", "2027-01-15T08:00:01Z", 5, 1)
        ),
    )
    .unwrap();
    let second = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 2,
    );
    assert_eq!(second["partial"], json!(true));
    assert_eq!(second["rows"].as_array().unwrap().len(), 3);
    assert_eq!(second["rows"][2]["input"], json!(5));
}

#[test]
fn unbound_sessions_are_not_scanned() {
    let dir = temp_dir("unbound");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, OTHER_SESSION);
    fs::write(
        &file,
        format!("{}\n", claude_line(OTHER_SESSION, "m1", SAMPLE_AT, 10, 1)),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    call(
        &ledger_path,
        &root,
        &home,
        vec![binding("claude", SESSION, None)],
        "enable",
        false,
        ACTIVATION,
    );
    let snap = call(
        &ledger_path,
        &root,
        &home,
        vec![binding("claude", SESSION, None)],
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(snap["rows"].as_array().unwrap().len(), 0);
}

#[test]
fn quota_is_only_returned_when_authorized() {
    let dir = temp_dir("quota");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = codex_path(&home, SESSION);
    let line = json!({
        "timestamp": SAMPLE_AT,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {
                    "input_tokens": 100,
                    "cached_input_tokens": 20,
                    "output_tokens": 30,
                    "reasoning_output_tokens": 5,
                    "total_tokens": 130
                }
            },
            "rate_limits": {
                "primary": {
                    "used_percent": 42.5,
                    "window_minutes": 321,
                    "resets_at": 1_800_000_500_000u64
                },
                "secondary": {
                    "used_percent": 10.0,
                    "window_minutes": 10080,
                    "resets_at": 1_800_604_800_000u64
                }
            }
        }
    });
    fs::write(&file, format!("{}\n{line}\n", codex_meta(&root))).unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];
    call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );

    let hidden = call(
        &ledger_path,
        &root,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );
    let codex = hidden["clients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["provider"] == json!("codex"))
        .unwrap();
    assert_eq!(codex["quotas"], json!([]));

    let shown = call(
        &ledger_path,
        &root,
        &home,
        bindings,
        "read",
        true,
        ACTIVATION + 2,
    );
    let codex = shown["clients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["provider"] == json!("codex"))
        .unwrap();
    let quotas = codex["quotas"].as_array().unwrap();
    let primary = quotas
        .iter()
        .find(|q| q["windowMinutes"] == json!(321))
        .unwrap();
    assert_eq!(primary["usedPercent"], json!(42.5));
    assert_eq!(primary["resetsAt"], json!(1_800_000_500_000u64));
    assert_eq!(shown["rows"].as_array().unwrap().len(), 0);
}

#[test]
fn codex_resumed_in_other_root_fails_closed_partial() {
    let dir = temp_dir("codex-root");
    let home = dir.join("home");
    let root_a = dir.join("root-a");
    let root_b = dir.join("root-b");
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    let file = codex_path(&home, SESSION);
    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            codex_meta(&root_a),
            codex_token_line(SAMPLE_AT, 100)
        ),
    )
    .unwrap();
    let ledger_path = dir.join("ledger.json");
    let bindings = vec![binding("codex", SESSION, None)];
    call(
        &ledger_path,
        &root_b,
        &home,
        bindings.clone(),
        "enable",
        false,
        ACTIVATION,
    );
    let mismatch = call(
        &ledger_path,
        &root_b,
        &home,
        bindings.clone(),
        "refresh",
        false,
        ACTIVATION + 1,
    );
    assert_eq!(mismatch["rows"].as_array().unwrap().len(), 0);
    assert_eq!(mismatch["partial"], json!(true));

    let mut content = fs::read_to_string(&file).unwrap();
    content.push_str(&codex_token_line("2027-01-15T08:00:01Z", 140));
    content.push('\n');
    fs::write(&file, content).unwrap();
    let matching = call(
        &ledger_path,
        &root_a,
        &home,
        bindings,
        "refresh",
        false,
        ACTIVATION + 2,
    );
    let rows = matching["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["input"], json!(40));
}

#[test]
fn enable_after_a_finished_session_counts_it_again() {
    let dir = temp_dir("reenable-finished");
    let home = dir.join("home");
    let root = dir.join("root");
    fs::create_dir_all(&root).unwrap();
    let file = claude_path(&home, &root, SESSION);
    let ledger_path = dir.join("ledger.json");
    let live = vec![binding("claude", SESSION, None)];
    let run = |bindings: &[Binding], action: &str, at: u64| {
        call(
            &ledger_path,
            &root,
            &home,
            bindings.to_vec(),
            action,
            false,
            SAMPLE_MS + at,
        )
    };
    run(&[], "enable", 0);
    run(&live, "bind", 100);
    run(&live, "finish", 200);
    run(&[], "disable", 300);
    // The session came back while usage was off, so no bind was recorded.
    run(&live, "enable", 500);
    let first = claude_line(SESSION, "m1", "2027-01-15T08:00:01Z", 10, 5);
    fs::write(&file, format!("{first}\n")).unwrap();
    let snap = run(&live, "refresh", 2000);
    assert_eq!(snap["rows"].as_array().unwrap().len(), 1);
    assert_eq!(snap["rows"][0]["input"], json!(10));
    assert_eq!(snap["partial"], json!(false));

    run(&live, "clear", 2500);
    let second = claude_line(SESSION, "m2", "2027-01-15T08:00:03Z", 20, 5);
    fs::write(&file, format!("{first}\n{second}\n")).unwrap();
    let snap = run(&live, "refresh", 4000);
    assert_eq!(snap["rows"].as_array().unwrap().len(), 1);
    assert_eq!(snap["rows"][0]["input"], json!(20));
}

#[test]
fn unknown_start_is_partial_only_when_samples_were_skipped() {
    for (at, partial) in [
        ("2027-01-15T08:00:01Z", true),
        ("2027-01-15T07:59:00Z", false),
    ] {
        let dir = temp_dir("unknown-start");
        let home = dir.join("home");
        let root = dir.join("root");
        fs::create_dir_all(&root).unwrap();
        let line = claude_line(SESSION, "m1", at, 10, 5);
        fs::write(claude_path(&home, &root, SESSION), format!("{line}\n")).unwrap();
        let ledger_path = dir.join("ledger.json");
        let live = vec![binding("claude", SESSION, None)];
        call(
            &ledger_path,
            &root,
            &home,
            vec![],
            "enable",
            false,
            SAMPLE_MS,
        );
        let snap = call(
            &ledger_path,
            &root,
            &home,
            live,
            "refresh",
            false,
            SAMPLE_MS + 2000,
        );
        assert!(snap["rows"].as_array().unwrap().is_empty());
        assert_eq!(snap["partial"], json!(partial), "sample at {at}");
    }
}

#[test]
fn recorded_map_of_an_old_ledger_is_dropped() {
    let dir = temp_dir("recorded");
    let ledger_path = dir.join("ledger.json");
    fs::write(
        &ledger_path,
        json!({ "enabledSince": SAMPLE_MS, "recorded": { "k": SAMPLE_MS },
                "windows": { "claude\u{0}s": [SAMPLE_MS, null] } })
        .to_string(),
    )
    .unwrap();
    let root = dir.join("root");
    let snap = call(
        &ledger_path,
        &root,
        &dir,
        vec![],
        "refresh",
        false,
        SAMPLE_MS + 1,
    );
    assert_eq!(snap["enabled"], json!(true));
    assert!(!fs::read_to_string(&ledger_path)
        .unwrap()
        .contains("recorded"));
}

/// A home, a root and a ledger for one session's log.
struct Log {
    home: PathBuf,
    root: PathBuf,
    ledger: PathBuf,
    provider: &'static str,
}

impl Log {
    fn new(provider: &'static str) -> Self {
        let dir = temp_dir(provider);
        let root = dir.join("root");
        fs::create_dir_all(root.join("sub")).unwrap();
        Self {
            home: dir.join("home"),
            root,
            ledger: dir.join("ledger.json"),
            provider,
        }
    }

    fn write(&self, lines: &[String]) {
        let file = match self.provider {
            "claude" => claude_path(&self.home, &self.root, SESSION),
            _ => codex_path(&self.home, SESSION),
        };
        fs::write(
            file,
            lines
                .iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>(),
        )
        .unwrap();
    }

    /// `live` says whether a pane holds the session; times are after SAMPLE_MS.
    fn run(&self, live: bool, action: &str, at: u64) -> Value {
        let bindings = live.then(|| binding(self.provider, SESSION, Some("run-1")));
        let bindings = bindings.into_iter().collect();
        call(
            &self.ledger,
            &self.root,
            &self.home,
            bindings,
            action,
            false,
            SAMPLE_MS + at,
        )
    }
}

fn at(ms: u64) -> String {
    format!(
        "2027-01-15T08:{:02}:{:02}.{:03}Z",
        ms / 60_000,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn inputs(snap: &Value) -> Vec<u64> {
    snap["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["input"].as_u64().unwrap())
        .collect()
}

/// Messages with inputs 1..=count, one per second, with long texts between.
fn long_transcript(count: u64) -> Vec<String> {
    let text = json!({ "type": "user", "text": "x".repeat(200_000) }).to_string();
    (1..=count)
        .flat_map(|n| {
            [
                text.clone(),
                claude_line(SESSION, &format!("m{n}"), &at(n * 1000), n, 1),
            ]
        })
        .collect()
}

#[test]
fn a_long_transcript_is_read_to_its_end_when_the_session_ends() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    let lines = long_transcript(50);
    log.write(&lines);
    assert!(lines.iter().map(String::len).sum::<usize>() as u64 > 2 * SCAN_PIECE_BYTES);
    log.run(true, "finish", 60_000);
    let saved = ledger::Ledger::load(&log.ledger).unwrap();
    assert_eq!(
        saved.rows.iter().map(|r| r.input).collect::<Vec<_>>(),
        (1..=50).collect::<Vec<_>>()
    );
    let snap = log.run(false, "read", 90_000);
    assert_eq!(inputs(&snap).len(), 50);
    assert_eq!(snap["partial"], json!(false));
}

#[test]
fn a_session_an_older_version_left_half_read_is_caught_up() {
    let log = Log::new("claude");
    let lines = long_transcript(10);
    log.write(&lines);
    let half: usize = lines[..8].iter().map(|line| line.len() + 1).sum();
    let hashed = opaque(SESSION);
    let rows: Vec<Value> = (1..=4)
        .map(|n| json!({
            "at": SAMPLE_MS + n * 1000, "provider": "claude", "session": hashed, "worker": "run-1",
            "model": "claude-sonnet-4", "input": n, "output": 1, "cacheRead": 3, "cacheWrite": 4,
            "costMicros": null
        }))
        .collect();
    let owner = ledger::owner_key("claude", &hashed);
    let open = SAMPLE_MS.to_string();
    let close = (SAMPLE_MS + 9500).to_string();
    let old = json!({
        "enabledSince": SAMPLE_MS, "partial": false, "rows": rows,
        "cursors": { ledger::cursor_key("claude", SESSION): half },
        "owned": { owner: { open: true, close: false } }
    });
    fs::write(&log.ledger, old.to_string()).unwrap();
    let snap = log.run(false, "read", 60_000);
    // The tenth message came after the session had ended.
    assert_eq!(inputs(&snap), (1..=9).collect::<Vec<_>>());
    assert_eq!(snap["rows"][8]["worker"], json!("run-1"));
    let saved = fs::read_to_string(&log.ledger).unwrap();
    assert!(!saved.contains(SESSION), "no raw session id");
    assert_eq!(
        ledger::Ledger::load(&log.ledger).unwrap().unread().count(),
        0
    );
    assert_eq!(inputs(&log.run(false, "read", 61_000)).len(), 9);
}

#[test]
fn a_pane_lost_without_a_finish_is_read_once_more_and_then_closed() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    log.write(&long_transcript(2));
    assert_eq!(inputs(&log.run(false, "read", 5000)), [1, 2]);
    // Used later outside Tyller.
    let mut lines = long_transcript(2);
    lines.push(claude_line(SESSION, "m3", &at(20_000), 3, 1));
    log.write(&lines);
    assert_eq!(inputs(&log.run(false, "read", 30_000)), [1, 2]);
}

#[test]
fn an_open_panel_sees_a_running_session_without_a_refresh() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    let line = |n: u64, output| claude_line(SESSION, &format!("m{n}"), &at(n * 1000), n, output);
    log.write(&[line(1, 1)]);
    assert_eq!(inputs(&log.run(true, "read", 1500)), [1]);
    // A line half written is read once it is whole.
    let half = line(2, 1);
    let file = claude_path(&log.home, &log.root, SESSION);
    fs::write(&file, format!("{}\n{}", line(1, 1), &half[..40])).unwrap();
    let snap = log.run(true, "read", 2500);
    assert_eq!((inputs(&snap), &snap["partial"]), (vec![1], &json!(false)));
    // The parts of one message repeat its usage; the last has the full output.
    log.write(&[line(1, 1), line(2, 1), line(2, 90)]);
    let before = {
        let snap = log.run(true, "read", 3000);
        assert_eq!(
            (inputs(&snap), &snap["rows"][1]["output"]),
            (vec![1, 2], &json!(90))
        );
        fs::metadata(&log.ledger).unwrap().modified().unwrap()
    };
    assert_eq!(log.run(true, "follow", 3500)["clients"], json!([]));
    let after = fs::metadata(&log.ledger).unwrap().modified().unwrap();
    assert_eq!(before, after, "nothing new, nothing written");
}

#[test]
fn a_session_that_came_back_unnoticed_is_recorded_again() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    log.run(true, "finish", 500);
    log.run(true, "read", 900);
    log.write(&long_transcript(1));
    assert_eq!(inputs(&log.run(true, "read", 2000)), [1]);
}

#[test]
fn claude_cache_writes_keep_their_duration_and_get_a_cost() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    let mut line: Value =
        serde_json::from_str(&claude_line(SESSION, "m1", &at(1000), 1000, 2000)).unwrap();
    line["message"]["model"] = json!("claude-opus-5-6");
    line["message"]["usage"] = json!({
        "input_tokens": 1000, "output_tokens": 2000, "cache_read_input_tokens": 50_000,
        "cache_creation_input_tokens": 4000,
        "cache_creation": { "ephemeral_5m_input_tokens": 3000, "ephemeral_1h_input_tokens": 1000 }
    });
    log.write(&[line.to_string()]);
    let snap = log.run(true, "read", 2000);
    assert_eq!(snap["rows"][0]["cacheWrite1h"], json!(1000));
    assert_eq!(snap["rows"][0]["estimatedCostMicros"], json!(77_000));
}

fn codex_model_line(kind: &str, model: &str) -> String {
    json!({
        "timestamp": SAMPLE_AT, "type": kind,
        "payload": { "model": model, "session_id": SESSION, "usage": { "input_tokens": 999_999 } }
    })
    .to_string()
}

/// One request, with the totals `before` it: input, cached, written, output.
fn codex_request(ms: u64, before: [u64; 4], own: [u64; 4]) -> String {
    let usage = |[input, cached, written, output]: [u64; 4]| {
        json!({
            "input_tokens": input, "cached_input_tokens": cached, "cache_write_input_tokens": written,
            "output_tokens": output, "reasoning_output_tokens": 0, "total_tokens": input + output
        })
    };
    let total = std::array::from_fn(|i| before[i] + own[i]);
    json!({
        "timestamp": at(ms), "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": { "total_token_usage": usage(total), "last_token_usage": usage(own) }
        }
    })
    .to_string()
}

#[test]
fn codex_requests_count_once_with_model_cache_writes_and_cost() {
    let log = Log::new("codex");
    log.run(true, "bind", 1);
    let first = [272_000, 260_000, 10_000, 100];
    let mut lines = vec![
        // Started in a folder of the Space.
        codex_meta(&log.root.join("sub")),
        codex_model_line("turn_context", "gpt-6.2-sol"),
        codex_model_line("token_usage_record", "gpt-6.2-sol"),
        codex_request(1000, [0; 4], first),
        codex_request(1100, [0; 4], first),
    ];
    log.write(&lines);
    let snap = log.run(true, "read", 2000);
    let rows = snap["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "the first request, once: {rows:?}");
    assert_eq!(rows[0]["model"], json!("gpt-6.2-sol"));
    assert_eq!(
        (&rows[0]["input"], &rows[0]["cacheWrite"]),
        (&json!(2000), &json!(10_000))
    );
    assert_eq!(rows[0]["estimatedCostMicros"], json!(56_000));

    // The next scan starts inside the file, after the model was named.
    lines.push(codex_request(3000, first, [1000, 0, 0, 10]));
    log.write(&lines);
    // As an older version left it: no model saved.
    let mut saved = ledger::Ledger::load(&log.ledger).unwrap();
    saved.models.clear();
    saved.save(&log.ledger, SAMPLE_MS).unwrap();
    let snap = log.run(true, "read", 4000);
    assert_eq!(inputs(&snap), [2000, 1000]);
    assert_eq!(snap["rows"][1]["model"], json!("gpt-6.2-sol"));
}

#[test]
fn codex_first_total_of_an_unknown_past_is_not_counted() {
    let log = Log::new("codex");
    log.run(true, "enable", 0);
    let first = [500, 0, 0, 5];
    log.write(&[
        codex_meta(&log.root),
        codex_request(1000, [9000, 0, 0, 90], first),
        codex_request(2000, [9500, 0, 0, 95], [40, 0, 0, 1]),
    ]);
    assert_eq!(inputs(&log.run(true, "read", 3000)), [40]);
}

impl Log {
    /// Write the log of a subagent of the session.
    fn write_subagent(&self, name: &str, lines: &[String]) -> PathBuf {
        let dir = claude_path(&self.home, &self.root, SESSION)
            .with_extension("")
            .join("subagents");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(name);
        fs::write(
            &file,
            lines
                .iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>(),
        )
        .unwrap();
        file
    }

    fn saved(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.ledger).unwrap()).unwrap()
    }

    fn save(&self, ledger: &Value) {
        fs::write(&self.ledger, ledger.to_string()).unwrap();
    }
}

#[test]
fn subagents_count_under_their_session_while_it_runs_and_after_it_ended() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    let line =
        |id: &str, second: u64, input| claude_line(SESSION, id, &at(second * 1000), input, 1);
    log.write(&[line("m1", 1, 1), line("m2", 5, 2)]);
    let mut first = vec![line("a1", 2, 10)];
    log.write_subagent("agent-one.jsonl", &first);
    log.write_subagent("notes.jsonl", &[line("x", 2, 1000)]);
    let snap = log.run(true, "read", 6000);
    assert_eq!(inputs(&snap), [1, 10, 2], "in order of time");
    assert_eq!(snap["rows"][1]["worker"], json!("run-1"));
    assert_eq!(snap["rows"][1]["session"], json!(opaque(SESSION)));

    // The session's own log stays as it is; one subagent goes on, one is new.
    first.push(line("a2", 7, 20));
    log.write_subagent("agent-one.jsonl", &first);
    log.write_subagent("agent-two.jsonl", &[line("b1", 8, 30)]);
    assert_eq!(inputs(&log.run(true, "follow", 9000)), [1, 10, 2, 20, 30]);
    let before = fs::metadata(&log.ledger).unwrap().modified().unwrap();
    log.run(true, "follow", 9500);
    assert_eq!(
        before,
        fs::metadata(&log.ledger).unwrap().modified().unwrap()
    );

    first.push(line("a3", 10, 40));
    first.push(line("a4", 30, 5000));
    log.write_subagent("agent-one.jsonl", &first);
    log.run(true, "finish", 20_000);
    log.write_subagent("agent-three.jsonl", &[line("c1", 11, 50)]);
    let snap = log.run(false, "read", 60_000);
    assert_eq!(
        inputs(&snap),
        [1, 10, 2, 20, 30, 40, 50],
        "nothing after the end"
    );
    assert_eq!(snap["partial"], json!(false));
    let saved = fs::read_to_string(&log.ledger).unwrap();
    assert!(!saved.contains(SESSION) && !saved.contains("agent-one"));
}

#[test]
fn subagents_of_a_session_read_before_they_were_known_are_caught_up() {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    log.write(&[claude_line(SESSION, "m1", &at(1000), 1, 1)]);
    log.run(true, "finish", 5000);
    log.run(false, "read", 60_000);
    log.write_subagent(
        "agent-one.jsonl",
        &[claude_line(SESSION, "a1", &at(2000), 10, 1)],
    );
    assert_eq!(
        inputs(&log.run(false, "read", 61_000)),
        [1],
        "this session is done"
    );
    let mut old = log.saved();
    old.as_object_mut().unwrap().remove("version");
    log.save(&old);
    assert_eq!(inputs(&log.run(false, "read", 62_000)), [1, 10]);
}

#[cfg(unix)]
#[test]
fn linked_subagent_logs_are_not_read() {
    use std::os::unix::fs::symlink;
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    log.write(&[claude_line(SESSION, "m1", &at(1000), 1, 1)]);
    let real = log.write_subagent("other.txt", &[claude_line(SESSION, "a1", &at(2000), 10, 1)]);
    symlink(&real, real.with_file_name("agent-link.jsonl")).unwrap();
    assert_eq!(inputs(&log.run(true, "read", 3000)), [1]);
    let dir = real.parent().unwrap();
    fs::remove_file(dir.join("agent-link.jsonl")).unwrap();
    fs::rename(&real, dir.join("agent-one.jsonl")).unwrap();
    let moved = log.root.join("moved");
    fs::rename(dir, &moved).unwrap();
    symlink(&moved, dir).unwrap();
    assert_eq!(inputs(&log.run(true, "read", 3500)), [1]);
}

/// A ledger as an older version left it: partial, without saying why, and
/// with the last message of three passed over.
fn old_partial() -> Log {
    let log = Log::new("claude");
    log.run(true, "bind", 1);
    let lines: Vec<String> = (1..=3)
        .map(|n| claude_line(SESSION, &format!("m{n}"), &at(n * 1000), n, 1))
        .collect();
    log.write(&lines[..2]);
    log.run(true, "finish", 5000);
    log.write(&lines);
    let mut old = log.saved();
    let fields = old.as_object_mut().unwrap();
    fields.remove("version");
    fields.remove("gaps");
    fields.insert("partial".into(), json!(true));
    let end = lines.iter().map(|line| line.len() + 1).sum::<usize>();
    fields["cursors"][ledger::cursor_key("claude", SESSION)] = json!(end);
    log.save(&old);
    log
}

#[test]
fn an_old_partial_mark_goes_once_everything_is_read_again() {
    let log = old_partial();
    // A change in the background keeps the mark until all is checked.
    let other = vec![binding("claude", OTHER_SESSION, None)];
    call(
        &log.ledger,
        &log.root,
        &log.home,
        other.clone(),
        "bind",
        false,
        SAMPLE_MS + 50_000,
    );
    let saved = ledger::Ledger::load(&log.ledger).unwrap();
    assert!(saved.rechecking() && saved.partial());
    let snap = log.run(false, "read", 60_000);
    assert_eq!(
        inputs(&snap),
        [1, 2, 3],
        "each once, with the one passed over"
    );
    assert_eq!(
        (&snap["partial"], &snap["missing"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(log.run(false, "read", 61_000)["partial"], json!(false));
}

#[test]
fn an_old_partial_mark_stays_with_its_reason_when_something_is_missing() {
    let gone = old_partial();
    fs::remove_file(claude_path(&gone.home, &gone.root, SESSION)).unwrap();
    assert_eq!(
        gone.run(false, "read", 60_000)["missing"],
        json!(["skipped"])
    );

    let pruned = old_partial();
    let mut old = pruned.saved();
    old["prunedBefore"] = json!(SAMPLE_MS - 1);
    pruned.save(&old);
    assert_eq!(
        pruned.run(false, "read", 60_000)["missing"],
        json!(["pruned"])
    );

    let past = old_partial();
    let mut old = past.saved();
    old["enabledSince"] = json!(SAMPLE_MS);
    let key = ledger::owner_key("claude", &opaque(SESSION));
    let (close, open) = (
        (SAMPLE_MS + 1500).to_string(),
        (SAMPLE_MS + 1501).to_string(),
    );
    old["owned"][key] = json!({ close: false, open: true });
    past.save(&old);
    assert_eq!(past.run(false, "read", 60_000)["missing"], json!(["past"]));
}

#[test]
fn a_log_quota_belongs_to_the_account_its_worker_ran_with() {
    let dir = temp_dir("account-quota");
    let (home, root) = (dir.join("home"), dir.join("repo"));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        codex_path(&home, SESSION),
        format!("{}\n{}\n", codex_meta(&root), codex_quota_line()),
    )
    .unwrap();
    let path = dir.join("ledger.json");
    let worker = Binding {
        account: Some("acct-a".into()),
        ..binding("codex", SESSION, Some("run-1"))
    };
    for (action, at) in [("enable", 0), ("refresh", 1)] {
        call(
            &path,
            &root,
            &home,
            vec![worker.clone()],
            action,
            false,
            ACTIVATION + at,
        );
    }
    // Neither the CLI's own login nor another account shows it.
    assert!(cached_quotas(&path, "codex").is_empty());
    assert!(cached_quotas(&path, &quota_key("codex", Some("acct-b"))).is_empty());
    let own = quota_key("codex", Some("acct-a"));
    assert!(!cached_quotas(&path, &own).is_empty());
    quota_cache::forget_quotas("acct-b");
    assert!(!cached_quotas(&path, &own).is_empty());
    quota_cache::forget_quotas("acct-a");
    assert!(cached_quotas(&path, &own).is_empty());
}

#[cfg(unix)]
#[test]
fn the_snapshot_names_accounts_but_no_folder_login_or_cli_output() {
    use profiles::{change, folder, Change, Profiles};
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("accounts-snapshot");
    let (home, root) = (dir.join("home"), dir.join("root"));
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&root).unwrap();
    // It answers with the number in its own folder, and says too much.
    fs::write(
        bin.join("codex"),
        "#!/bin/sh\necho \"SECRET $CODEX_HOME\" >&2\n\
         while IFS= read -r line; do case \"$line\" in\n\
         *'\"initialize\"'*) echo '{\"id\":1,\"result\":{\"codexHome\":\"SECRET\"}}' ;;\n\
         *account/read*) echo '{\"id\":3,\"result\":{\"account\":{\"email\":\"SECRET@x.test\",\"planType\":\"plus\"}}}' ;;\n\
         *rateLimits/read*) echo \"{\\\"id\\\":2,\\\"result\\\":{\\\"accountId\\\":\\\"SECRET\\\",\\\"rateLimits\\\":{\\\"primary\\\":{\\\"usedPercent\\\":$(cat \"$CODEX_HOME/used\" || echo 1),\\\"windowDurationMins\\\":300}}}}\" ;;\n\
         esac; done\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
    for label in ["Work", "Home"] {
        let provider = "codex".to_owned();
        let label = label.to_owned();
        change(&dir, &Change::Add { provider, label }).unwrap();
    }
    let profiles = Profiles::load(&dir).unwrap();
    let refs: Vec<String> = profiles.of("codex").map(|a| a.reference.clone()).collect();
    for (reference, used) in refs.iter().zip(["30", "100"]) {
        fs::create_dir_all(folder(&dir, reference)).unwrap();
        fs::write(folder(&dir, reference).join("used"), used).unwrap();
        fs::write(folder(&dir, reference).join("auth.json"), "SECRET").unwrap();
    }
    let account = Some(refs[0].clone());
    let provider = "codex".to_owned();
    change(&dir, &Change::Select { provider, account }).unwrap();

    let clients = |_| vec![json!({"provider":"codex","installed":true,"auth":"Unknown"})];
    let path = dir.join("ledger.json");
    let ask = |action, show, at| {
        execute_inner(
            &path,
            &root,
            Some(&home),
            vec![],
            action,
            show,
            at,
            &clients,
        )
        .unwrap()
    };
    let settled = |action, show, at| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let value = ask(action, show, at);
            let accounts = value["clients"][0]["accounts"].as_array().cloned();
            let waits = |a: &Value| a["quotaPending"] == json!(true);
            if !accounts.unwrap_or_default().iter().any(waits) {
                return value;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    // Looking asks only the account that is used next.
    let seen = settled("read", true, ACTIVATION);
    let accounts = &seen["clients"][0]["accounts"];
    assert_eq!(accounts[0]["label"], json!("Work"));
    assert_eq!(accounts[0]["selected"], json!(true));
    assert_eq!(accounts[0]["quotas"][0]["usedPercent"], json!(30.0));
    assert_eq!(accounts[1]["accountState"], json!("unknown"));
    assert_eq!(accounts[1]["observedAt"], Value::Null);
    // Refresh asks all of them.
    let fresh = settled("refresh", true, ACTIVATION + 1);
    let accounts = &fresh["clients"][0]["accounts"];
    assert_eq!(accounts[1]["accountState"], json!("exhausted"));
    assert_eq!(accounts[1]["plan"], json!("Plus"));
    for value in [&seen, &fresh] {
        let text = value.to_string();
        assert!(!text.contains("SECRET"), "{text}");
        assert!(!text.contains(&*dir.to_string_lossy()), "{text}");
    }
    // Names are private too: without the quota right there are none.
    let denied = ask("refresh", false, ACTIVATION + 2);
    assert!(denied["clients"][0].get("accounts").is_none());
}

use super::*;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};

/// Follows the terminal host's control socket so hook events from hosted
/// shells are displayed in the running app, mirroring the in-process path.
static HOST_HOOK_FOLLOWER_STARTED: AtomicBool = AtomicBool::new(false);

pub(super) fn start_host_hook_follower(app: AppHandle) {
    if HOST_HOOK_FOLLOWER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("tyller-hosted-hook-follower".into())
        .spawn(move || loop {
            if let Err(error) = follow_host_hooks(&app) {
                log::debug!("hosted hook follower: {error}");
            }
            std::thread::sleep(Duration::from_secs(1));
        });
}

#[cfg(unix)]
fn follow_host_hooks(app: &AppHandle) -> Result<(), String> {
    use serde_json::Value;
    use std::os::unix::net::UnixStream;

    let config = config()?;
    let descriptor_path = config.spec.socket.with_file_name("control.json");
    let bytes = std::fs::read(&descriptor_path)
        .map_err(|error| format!("read host control descriptor: {error}"))?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse host control descriptor: {error}"))?;
    let host_token = body
        .get("token")
        .and_then(Value::as_str)
        .ok_or("host control descriptor has no token")?;
    let control_socket = config.spec.socket.with_file_name("control.sock");

    let stream = UnixStream::connect(&control_socket)
        .map_err(|error| format!("connect host control socket: {error}"))?;
    let mut writer = stream
        .try_clone()
        .map_err(|error| format!("clone host control stream: {error}"))?;
    let request = serde_json::json!({
        "protocol": 1,
        "id": "follow",
        "token": host_token,
        "method": "follow",
    });
    writeln!(writer, "{}", request).map_err(|error| format!("write follow request: {error}"))?;
    writer
        .flush()
        .map_err(|error| format!("flush follow request: {error}"))?;

    let mut reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|error| format!("clone host control reader: {error}"))?,
    );
    let mut first = String::new();
    reader
        .read_line(&mut first)
        .map_err(|error| format!("read follow reply: {error}"))?;
    let reply: Value =
        serde_json::from_str(&first).map_err(|error| format!("parse follow reply: {error}"))?;
    if reply.get("ok") != Some(&serde_json::Value::Bool(true)) {
        return Err("host control refused the follower".to_string());
    }

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Err("host control follower reached end of stream".to_string()),
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                let Some(wire) = value.get("pty").and_then(Value::as_u64) else {
                    continue;
                };
                if let Some(id) = value.get("public_id").and_then(Value::as_str) {
                    let Ok(pty) = hosted_ids::app_id(wire) else {
                        continue;
                    };
                    let id = id.to_string();
                    let app = app.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let response =
                            crate::modules::control::hosted_public(&app, pty, &id, value);
                        if let Ok(result) = serde_json::to_value(response) {
                            send_host_result(&id, &result);
                        }
                    });
                    continue;
                }
                let Some(event) = value.get("event").cloned() else {
                    continue;
                };
                let decision_id = value
                    .get("decision_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let Ok(app_id) = super::super::hosted_ids::app_id(wire) else {
                    continue;
                };
                crate::modules::agent_events::handle_hosted(app, app_id, event, decision_id);
            }
            Err(error) => return Err(format!("read hosted hook event: {error}")),
        }
    }
}

#[cfg(not(unix))]
fn follow_host_hooks(_app: &AppHandle) -> Result<(), String> {
    Err("hosted hook follower needs a Unix socket".to_string())
}

/// Maps an in-app broker request id to the host control decision id.
static HOST_DECISIONS: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> =
    std::sync::Mutex::new(None);

fn host_decisions(
) -> std::sync::MutexGuard<'static, Option<std::collections::HashMap<String, String>>> {
    let mut guard = HOST_DECISIONS.lock().unwrap();
    if guard.is_none() {
        *guard = Some(std::collections::HashMap::new());
    }
    guard
}

pub fn remember_host_decision(broker_id: String, host_id: String) {
    host_decisions()
        .as_mut()
        .unwrap()
        .insert(broker_id, host_id);
}

pub fn take_host_decision(broker_id: &str) -> Option<String> {
    host_decisions().as_mut().unwrap().remove(broker_id)
}

#[cfg(not(unix))]
pub fn send_host_decision(_host_id: &str, _decision: &tyller_control_protocol::hook::HookDecision) {
}

#[cfg(unix)]
pub fn send_host_decision(host_id: &str, decision: &tyller_control_protocol::hook::HookDecision) {
    // Remove any broker mapping that pointed at this host id.
    {
        let mut guard = host_decisions();
        if let Some(map) = guard.as_mut() {
            map.retain(|_, value| value != host_id);
        }
    }
    if let Ok(result) = serde_json::to_value(decision) {
        send_host_result(host_id, &result);
    }
}

#[cfg(unix)]
fn send_host_result(host_id: &str, decision: &serde_json::Value) {
    let Ok(config) = config() else {
        return;
    };
    let descriptor_path = config.spec.socket.with_file_name("control.json");
    let Ok(bytes) = std::fs::read(&descriptor_path) else {
        return;
    };
    let Ok(body): Result<serde_json::Value, _> = serde_json::from_slice(&bytes) else {
        return;
    };
    let Some(host_token) = body.get("token").and_then(serde_json::Value::as_str) else {
        return;
    };
    let control_socket = config.spec.socket.with_file_name("control.sock");
    let Ok(stream) = std::os::unix::net::UnixStream::connect(&control_socket) else {
        return;
    };
    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let request = serde_json::json!({
        "protocol": 1,
        "id": "decision",
        "token": host_token,
        "method": "decision",
        "params": {
            "id": host_id,
            "decision": decision,
        },
    });
    use std::io::Write;
    let _ = writeln!(writer, "{}", request);
    let _ = writer.flush();
}

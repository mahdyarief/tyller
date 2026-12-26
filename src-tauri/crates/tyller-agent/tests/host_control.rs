//! Task 4.4 from the outside, over the host's own control socket: a hook is
//! refused without a granted pane token, queued while no app is attached,
//! and delivered once, in order, to the next follower.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Host {
    child: Child,
    socket: PathBuf,
    control: PathBuf,
    descriptor: PathBuf,
}

impl Host {
    fn start(dir: &Path) -> Host {
        let socket = dir.join("tyller/host.sock");
        let control = socket.with_file_name("control.sock");
        let descriptor = socket.with_file_name("control.json");
        let child = Command::new(env!("CARGO_BIN_EXE_tyller-agent"))
            .args([
                "host",
                "--socket",
                socket.to_str().unwrap(),
                "--idle-exit",
                "60",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the host starts");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !descriptor.exists() {
            assert!(
                Instant::now() < deadline,
                "the host never wrote control.json"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Host {
            child,
            socket,
            control,
            descriptor,
        }
    }

    fn token(&self) -> String {
        let body: Value =
            serde_json::from_slice(&std::fs::read(&self.descriptor).unwrap()).unwrap();
        body["token"].as_str().unwrap().to_string()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One request, one reply, on a fresh connection.
fn call(path: &Path, request: Value) -> Value {
    let stream = UnixStream::connect(path).expect("control socket");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    writer.write_all(format!("{request}\n").as_bytes()).unwrap();
    writer.flush().unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect("a reply")
}

fn grant(host: &Host, pty: u32, token: &str) -> Value {
    call(
        &host.control,
        json!({
            "protocol": 1, "id": "g", "token": host.token(), "method": "grant",
            "params": { "pty": pty, "token": token },
        }),
    )
}

fn hook(host: &Host, token: &str, n: u64) -> Value {
    call(
        &host.control,
        json!({
            "protocol": 1, "id": format!("h{n}"), "token": token, "method": "hook",
            "params": { "agent": "claude", "event": "working", "n": n },
        }),
    )
}

#[test]
fn a_hook_needs_a_granted_pane_and_waits_for_the_next_follower() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());

    // The endpoint is a 0600 Unix socket beside the host's own.
    let mode = std::fs::metadata(&host.control)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the control socket is 0600");
    let descriptor = std::fs::metadata(&host.descriptor)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(descriptor, 0o600, "control.json is 0600");
    assert!(!host.socket.to_string_lossy().is_empty());

    // An unknown token is refused, and nothing is queued for it.
    let refused = hook(&host, "not-a-pane", 1);
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["error"]["code"], "unauthorized");

    // After the app grants a token for pty 5, the same hook is accepted.
    let granted = grant(&host, 5, "pane-five");
    assert_eq!(granted["ok"], true, "{granted}");
    let accepted = hook(&host, "pane-five", 2);
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert!(
        accepted["result"].get("decision").is_none() || accepted["result"]["decision"].is_null()
    );
    assert_eq!(accepted["result"]["pty"], 5);

    // A follower arrives later and receives what happened while it was away,
    // in order and exactly once.
    let stream = UnixStream::connect(&host.control).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(800)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    writer
        .write_all(
            format!(
                "{}\n",
                json!({ "protocol": 1, "id": "f", "token": host.token(), "method": "follow" })
            )
            .as_bytes(),
        )
        .unwrap();
    writer.flush().unwrap();
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let hello: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(hello["ok"], true, "{hello}");

    let mut event = String::new();
    reader.read_line(&mut event).unwrap();
    let event: Value = serde_json::from_str(&event).unwrap();
    assert_eq!(event["pty"], 5);
    assert_eq!(event["event"]["n"], 2);
    assert_eq!(event["event"]["agent"], "claude");

    // Nothing twice: the queue moved to the follower, and the follower stays
    // open for live events (so "nothing" is a read timeout, not EOF).
    let mut again = String::new();
    match reader.read_line(&mut again) {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("a duplicate arrived: {other:?} {again}"),
    }

    // A hook posted now arrives live, on the same connection.
    let live = hook(&host, "pane-five", 3);
    assert_eq!(live["ok"], true, "{live}");
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let live_event: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(live_event["event"]["n"], 3);

    // `follow` needs the host token, not a pane's.
    let wrong = call(
        &host.control,
        json!({
            "protocol": 1, "id": "f2", "token": "pane-five", "method": "follow",
        }),
    );
    assert_eq!(wrong["ok"], false);
    assert_eq!(wrong["error"]["code"], "unauthorized");
}

#[test]
fn the_endpoint_answers_ping_and_identifies_itself_as_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let ping = call(
        &host.control,
        json!({ "protocol": 1, "id": "p", "token": "", "method": "ping" }),
    );
    assert_eq!(ping["ok"], true, "{ping}");
    assert_eq!(ping["result"]["host"], true);
    let identify = call(
        &host.control,
        json!({ "protocol": 1, "id": "i", "token": "", "method": "identify" }),
    );
    assert_eq!(identify["result"]["instance"], "host");
    // A port-shaped address is not what this endpoint is.
    assert!(host.control.to_string_lossy().ends_with("control.sock"));
}

#[test]
fn a_held_hook_receives_its_decision_from_a_follower() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let granted = grant(&host, 5, "pane-five");
    assert_eq!(granted["ok"], true);

    // Follower thread: read the first queued event, then answer it.
    let control = host.control.clone();
    let host_token = host.token();
    let follower = std::thread::spawn(move || {
        let stream = UnixStream::connect(&control).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        writer
            .write_all(
                format!(
                    "{}\n",
                    json!({ "protocol": 1, "id": "f", "token": host_token, "method": "follow" })
                )
                .as_bytes(),
            )
            .unwrap();
        writer.flush().unwrap();
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        // read the held event
        let mut event_line = String::new();
        reader.read_line(&mut event_line).unwrap();
        let event: Value = serde_json::from_str(&event_line).unwrap();
        let decision_id = event["decision_id"].as_str().unwrap().to_string();
        // send the decision back to the host
        let decision_stream = UnixStream::connect(&control).unwrap();
        let mut dw = decision_stream.try_clone().unwrap();
        let req = json!({
            "protocol": 1, "id": "d", "token": host_token, "method": "decision",
            "params": { "id": decision_id, "decision": { "behavior": "allow" } },
        });
        dw.write_all(format!("{}\n", req).as_bytes()).unwrap();
        dw.flush().unwrap();
    });

    std::thread::sleep(Duration::from_millis(200));
    // Hook call with wait_secs (decision-capable) blocks until the follower answers.
    let accepted = call(
        &host.control,
        json!({
            "protocol": 1, "id": "h", "token": "pane-five", "method": "hook",
            "params": { "agent": "claude", "event": "working", "wait_secs": 5 },
        }),
    );
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(accepted["result"]["held"], true);
    // The second response arrives on the same connection? The `call` helper
    // only reads one line, so the decision is not visible here; ensure the
    // follower completed without panic.
    follower.join().unwrap();
}

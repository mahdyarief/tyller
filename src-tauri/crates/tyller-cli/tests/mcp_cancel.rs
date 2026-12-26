//! A cancelled MCP call against a host that never answers: the real
//! `tyller-cli mcp` process, so the 7 s limit is the shipped one.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[test]
fn a_cancelled_call_ends_at_the_limit_and_the_next_request_is_served() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut silent = Vec::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            if request["method"] == "capabilities" {
                let result = json!({ "public_ops": ["get_context"] });
                let answer =
                    json!({ "protocol": 1, "id": request["id"], "ok": true, "result": result });
                writeln!(stream, "{answer}").unwrap();
            } else {
                silent.push(stream);
            }
        }
    });

    let mut server = Command::new(env!("CARGO_BIN_EXE_tyller-cli"))
        .arg("mcp")
        .env("TYLLER_CONTROL_ADDR", address)
        .env("TYLLER_CONTROL_TOKEN", "fixture")
        .env("TYLLER_PANE_ID", "7")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    let started = Instant::now();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_context"}}),
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let answers: Vec<Value> = BufReader::new(server.stdout.take().unwrap())
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    let elapsed = started.elapsed();
    assert!(server.wait().unwrap().success());

    let ids: Vec<_> = answers.iter().map(|a| a["id"].as_u64()).collect();
    assert_eq!(ids, [Some(1), Some(2), Some(3)]);
    assert_eq!(answers[1]["result"]["isError"], true);
    let text = answers[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("timeout:"), "{text}");
    assert!(
        elapsed >= Duration::from_secs(6) && elapsed < Duration::from_secs(20),
        "{elapsed:?}"
    );
}

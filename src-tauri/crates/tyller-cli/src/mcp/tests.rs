use super::*;
use std::io::Cursor;

struct Fake {
    ops: Vec<String>,
    calls: Vec<(String, Value)>,
    error: Option<Error>,
}

impl Fake {
    fn new(ops: &[&str]) -> Self {
        Self {
            ops: ops.iter().map(|op| op.to_string()).collect(),
            calls: Vec::new(),
            error: None,
        }
    }

    fn handle(&mut self, state: State, line: &str) -> Option<Value> {
        let (sender, incoming) = mpsc::channel();
        drop(sender);
        let mut server = Server {
            backend: &mut *self,
            state,
            incoming,
            deferred: VecDeque::new(),
            closed: false,
        };
        handle_line(&mut server, line.as_bytes())
    }
}

impl Backend for Fake {
    fn operations(&mut self) -> Result<Vec<String>, Error> {
        Ok(self.ops.clone())
    }

    fn call(&mut self, op: &str, args: Value) -> Result<Value, Error> {
        self.calls.push((op.to_string(), args));
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(json!({ "op": op }))
    }
}

fn frames(bytes: Vec<u8>) -> Receiver<Frame> {
    let (sender, incoming) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = Cursor::new(bytes);
        loop {
            match read_frame(&mut reader) {
                Ok(Frame::Eof) | Err(_) => break,
                Ok(frame) => {
                    if sender.send(frame).is_err() {
                        break;
                    }
                }
            }
        }
    });
    incoming
}

fn exchange(mut backend: Fake, input: impl AsRef<[u8]>) -> (Vec<Value>, Fake) {
    let incoming = frames(input.as_ref().to_vec());
    let mut output = Vec::new();
    serve(&mut backend, incoming, &mut output).expect("serve");
    let text = String::from_utf8(output).expect("utf8 output");
    assert!(text.is_empty() || text.ends_with('\n'));
    let responses = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("response is JSON"))
        .collect();
    (responses, backend)
}

struct Lines(mpsc::Sender<Vec<u8>>, Vec<u8>);

impl Write for Lines {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.1.extend_from_slice(buf);
        while let Some(index) = self.1.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.1.drain(..=index).collect();
            let _ = self.0.send(line);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn live<B: Backend + Send + 'static>(
    mut backend: B,
) -> (
    mpsc::Sender<Frame>,
    Receiver<Vec<u8>>,
    std::thread::JoinHandle<io::Result<()>>,
) {
    let (input, incoming) = mpsc::channel();
    let (lines, output) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut writer = Lines(lines, Vec::new());
        serve(&mut backend, incoming, &mut writer)
    });
    (input, output, handle)
}

fn send(input: &mpsc::Sender<Frame>, text: &str) {
    for line in text.lines() {
        input
            .send(Frame::Line(line.as_bytes().to_vec()))
            .expect("frame delivered");
    }
}

fn response(output: &Receiver<Vec<u8>>, timeout: Duration) -> Value {
    let line = output.recv_timeout(timeout).expect("response line");
    serde_json::from_slice(&line).expect("response is JSON")
}

fn request(id: u64, method: &str, params: Value) -> String {
    format!(
        "{}\n",
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
    )
}

fn init() -> String {
    format!(
        "{}{}",
        request(
            1,
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}})
        ),
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n"
    )
}

#[test]
fn handshake_strict_states_and_ping() {
    let input = format!(
        "{}{}{}{}{}{}{}{}",
        request(1, "ping", json!({})),
        request(2, "tools/list", json!({})),
        request(3, "initialize", json!({"protocolVersion":"2025-06-18"})),
        request(4, "tools/list", json!({})),
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        request(5, "initialize", json!({})),
        request(6, "ping", json!({})),
        request(7, "unknown/method", json!({})),
    );
    let (responses, _) = exchange(Fake::new(&["get_context"]), input);
    assert_eq!(responses.len(), 7);

    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["error"]["code"], -32002);
    assert_eq!(responses[1]["id"], 2);
    assert_eq!(responses[1]["error"]["code"], -32002);

    let init = &responses[2]["result"];
    assert_eq!(responses[2]["id"], 3);
    assert_eq!(init["protocolVersion"], "2025-06-18");
    assert_eq!(init["capabilities"]["tools"]["listChanged"], false);
    assert_eq!(init["serverInfo"]["name"], "tyller");

    assert_eq!(responses[3]["id"], 4);
    assert_eq!(responses[3]["error"]["code"], -32002);
    assert_eq!(responses[4]["id"], 5);
    assert_eq!(responses[4]["error"]["code"], -32600);
    assert_eq!(responses[5]["id"], 6);
    assert_eq!(responses[5]["result"], json!({}));
    assert_eq!(responses[6]["id"], 7);
    assert_eq!(responses[6]["error"]["code"], -32601);
}

#[test]
fn preview_guidance_is_in_the_handshake_and_tool_description() {
    let input = format!("{}{}", init(), request(2, "tools/list", json!({})));
    let (responses, _) = exchange(Fake::new(&["show_preview"]), input);
    let instructions = responses[0]["result"]["instructions"].as_str().unwrap();
    for phrase in [
        "mind map",
        "<name>.mm.md",
        "Markdown outline",
        "one # title",
        "nested headings or lists",
        "500 nodes",
        "100,000 characters",
        "Mermaid diagram",
        "<name>.mmd",
        "call show_preview",
    ] {
        assert!(instructions.contains(phrase), "missing {phrase}");
    }
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let preview = tools
        .iter()
        .find(|tool| tool["name"] == "show_preview")
        .unwrap();
    assert_eq!(preview["description"], instructions);
}

#[test]
fn valid_handshake_lists_only_advertised_tools_and_calls_them() {
    let input = format!(
        "{}{}{}",
        init(),
        request(2, "tools/list", json!({})),
        request(
            3,
            "tools/call",
            json!({"name":"open_file","arguments":{"path":"src/lib.rs","line":3}})
        )
    );
    let (responses, _) = exchange(Fake::new(&["open_file", "get_context"]), input);
    assert_eq!(responses.len(), 3);
    let tools = responses[1]["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, vec!["get_context", "open_file"]);
    assert_eq!(tools[1]["inputSchema"]["required"], json!(["path"]));

    let call = &responses[2]["result"];
    assert_eq!(call["isError"], false);
    assert_eq!(call["content"][0]["type"], "text");
    assert_eq!(call["content"][0]["text"], "{\"op\":\"open_file\"}");
}

#[test]
fn call_normalizes_args_resolves_relative_paths_and_records_backend_input() {
    let input = format!(
        "{}{}{}",
        init(),
        request(
            2,
            "tools/call",
            json!({"name":"open_file","arguments":{"path":"src/lib.rs","line":9}})
        ),
        request(3, "tools/call", json!({"name":"get_context"}))
    );
    let (responses, backend) = exchange(Fake::new(&["open_file", "get_context"]), input);
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[1]["id"], 2);
    assert_eq!(responses[1]["result"]["isError"], false);
    assert_eq!(responses[2]["id"], 3);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(backend.calls.len(), 2);
    let (op, args) = &backend.calls[0];
    assert_eq!(op.as_str(), "open_file");
    let path = args["path"].as_str().expect("path");
    assert!(Path::new(path).is_absolute());
    assert!(Path::new(path).ends_with("src/lib.rs"));
    assert_eq!(args["line"], 9);
    assert_eq!(args["focus"], false);
    assert!(args.get("column").is_none());
    assert_eq!(backend.calls[1], ("get_context".to_string(), json!({})));
}

#[test]
fn rejects_private_unknown_and_invalid_tool_calls() {
    let mut backend = Fake::new(&["get_context"]);
    let cases = [
        (
            json!({"name":"run_command","arguments":{}}),
            -32602,
            "unsupported: run_command",
        ),
        (
            json!({"name":"open_file","arguments":{"path":"a"}}),
            -32602,
            "unsupported: open_file",
        ),
        (
            json!({"name":"get_context","arguments":{"token":"secret"}}),
            -32602,
            "invalid_params: unexpected field: token",
        ),
        (
            json!({"name":"get_context","arguments":[]}),
            -32602,
            "invalid_params: arguments must be an object",
        ),
        (
            json!({"arguments":{}}),
            -32602,
            "invalid_params: name must be a string",
        ),
    ];
    for (params, code, message) in cases {
        let line = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params": params});
        let response = backend
            .handle(State::Ready, &line.to_string())
            .expect("response");
        assert_eq!(response["error"]["code"], code, "{params}");
        assert_eq!(response["error"]["message"], message, "{params}");
    }
    assert!(backend.calls.is_empty());
}

#[test]
fn operation_failure_is_an_is_error_tool_result() {
    let mut backend = Fake::new(&["get_context"]);
    backend.error = Some(Error {
        code: "unauthorized".to_string(),
        message: "invalid credential".to_string(),
    });
    let line =
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_context"}});
    let response = backend
        .handle(State::Ready, &line.to_string())
        .expect("response");
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(
        response["result"]["content"][0]["text"],
        "unauthorized: invalid credential"
    );
}

#[test]
fn a_stale_task_update_shows_the_current_task_from_the_host_error_text() {
    let mut backend = Fake::new(&["task_update"]);
    let message = "task 3 is at revision 6, status in_progress";
    backend.error = Some(Error {
        code: "stale_context".to_string(),
        message: message.to_string(),
    });
    let line = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "task_update",
            "arguments": {"task": 3, "revision": 5, "status": "waiting"}
        }
    });
    let response = backend
        .handle(State::Ready, &line.to_string())
        .expect("response");
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(
        response["result"]["content"][0]["text"],
        format!("stale_context: {message}"),
        "the host's current task text reaches the agent unchanged"
    );
}

#[test]
fn lines_are_bounded_at_65536_bytes_including_newline_and_eof_exits() {
    let classify = |input: Vec<u8>| match read_frame(&mut Cursor::new(input)).expect("frame") {
        Frame::Eof => "eof",
        Frame::Oversized => "too_large",
        Frame::Line(line) => {
            assert!(!line.contains(&b'\n'));
            "line"
        }
    };
    assert_eq!(classify(Vec::new()), "eof");
    assert_eq!(classify(vec![b'x'; MAX_LINE - 1]), "line");
    assert_eq!(classify(vec![b'x'; MAX_LINE]), "line");
    let mut full = vec![b'x'; MAX_LINE - 1];
    full.push(b'\n');
    assert_eq!(classify(full), "line");
    let mut over = vec![b'x'; MAX_LINE];
    over.push(b'\n');
    assert_eq!(classify(over), "too_large");

    let input = format!(
        "{}{}\n{}",
        init(),
        "x".repeat(MAX_LINE),
        request(9, "tools/call", json!({"name":"get_context"}))
    );
    let (responses, backend) = exchange(Fake::new(&["get_context"]), input);
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[1]["error"]["code"], -32600);
    assert_eq!(responses[1]["error"]["message"], "line exceeds 65536 bytes");
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(backend.calls.len(), 1);

    // A request padded to exactly 65536 bytes including LF is accepted.
    let base = request(1, "ping", json!({}));
    let padded = format!("{}{}", " ".repeat(MAX_LINE - base.len()), base);
    assert_eq!(padded.len(), MAX_LINE);
    assert_eq!(padded.as_bytes().last(), Some(&b'\n'));
    let (responses, _) = exchange(Fake::new(&[]), init() + &padded);
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[1]["result"], json!({}));
}

#[test]
fn documents_cover_every_tool_and_the_fixture_matches_validation() {
    let guide = include_str!("../../../../../docs/control-api/v1/mcp.md");
    let calls: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../../docs/control-api/v1/fixtures/calls.json"
    ))
    .unwrap();
    for op in OPS.iter().chain(AGENT_OPS) {
        let row = format!("| `{op}` |");
        assert!(guide.contains(&row), "mcp.md has no row for {op}");
        assert!(calls.iter().any(|c| c["op"] == *op), "no fixture for {op}");
    }
    for call in calls {
        let got = validate(call["op"].as_str().unwrap(), call["args"].clone());
        match call["error"].as_str() {
            Some(code) => assert_eq!(got.unwrap_err().split(':').next(), Some(code), "{call}"),
            None => assert_eq!(got.unwrap(), call["normalized"], "{call}"),
        }
    }
}

#[test]
fn parse_and_invalid_request_errors_keep_stdout_protocol_only() {
    let input = b"not json\n[]\n{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"ping\"}\n";
    let (responses, _) = exchange(Fake::new(&[]), input);
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[0]["id"], Value::Null);
    assert_eq!(responses[1]["error"]["code"], -32600);
    assert_eq!(responses[2]["error"]["code"], -32600);

    // A final line without LF is still handled, and EOF exits cleanly.
    let last = "{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"ping\"}";
    let (responses, _) = exchange(Fake::new(&[]), last);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["id"], 8);
    assert_eq!(responses[0]["error"]["code"], -32002);
}

const COORDINATOR: [&str; 9] = [
    "agent_list",
    "agent_status",
    "agent_spawn",
    "agent_stop",
    "task_report",
    "task_complete",
    "list_terminals",
    "get_context",
    "get_diagnostics",
];

#[test]
fn tools_are_listed_with_honest_annotations_and_wait_only_for_coordinators() {
    let input = format!("{}{}", init(), request(2, "tools/list", json!({})));
    let (responses, _) = exchange(Fake::new(&COORDINATOR), &input);
    let tools = responses[1]["result"]["tools"].as_array().expect("tools");
    let find = |name: &str| {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} was not listed"))
    };
    let wait = find("agent_wait");
    assert_eq!(wait["annotations"], json!({"readOnlyHint": true}));
    assert_eq!(wait["inputSchema"]["properties"]["seconds"]["maximum"], 50);
    assert_eq!(wait["inputSchema"]["properties"]["seconds"]["minimum"], 1);
    assert_eq!(
        find("agent_list")["annotations"],
        json!({"readOnlyHint": true})
    );
    assert_eq!(
        find("agent_status")["annotations"],
        json!({"readOnlyHint": true})
    );
    assert_eq!(
        find("agent_stop")["annotations"],
        json!({"destructiveHint": true})
    );
    assert_eq!(
        find("task_report")["annotations"],
        json!({"destructiveHint": false, "openWorldHint": false})
    );
    for op in ["list_terminals", "get_context", "get_diagnostics"] {
        assert_eq!(
            find(op)["annotations"],
            json!({"readOnlyHint": true}),
            "{op}"
        );
        assert!(find(op).get("annotations").is_some(), "{op}");
    }
    let description = find("list_terminals")["description"].as_str().unwrap();
    assert!(description.contains("agent_list"), "{description}");
    assert!(description.contains("open terminal tabs"), "{description}");

    let worker = [
        "list_terminals",
        "get_context",
        "get_diagnostics",
        "agent_list",
        "task_report",
        "task_inbox",
    ];
    let (responses, mut backend) = exchange(Fake::new(&worker), &input);
    let tools = responses[1]["result"]["tools"].as_array().expect("tools");
    assert!(
        tools.iter().all(|tool| tool["name"] != "agent_wait"),
        "a worker must not see agent_wait"
    );
    let line = json!({
        "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": {"name": "agent_wait", "arguments": {}}
    });
    let refused = backend
        .handle(State::Ready, &line.to_string())
        .expect("response");
    assert_eq!(refused["error"]["code"], -32602);
    assert_eq!(refused["error"]["message"], "unsupported: agent_wait");
}

#[test]
fn agent_wait_validates_its_arguments_and_accepts_no_other_fields() {
    let mut backend = Fake::new(&COORDINATOR);
    for (args, message) in [
        (
            json!({"seconds": 0}),
            "invalid_params: seconds must be from 1 to 50",
        ),
        (
            json!({"seconds": 51}),
            "invalid_params: seconds must be from 1 to 50",
        ),
        (
            json!({"seconds": "5"}),
            "invalid_params: seconds must be from 1 to 50",
        ),
        (
            json!({"since": 1}),
            "invalid_params: since must be a string",
        ),
        (
            json!({"token": "x"}),
            "invalid_params: unexpected field: token",
        ),
    ] {
        let line = json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": {"name": "agent_wait", "arguments": args}
        });
        let response = backend
            .handle(State::Ready, &line.to_string())
            .expect("response");
        assert_eq!(response["error"]["code"], -32602, "{args}");
        assert_eq!(response["error"]["message"], message, "{args}");
    }
    assert!(backend.calls.is_empty());
}

struct Counting {
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    agents: Value,
}

impl Backend for Counting {
    fn operations(&mut self) -> Result<Vec<String>, Error> {
        Ok(COORDINATOR.iter().map(|op| op.to_string()).collect())
    }

    fn call(&mut self, op: &str, _args: Value) -> Result<Value, Error> {
        assert_eq!(op, "agent_list");
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.agents.clone())
    }
}

#[test]
fn agent_wait_polls_until_the_time_ends_or_the_status_changes() {
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let backend = Counting {
        calls: calls.clone(),
        agents: json!([]),
    };
    let (input, output, handle) = live(backend);
    send(&input, &init());
    assert_eq!(response(&output, Duration::from_secs(5))["id"], 1);

    let started = Instant::now();
    send(
        &input,
        &request(
            2,
            "tools/call",
            json!({"name": "agent_wait", "arguments": {"since": "[]", "seconds": 1}}),
        ),
    );
    let reply = response(&output, Duration::from_secs(5));
    assert_eq!(reply["id"], 2);
    assert_eq!(reply["result"]["isError"], false);
    let result: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["changed"], false);
    assert_eq!(result["cursor"], "[]");
    assert_eq!(
        result.as_object().unwrap().keys().collect::<Vec<_>>(),
        vec!["changed", "cursor"],
        "nothing changed, so no agents or tasks are sent"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(5),
        "{elapsed:?}"
    );

    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");
}

#[test]
fn agent_wait_ends_at_once_on_cancel_without_an_answer() {
    let (input, output, handle) = live(Fake::new(&COORDINATOR));
    send(&input, &init());
    assert_eq!(response(&output, Duration::from_secs(5))["id"], 1);

    let started = Instant::now();
    send(
        &input,
        &request(
            2,
            "tools/call",
            json!({"name": "agent_wait", "arguments": {"seconds": 50}}),
        ),
    );
    std::thread::sleep(Duration::from_millis(150));
    send(
        &input,
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":2}}\n",
    );
    send(&input, &request(3, "ping", json!({})));
    let reply = response(&output, Duration::from_secs(3));
    assert_eq!(reply["id"], 3, "the cancelled wait is not answered");
    assert_eq!(reply["result"], json!({}));
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");

    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");
    assert!(
        output.try_recv().is_err(),
        "no response was sent for the cancelled wait"
    );
}

struct TaskBackend {
    calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    tasks: Value,
    unsupported_tasks: bool,
}

impl Backend for TaskBackend {
    fn operations(&mut self) -> Result<Vec<String>, Error> {
        Ok(["agent_list", "agent_spawn", "task_list"]
            .iter()
            .map(|op| op.to_string())
            .collect())
    }

    fn call(&mut self, op: &str, _args: Value) -> Result<Value, Error> {
        self.calls.lock().unwrap().push(op.to_string());
        match op {
            "agent_list" => Ok(json!([])),
            "task_list" if self.unsupported_tasks => Err(Error {
                code: "unsupported".to_string(),
                message: "task_list is not available".to_string(),
            }),
            "task_list" => Ok(json!({"tasks": self.tasks})),
            _ => panic!("unexpected call: {op}"),
        }
    }
}

#[test]
fn agent_wait_reads_tasks_once_per_round_and_unsupported_counts_as_none() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let backend = TaskBackend {
        calls: calls.clone(),
        tasks: json!([]),
        unsupported_tasks: true,
    };
    let (input, output, handle) = live(backend);
    send(&input, &init());
    assert_eq!(response(&output, Duration::from_secs(5))["id"], 1);
    send(
        &input,
        &request(
            2,
            "tools/call",
            json!({"name": "agent_wait", "arguments": {"since": "[]", "seconds": 1}}),
        ),
    );
    let reply = response(&output, Duration::from_secs(5));
    assert_eq!(reply["result"]["isError"], false);
    let result: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["changed"], false);
    assert!(result.get("tasks").is_none());
    assert!(result.get("agents").is_none());
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["agent_list", "task_list", "agent_list"],
        "task_list is not retried after unsupported"
    );
    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");
}

#[test]
fn answers_carry_next_while_work_is_left() {
    struct Host(Value);
    impl Backend for Host {
        fn operations(&mut self) -> Result<Vec<String>, Error> {
            Ok(["agent_list", "agent_spawn", "task_list", "task_complete"]
                .map(String::from)
                .to_vec())
        }
        fn call(&mut self, op: &str, _args: Value) -> Result<Value, Error> {
            Ok(match op {
                "agent_spawn" => json!({"proposalId": "p", "status": "pending_review"}),
                "task_complete" => json!({"status": "complete"}),
                "agent_list" => json!([]),
                _ => json!({"tasks": self.0}),
            })
        }
    }
    let ask = |tasks: Value, name: &str, args: Value| {
        let (input, output, handle) = live(Host(tasks));
        send(&input, &init());
        response(&output, Duration::from_secs(5));
        send(
            &input,
            &request(2, "tools/call", json!({"name": name, "arguments": args})),
        );
        let reply = response(&output, Duration::from_secs(5));
        drop(input);
        handle.join().unwrap().expect("serve exits cleanly");
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        serde_json::from_str::<Value>(&text).unwrap()["next"].clone()
    };
    let proposed = json!([{"id": 1, "status": "needs_you", "stored": "planned", "proposed": true, "runs": []}]);
    let spawn = json!({"name": "a", "provider": "claude", "brief": "b", "requestId": "q"});
    let wait = json!({"since": "[]", "seconds": 1});
    let complete = json!({"name": "a", "revision": 1});
    for (name, args) in [
        ("agent_spawn", spawn),
        ("agent_wait", wait.clone()),
        ("task_complete", complete.clone()),
    ] {
        let next = ask(proposed.clone(), name, args);
        assert!(
            next.as_str()
                .is_some_and(|next| next.contains("agent_wait")),
            "{name}: {next}"
        );
    }
    for (name, args) in [("agent_wait", wait), ("task_complete", complete)] {
        assert_eq!(ask(json!([]), name, args), Value::Null, "{name}");
    }
}

#[test]
fn agent_wait_reports_tasks_and_wakes_on_a_persons_change() {
    let first = json!([{"id": 3, "status": "in_progress", "revision": 2, "personRevision": 0}]);
    let initial = TaskBackend {
        calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        tasks: first.clone(),
        unsupported_tasks: false,
    };
    let (input, output, handle) = live(initial);
    send(&input, &init());
    assert_eq!(response(&output, Duration::from_secs(5))["id"], 1);
    send(
        &input,
        &request(
            2,
            "tools/call",
            json!({"name": "agent_wait", "arguments": {"seconds": 1}}),
        ),
    );
    let reply = response(&output, Duration::from_secs(5));
    let result: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["changed"], false);
    assert_eq!(
        result["tasks"], first,
        "a first wait without a cursor always lists current tasks"
    );
    let cursor = result["cursor"].as_str().unwrap().to_string();
    assert_eq!(
        cursor, "[]",
        "a task a person never touched stays out of the cursor"
    );
    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");

    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let changed = TaskBackend {
        calls: calls.clone(),
        tasks: json!([{"id": 3, "status": "canceled", "revision": 4, "personRevision": 1}]),
        unsupported_tasks: false,
    };
    let (input, output, handle) = live(changed);
    send(&input, &init());
    assert_eq!(response(&output, Duration::from_secs(5))["id"], 1);
    send(
        &input,
        &request(
            2,
            "tools/call",
            json!({"name": "agent_wait", "arguments": {"since": cursor, "seconds": 1}}),
        ),
    );
    let reply = response(&output, Duration::from_secs(5));
    let result: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["changed"], true);
    assert_eq!(result["tasks"][0]["personRevision"], 1);
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["agent_list", "task_list"],
        "one agent_list and one task_list per round"
    );
    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");
}

#[test]
fn task_tools_are_listed_only_when_the_host_offers_them() {
    let input = format!("{}{}", init(), request(2, "tools/list", json!({})));
    let ops = [
        "agent_list",
        "agent_spawn",
        "task_create",
        "task_update",
        "task_list",
    ];
    let (responses, _) = exchange(Fake::new(&ops), &input);
    let tools = responses[1]["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "agent_list",
            "agent_spawn",
            "task_create",
            "task_update",
            "task_list",
            "agent_wait"
        ]
    );
    let find = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
    assert_eq!(
        find("task_list")["annotations"],
        json!({"readOnlyHint": true})
    );
    assert_eq!(
        find("task_update")["annotations"],
        json!({"destructiveHint": false, "openWorldHint": false})
    );
    let status = &find("task_update")["inputSchema"]["properties"]["status"];
    assert_eq!(status["enum"].as_array().unwrap().len(), 6);
    assert!(status["description"]
        .as_str()
        .unwrap()
        .contains("needs_you"));

    let (responses, _) = exchange(Fake::new(&["agent_list", "agent_spawn"]), &input);
    let tools = responses[1]["result"]["tools"].as_array().expect("tools");
    assert!(tools
        .iter()
        .all(|tool| !matches!(tool["name"].as_str(), Some("task_update" | "task_list"))));
}

#[test]
fn agent_wait_ends_at_once_when_the_client_closes_the_pipe() {
    let (input, output, handle) = live(Fake::new(&COORDINATOR));
    send(&input, &init());
    assert_eq!(response(&output, Duration::from_secs(5))["id"], 1);

    let started = Instant::now();
    send(
        &input,
        &request(
            2,
            "tools/call",
            json!({"name": "agent_wait", "arguments": {"seconds": 50}}),
        ),
    );
    std::thread::sleep(Duration::from_millis(150));
    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(output.try_recv().is_err(), "a closed pipe gets no answer");
}

#[test]
fn memory_only_bridge_exposes_no_agent_or_file_capabilities() {
    let mut backend = Fake::new(MEMORY);
    let list = request(1, "tools/list", json!({}));
    let response = backend.handle(State::Ready, &list).unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), MEMORY.len());
    for tool in tools {
        assert!(MEMORY.contains(&tool["name"].as_str().unwrap()));
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    let save = request(
        2,
        "tools/call",
        json!({"name":"memory_remember","arguments":{"fact":"Owner prefers summaries"}}),
    );
    backend.handle(State::Ready, &save).unwrap();
    assert_eq!(backend.calls.len(), 1);
    let mut worker = Fake::new(&["task_list"]);
    assert!(worker.handle(State::Ready, &save).unwrap()["error"].is_object());
    assert!(worker.calls.is_empty());
}

#[test]
fn a_long_task_list_starts_with_its_first_page() {
    struct Long;
    impl Backend for Long {
        fn operations(&mut self) -> Result<Vec<String>, Error> {
            Ok(vec!["task_list".into()])
        }
        fn call(&mut self, _op: &str, args: Value) -> Result<Value, Error> {
            if args["after"].is_null() {
                return Err(Error {
                    code: "list_too_large".into(),
                    message: String::new(),
                });
            }
            Ok(json!({"tasks": [{"id": 1}], "nextAfter": 1}))
        }
    }
    let (input, output, handle) = live(Long);
    send(&input, &init());
    response(&output, Duration::from_secs(5));
    let call = json!({"name": "task_list", "arguments": {}});
    send(&input, &request(2, "tools/call", call));
    let reply = response(&output, Duration::from_secs(5));
    drop(input);
    handle.join().unwrap().expect("serve exits cleanly");
    assert_eq!(reply["result"]["isError"], false);
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap()["nextAfter"], 1);
}

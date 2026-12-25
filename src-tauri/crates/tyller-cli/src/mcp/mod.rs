use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
mod agents;
use tyller_control_protocol::public::{agents::AGENT_OPS, validate, OPS};
use tyller_sdk::{Client, Error};

use crate::next;

const MAX_LINE: usize = 65536;
const PROTOCOL_VERSION: &str = "2025-06-18";
const MAX_WAIT_SECONDS: u64 = 50;

pub(super) fn run() -> io::Result<()> {
    let (sender, receiver) = mpsc::channel();
    let _reader = std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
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
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    serve(&mut Live::default(), receiver, &mut writer)
}

trait Backend {
    fn operations(&mut self) -> Result<Vec<String>, Error>;
    fn call(&mut self, op: &str, args: Value) -> Result<Value, Error>;
}

#[derive(Default)]
struct Live(Option<Client>);

impl Live {
    fn client(&mut self) -> Result<&mut Client, Error> {
        if self.0.is_none() {
            self.0 = Some(Client::connect()?);
        }
        Ok(self.0.as_mut().expect("client was just connected"))
    }
}

impl<B: Backend + ?Sized> Backend for &mut B {
    fn operations(&mut self) -> Result<Vec<String>, Error> {
        (**self).operations()
    }

    fn call(&mut self, op: &str, args: Value) -> Result<Value, Error> {
        (**self).call(op, args)
    }
}

impl Backend for Live {
    fn operations(&mut self) -> Result<Vec<String>, Error> {
        // An MCP process can outlive a takeover or an OFF/ON transition.
        self.0 = Some(Client::connect()?);
        Ok(self.client()?.operations().to_vec())
    }

    fn call(&mut self, op: &str, args: Value) -> Result<Value, Error> {
        self.client()?.call(op, args)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    New,
    Initializing,
    Ready,
}

struct Server<B> {
    backend: B,
    state: State,
    incoming: Receiver<Frame>,
    deferred: VecDeque<Frame>,
    closed: bool,
}

fn serve<B: Backend>(
    backend: &mut B,
    incoming: Receiver<Frame>,
    writer: &mut impl Write,
) -> io::Result<()> {
    let mut server = Server {
        backend,
        state: State::New,
        incoming,
        deferred: VecDeque::new(),
        closed: false,
    };
    loop {
        let frame = match server.deferred.pop_front() {
            Some(frame) => frame,
            None => match server.incoming.recv() {
                Ok(frame) => frame,
                Err(_) => return Ok(()),
            },
        };
        let line = match frame {
            Frame::Eof => return Ok(()),
            Frame::Oversized => {
                write_message(
                    writer,
                    &error_response(&Value::Null, -32600, "line exceeds 65536 bytes"),
                )?;
                continue;
            }
            Frame::Line(line) => line,
        };
        if let Some(response) = handle_line(&mut server, &line) {
            write_message(writer, &response)?;
        }
        if std::mem::take(&mut server.closed) {
            return Ok(());
        }
    }
}

fn write_message(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(message).map_err(io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_LINE {
        let error = json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32603,"message":"response too large"}});
        bytes = serde_json::to_vec(&error).map_err(io::Error::other)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_LINE {
            return Err(io::Error::other("response too large"));
        }
    }
    writer.write_all(&bytes)?;
    writer.flush()
}

enum Frame {
    Eof,
    Oversized,
    Line(Vec<u8>),
}

fn read_frame(reader: &mut impl BufRead) -> io::Result<Frame> {
    let mut line = Vec::new();
    let mut saw_bytes = false;
    let mut oversized = false;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            if !saw_bytes {
                return Ok(Frame::Eof);
            }
            return Ok(if oversized {
                Frame::Oversized
            } else {
                Frame::Line(line)
            });
        }
        saw_bytes = true;
        let (take, newline) = match buf.iter().position(|&byte| byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (buf.len(), false),
        };
        if !oversized {
            if take > MAX_LINE - line.len() {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&buf[..take]);
            }
        }
        reader.consume(take);
        if newline {
            if oversized {
                return Ok(Frame::Oversized);
            }
            line.pop();
            return Ok(Frame::Line(line));
        }
    }
}

fn handle_line<B: Backend>(server: &mut Server<B>, line: &[u8]) -> Option<Value> {
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return Some(error_response(&Value::Null, -32700, "Parse error"));
    };
    let Some(object) = message.as_object() else {
        return Some(error_response(&Value::Null, -32600, "Invalid Request"));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(error_response(&Value::Null, -32600, "Invalid Request"));
    }
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return id.map(|id| error_response(&id, -32600, "Invalid Request"));
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    let Some(id) = id else {
        if method == "notifications/initialized" && server.state == State::Initializing {
            server.state = State::Ready;
        }
        return None;
    };
    Some(match request(server, method, params, &id) {
        Ok(Some(result)) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Ok(None) => return None,
        Err((code, message)) => error_response(&id, code, message),
    })
}

fn request<B: Backend>(
    server: &mut Server<B>,
    method: &str,
    params: Value,
    id: &Value,
) -> Result<Option<Value>, (i64, String)> {
    match method {
        "initialize" => {
            if server.state != State::New {
                return Err((-32600, "already initialized".to_string()));
            }
            if !params.is_object() {
                return Err((-32602, "initialize requires an object".to_string()));
            }
            server.state = State::Initializing;
            Ok(Some(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "tyller", "version": env!("CARGO_PKG_VERSION") },
            })))
        }
        _ if server.state != State::Ready => Err((-32002, "Server not initialized".to_string())),
        "ping" => Ok(Some(json!({}))),
        "tools/list" => {
            let ops = server
                .backend
                .operations()
                .map_err(|error| (-32603, format!("{}: {}", error.code, error.message)))?;
            let mut tools: Vec<Value> = OPS
                .iter()
                .filter(|op| offered(&ops, op))
                .map(|op| {
                    let mut tool = json!({
                        "name": op,
                        "description": description(op),
                        "inputSchema": schema(op),
                    });
                    if let Some(annotations) = annotations(op) {
                        tool["annotations"] = annotations;
                    }
                    tool
                })
                .collect();
            tools.extend(
                AGENT_OPS
                    .iter()
                    .filter(|op| offered(&ops, op))
                    .filter_map(|op| agents::tool(op)),
            );
            if coordinates(&ops) {
                tools.push(agents::wait_tool());
            }
            Ok(Some(json!({ "tools": tools })))
        }
        "tools/call" => tools_call(server, params, id),
        _ => Err((-32601, format!("Method not found: {method}"))),
    }
}

fn offered(ops: &[String], op: &str) -> bool {
    ops.iter().any(|candidate| candidate == op)
}

fn coordinates(ops: &[String]) -> bool {
    offered(ops, "agent_list") && offered(ops, "agent_spawn")
}

fn tools_call<B: Backend>(
    server: &mut Server<B>,
    params: Value,
    id: &Value,
) -> Result<Option<Value>, (i64, String)> {
    let Some(object) = params.as_object() else {
        return Err((
            -32602,
            "invalid_params: params must be an object".to_string(),
        ));
    };
    let Some(name) = object.get("name").and_then(Value::as_str) else {
        return Err((-32602, "invalid_params: name must be a string".to_string()));
    };
    let args = match object.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => {
            return Err((
                -32602,
                "invalid_params: arguments must be an object".to_string(),
            ))
        }
    };
    if name == "agent_wait" {
        return agent_wait_call(server, args, id);
    }
    if !OPS.contains(&name) && !AGENT_OPS.contains(&name) {
        return Err((-32602, format!("unsupported: {name}")));
    }
    let ops = server
        .backend
        .operations()
        .map_err(|error| (-32603, format!("{}: {}", error.code, error.message)))?;
    if !ops.iter().any(|available| available.as_str() == name) {
        return Err((-32602, format!("unsupported: {name}")));
    }
    let mut args = validate(name, args).map_err(|error| (-32602, error))?;
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        if Path::new(path).is_relative() {
            let absolute = std::path::absolute(path).map_err(|error| {
                (
                    -32602,
                    format!("invalid_params: cannot resolve path: {error}"),
                )
            })?;
            let Some(text) = absolute.to_str() else {
                return Err((
                    -32602,
                    "invalid_params: path is not valid UTF-8".to_string(),
                ));
            };
            args["path"] = json!(text);
        }
    }
    Ok(Some(match server.backend.call(name, args) {
        Ok(mut result) => {
            let next = next::after_call(name, &result, || {
                let mut tasks_offered = offered(&ops, "task_list");
                crate::wait_state(&mut tasks_offered, |op| server.backend.call(op, json!({}))).ok()
            });
            next::add(next::Way::Tools, &mut result, next);
            json!({
                "content": [{ "type": "text", "text": result.to_string() }],
                "isError": false,
            })
        }
        Err(error) => json!({
            "content": [{ "type": "text", "text": format!("{}: {}", error.code, error.message) }],
            "isError": true,
        }),
    }))
}

fn agent_wait_call<B: Backend>(
    server: &mut Server<B>,
    args: Value,
    id: &Value,
) -> Result<Option<Value>, (i64, String)> {
    let ops = server
        .backend
        .operations()
        .map_err(|error| (-32603, format!("{}: {}", error.code, error.message)))?;
    if !coordinates(&ops) {
        return Err((-32602, "unsupported: agent_wait".to_string()));
    }
    let params = wait_params(args).map_err(|message| (-32602, message))?;
    let mut tasks_offered = offered(&ops, "task_list");
    let Server {
        backend,
        incoming,
        deferred,
        closed,
        ..
    } = server;
    let outcome = crate::wait_loop(
        &params,
        || crate::wait_state(&mut tasks_offered, |op| backend.call(op, json!({}))),
        |millis| {
            let stop = wait_for(incoming, deferred, millis, id);
            if stop == Some(crate::WaitStop::Closed) {
                *closed = true;
            }
            stop
        },
    );
    match outcome {
        Ok(crate::WaitOutcome::Done(mut result, state)) => {
            next::add(next::Way::Tools, &mut result, next::after_wait(&state));
            Ok(Some(json!({
                "content": [{ "type": "text", "text": result.to_string() }],
                "isError": false,
            })))
        }
        Ok(crate::WaitOutcome::Stopped(_)) => Ok(None),
        Err(error) => Ok(Some(json!({
            "content": [{ "type": "text", "text": format!("{}: {}", error.code, error.message) }],
            "isError": true,
        }))),
    }
}

fn wait_params(args: Value) -> Result<Value, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "invalid_params: args must be an object".to_string())?;
    if let Some(extra) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "since" | "seconds"))
    {
        return Err(format!("invalid_params: unexpected field: {extra}"));
    }
    let mut params = Map::new();
    if let Some(since) = object.get("since") {
        let since = since
            .as_str()
            .ok_or_else(|| "invalid_params: since must be a string".to_string())?;
        params.insert("since".to_string(), Value::String(since.to_string()));
    }
    let seconds = match object.get("seconds") {
        None => MAX_WAIT_SECONDS,
        Some(value) => value
            .as_u64()
            .filter(|seconds| (1..=MAX_WAIT_SECONDS).contains(seconds))
            .ok_or_else(|| {
                format!("invalid_params: seconds must be from 1 to {MAX_WAIT_SECONDS}")
            })?,
    };
    params.insert("seconds".to_string(), Value::from(seconds));
    Ok(Value::Object(params))
}

fn wait_for(
    incoming: &Receiver<Frame>,
    deferred: &mut VecDeque<Frame>,
    millis: u64,
    id: &Value,
) -> Option<crate::WaitStop> {
    let deadline = Instant::now() + Duration::from_millis(millis);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match incoming.recv_timeout(remaining) {
            Ok(Frame::Eof) => return Some(crate::WaitStop::Closed),
            Ok(Frame::Oversized) => deferred.push_back(Frame::Oversized),
            Ok(Frame::Line(line)) => {
                if cancelled(&line, id) {
                    return Some(crate::WaitStop::Cancelled);
                }
                deferred.push_back(Frame::Line(line));
            }
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => return Some(crate::WaitStop::Closed),
        }
    }
}

fn cancelled(line: &[u8], id: &Value) -> bool {
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return false;
    };
    message.get("method").and_then(Value::as_str) == Some("notifications/cancelled")
        && message
            .get("params")
            .and_then(|params| params.get("requestId"))
            == Some(id)
}

fn error_response(id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
}

fn annotations(op: &str) -> Option<Value> {
    match op {
        "get_context" | "list_terminals" | "get_diagnostics" => {
            Some(json!({ "readOnlyHint": true }))
        }
        _ => None,
    }
}

fn description(op: &str) -> &'static str {
    match op {
        "get_context" => "Inspect the active Tyller tab and workspace context.",
        "get_selection" => "Ask the user to share the active editor selection once.",
        "list_terminals" => "List the open terminal tabs of this Space, including agents a person opened, with the agent, whether it runs or is quiet, and the time of the last output, without screen contents. Quiet does not mean done. agent_list lists only the workers that Tyller manages.",
        "notify" => "Show a brief status in the current workspace.",
        "manage_layout" => "Split existing tabs, resize, focus or restore the terminal layout without closing sessions.",
        "show_diff" => "Show a working-tree or staged Git diff without editing the repository.",
        "open_file" => "Open a file in the Tyller editor.",
        "show_preview" => "Show a file preview in the Tyller editor.",
        "get_diagnostics" => "Read editor diagnostics for a file, optionally paginated.",
        _ => "",
    }
}

fn schema(op: &str) -> Value {
    match op {
        "notify" => json!({"type":"object","properties":{"message":{"type":"string","maxLength":256}},"required":["message"],"additionalProperties":false}),
        "manage_layout"=>json!({"type":"object","properties":{"action":{"enum":["focus","split","resize","restore"]},"tabId":{"type":"integer","minimum":1},"percent":{"type":"integer","minimum":20,"maximum":80}},"required":["action"],"additionalProperties":false}),
        "get_context" | "get_selection" | "list_terminals" => json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false,
        }),
        "show_diff" => json!({"type":"object","properties":{"path":{"type":"string"},"staged":{"type":"boolean"},"focus":{"type":"boolean"}},"additionalProperties":false,"required":["path"]}),
        "open_file" => json!({
            "type": "object",
            "properties": {
                "path": { "type": "string" },
                "line": { "type": "integer", "minimum": 1 },
                "column": { "type": "integer", "minimum": 1 },
                "focus": { "type": "boolean" },
            },
            "required": ["path"],
            "additionalProperties": false,
        }),
        "show_preview" => json!({
            "type": "object",
            "properties": {
                "path": { "type": "string" },
                "mode": { "type": "string", "enum": ["preview", "split"] },
                "beside": { "type": "boolean" },
                "focus": { "type": "boolean" },
            },
            "required": ["path"],
            "additionalProperties": false,
        }),
        "get_diagnostics" => json!({
            "type": "object",
            "properties": {
                "path": { "type": "string" },
                "offset": { "type": "integer", "minimum": 0 },
                "revision": { "type": "integer", "minimum": 0 },
            },
            "required": ["path"],
            "additionalProperties": false,
        }),
        _ => json!({ "type": "object" }),
    }
}

#[cfg(test)]
mod tests {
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
    ) -> (mpsc::Sender<Frame>, Receiver<Vec<u8>>, std::thread::JoinHandle<io::Result<()>>) {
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
        assert_eq!(find("agent_list")["annotations"], json!({"readOnlyHint": true}));
        assert_eq!(find("agent_status")["annotations"], json!({"readOnlyHint": true}));
        assert_eq!(find("agent_stop")["annotations"], json!({"destructiveHint": true}));
        assert_eq!(
            find("task_report")["annotations"],
            json!({"destructiveHint": false, "openWorldHint": false})
        );
        for op in ["list_terminals", "get_context", "get_diagnostics"] {
            assert_eq!(find(op)["annotations"], json!({"readOnlyHint": true}), "{op}");
            assert!(find(op).get("annotations").is_some(), "{op}");
        }
        let description = find("list_terminals")["description"].as_str().unwrap();
        assert!(description.contains("agent_list"), "{description}");
        assert!(description.contains("open terminal tabs"), "{description}");

        let worker = ["list_terminals", "get_context", "get_diagnostics", "agent_list", "task_report", "task_inbox"];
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
            (json!({"seconds": 0}), "invalid_params: seconds must be from 1 to 50"),
            (json!({"seconds": 51}), "invalid_params: seconds must be from 1 to 50"),
            (json!({"seconds": "5"}), "invalid_params: seconds must be from 1 to 50"),
            (json!({"since": 1}), "invalid_params: since must be a string"),
            (json!({"token": "x"}), "invalid_params: unexpected field: token"),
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
        assert!(elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(5), "{elapsed:?}");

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
        assert!(output.try_recv().is_err(), "no response was sent for the cancelled wait");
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
                Ok(["agent_list", "agent_spawn", "task_list", "task_complete"].map(String::from).to_vec())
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
            send(&input, &request(2, "tools/call", json!({"name": name, "arguments": args})));
            let reply = response(&output, Duration::from_secs(5));
            drop(input);
            handle.join().unwrap().expect("serve exits cleanly");
            let text = reply["result"]["content"][0]["text"].as_str().unwrap().to_string();
            serde_json::from_str::<Value>(&text).unwrap()["next"].clone()
        };
        let proposed = json!([{"id": 1, "status": "needs_you", "stored": "planned", "proposed": true, "runs": []}]);
        let spawn = json!({"name": "a", "provider": "claude", "brief": "b", "requestId": "q"});
        let wait = json!({"since": "[]", "seconds": 1});
        let complete = json!({"name": "a", "revision": 1});
        for (name, args) in [("agent_spawn", spawn), ("agent_wait", wait.clone()), ("task_complete", complete.clone())] {
            let next = ask(proposed.clone(), name, args);
            assert!(next.as_str().is_some_and(|next| next.contains("agent_wait")), "{name}: {next}");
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
        assert_eq!(cursor, "[]", "a task a person never touched stays out of the cursor");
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
        let ops = ["agent_list", "agent_spawn", "task_create", "task_update", "task_list"];
        let (responses, _) = exchange(Fake::new(&ops), &input);
        let tools = responses[1]["result"]["tools"].as_array().expect("tools");
        let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec!["agent_list", "agent_spawn", "task_create", "task_update", "task_list", "agent_wait"]
        );
        let find = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(find("task_list")["annotations"], json!({"readOnlyHint": true}));
        assert_eq!(
            find("task_update")["annotations"],
            json!({"destructiveHint": false, "openWorldHint": false})
        );
        let status = &find("task_update")["inputSchema"]["properties"]["status"];
        assert_eq!(status["enum"].as_array().unwrap().len(), 6);
        assert!(status["description"].as_str().unwrap().contains("needs_you"));

        let (responses, _) = exchange(Fake::new(&["agent_list", "agent_spawn"]), &input);
        let tools = responses[1]["result"]["tools"].as_array().expect("tools");
        assert!(tools.iter().all(|tool| !matches!(
            tool["name"].as_str(),
            Some("task_update" | "task_list")
        )));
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
}

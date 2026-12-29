#[cfg(unix)]
mod bot;
mod tools;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
mod agents;
use crate::next;
use tools::{annotations, description, offered, schema};
use tyller_control_protocol::bot::{DIRECT, GUIDE, HISTORY, MEMORY, MINDMAP};
use tyller_control_protocol::public::{agents::AGENT_OPS, validate, OPS};
use tyller_sdk::{Client, Error};

const MAX_LINE: usize = 65536;
const PROTOCOL_VERSION: &str = "2025-06-18";
const MAX_WAIT_SECONDS: u64 = 50;

pub(super) fn run() -> io::Result<()> {
    if std::env::var_os(tyller_control_protocol::bot::MODE).is_some() {
        #[cfg(unix)]
        return run_backend(bot::Bridge::open()?);
        #[cfg(not(unix))]
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    run_backend(Live::default())
}

mod stdio;
use stdio::run_backend;

trait Backend {
    const BOT: bool = false;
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
    const BOT: bool = B::BOT;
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
                "instructions": if B::BOT { "Use only listed Tyller tools." } else { crate::PREVIEW_GUIDE },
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
                .chain([&MINDMAP])
                .chain(B::BOT.then_some([&HISTORY, &GUIDE]).into_iter().flatten())
                .chain(DIRECT)
                .chain(MEMORY)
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
                    .chain([&"ask_owner"])
                    .filter(|op| offered(&ops, op))
                    .filter_map(|op| agents::catalog_tool(op, B::BOT)),
            );
            if !B::BOT && coordinates(&ops) {
                tools.push(agents::wait_tool());
            }
            Ok(Some(json!({ "tools": tools })))
        }
        "tools/call" => tools_call(server, params, id),
        _ => Err((-32601, format!("Method not found: {method}"))),
    }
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
    let private = B::BOT && matches!(name, "ask_owner" | HISTORY | GUIDE);
    let direct = name == MINDMAP || DIRECT.contains(&name) || MEMORY.contains(&name);
    if !OPS.contains(&name) && !AGENT_OPS.contains(&name) && !private && !direct {
        return Err((-32602, format!("unsupported: {name}")));
    }
    let ops = server
        .backend
        .operations()
        .map_err(|error| (-32603, format!("{}: {}", error.code, error.message)))?;
    if !ops.iter().any(|available| available.as_str() == name) {
        return Err((-32602, format!("unsupported: {name}")));
    }
    let mut args = if B::BOT && matches!(name, "task_create" | "task_update" | "ask_owner") {
        tyller_control_protocol::bot::validate_task(name, args).map_err(|error| (-32602, error))?
    } else if direct || (B::BOT && matches!(name, HISTORY | GUIDE)) {
        args
    } else {
        validate(name, args).map_err(|error| (-32602, error))?
    };
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        if name != MINDMAP && !DIRECT.contains(&name) && Path::new(path).is_relative() {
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
    let mut answer = server.backend.call(name, args);
    if name == "task_list" && matches!(&answer, Err(e) if e.code == crate::wait::TOO_LARGE) {
        answer = server.backend.call(name, json!({ "after": 0 })); // nextAfter leads on
    }
    Ok(Some(match answer {
        Ok(mut result) => {
            if !B::BOT {
                let next = next::after_call(name, &result, || {
                    let mut tasks = offered(&ops, "task_list");
                    crate::wait_state(&mut tasks, |op, args| server.backend.call(op, args)).ok()
                });
                next::add(next::Way::Tools, &mut result, next);
            }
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
    if B::BOT || !coordinates(&ops) {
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
        || crate::wait_state(&mut tasks_offered, |op, args| backend.call(op, args)),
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

#[cfg(test)]
mod tests;

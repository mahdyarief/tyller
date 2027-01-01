use std::env;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tyller_control_protocol::{
    CallerContext, ControlRequest, ControlResponse, MAX_MESSAGE_BYTES, METHOD_CAPABILITIES,
    PROTOCOL_VERSION, SERVER_RESPONSE_ID,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(7);
const ENV_ADDR: &str = "TYLLER_CONTROL_ADDR";
const ENV_TOKEN: &str = "TYLLER_CONTROL_TOKEN";
const ENV_PANE: &str = "TYLLER_PANE_ID";
const METHOD_PUBLIC_CALL: &str = "public.call";
use tyller_control_protocol::public::{
    agents::{reaches_host, AGENT_OPS},
    OPS,
};
fn allowed(op: &str) -> bool {
    OPS.contains(&op) || AGENT_OPS.contains(&op)
}
static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: String,
    pub message: String,
}

impl Error {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy)]
struct Timeouts {
    connect: Duration,
    io: Duration,
}

const DEFAULT_TIMEOUTS: Timeouts = Timeouts {
    connect: CONNECT_TIMEOUT,
    io: IO_TIMEOUT,
};

struct Endpoint {
    address: String,
    token: String,
    pane_id: u32,
}

pub struct Client {
    address: String,
    token: String,
    pane_id: u32,
    operations: Vec<String>,
    timeouts: Timeouts,
}

impl Client {
    pub fn connect() -> Result<Self, Error> {
        let endpoint = endpoint_from_parts(
            env::var(ENV_ADDR).ok(),
            env::var(ENV_TOKEN).ok(),
            env::var(ENV_PANE).ok(),
        )?;
        Self::from_endpoint(endpoint, DEFAULT_TIMEOUTS)
    }

    fn from_endpoint(endpoint: Endpoint, timeouts: Timeouts) -> Result<Self, Error> {
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: request_id(),
            token: endpoint.token.clone(),
            method: METHOD_CAPABILITIES.to_string(),
            params: json!({}),
            caller: CallerContext {
                pane_id: Some(endpoint.pane_id),
            },
        };
        let response = exchange(&endpoint.address, &request, timeouts)?;
        let capabilities = response_result(response)?;
        let operations = public_operations(&capabilities);
        Ok(Self {
            address: endpoint.address,
            token: endpoint.token,
            pane_id: endpoint.pane_id,
            operations,
            timeouts,
        })
    }

    pub fn operations(&self) -> &[String] {
        &self.operations
    }

    pub fn call(&self, op: &str, params: Value) -> Result<Value, Error> {
        if !allowed(op) || !reaches_host(op, &self.operations) {
            return Err(Error::new(
                "unsupported",
                format!("operation `{op}` is not available"),
            ));
        }
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: request_id(),
            token: self.token.clone(),
            method: METHOD_PUBLIC_CALL.to_string(),
            params: json!({ "op": op, "args": params }),
            caller: CallerContext {
                pane_id: Some(self.pane_id),
            },
        };
        let response = exchange(&self.address, &request, self.timeouts)?;
        response_result(response)
    }
}

fn endpoint_from_parts(
    address: Option<String>,
    token: Option<String>,
    pane: Option<String>,
) -> Result<Endpoint, Error> {
    let address = address
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::new("no_context", format!("{ENV_ADDR} must be set")))?;
    let token = token
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::new("no_context", format!("{ENV_TOKEN} must be set")))?;
    let pane = pane.ok_or_else(|| Error::new("no_context", format!("{ENV_PANE} must be set")))?;
    let pane_id = pane.parse::<u32>().map_err(|_| {
        Error::new(
            "no_context",
            format!("{ENV_PANE} must be an unsigned integer"),
        )
    })?;
    validate_control_address(&address)?;
    Ok(Endpoint {
        address,
        token,
        pane_id,
    })
}

fn public_operations(capabilities: &Value) -> Vec<String> {
    let Some(items) = capabilities.get("public_ops").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut operations = Vec::new();
    for op in items.iter().filter_map(Value::as_str) {
        if allowed(op) && !operations.iter().any(|existing| existing == op) {
            operations.push(op.to_string());
        }
    }
    operations
}

fn response_result(response: ControlResponse) -> Result<Value, Error> {
    if !response.ok {
        let error = response.error.unwrap_or_else(|| {
            tyller_control_protocol::ControlError::new(
                "request_failed",
                "Tyller rejected the request",
            )
        });
        return Err(Error::new(error.code, error.message));
    }
    Ok(response.result.unwrap_or(Value::Null))
}

enum ControlConnection {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl Read for ControlConnection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ControlConnection::Tcp(stream) => stream.read(buf),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.read(buf),
        }
    }
}

impl Write for ControlConnection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            ControlConnection::Tcp(stream) => stream.write(buf),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            ControlConnection::Tcp(stream) => stream.flush(),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.flush(),
        }
    }
}

fn validate_control_address(address: &str) -> Result<(), Error> {
    if let Ok(addr) = address.parse::<SocketAddr>() {
        if !addr.ip().is_loopback() {
            return Err(Error::new(
                "invalid_endpoint",
                "Tyller control address must be loopback-only",
            ));
        }
        return Ok(());
    }
    #[cfg(unix)]
    {
        if std::path::Path::new(address).is_absolute() && !address.contains('\n') {
            return Ok(());
        }
    }
    Err(Error::new(
        "invalid_endpoint",
        "invalid Tyller control address",
    ))
}

fn connect_control(address: &str, timeouts: &Timeouts) -> Result<ControlConnection, Error> {
    if let Ok(addr) = address.parse::<SocketAddr>() {
        if !addr.ip().is_loopback() {
            return Err(Error::new(
                "invalid_endpoint",
                "Tyller control address must be loopback-only",
            ));
        }
        let stream = TcpStream::connect_timeout(&addr, timeouts.connect)
            .map_err(|error| io_failure(error, false))?;
        stream
            .set_read_timeout(Some(timeouts.io))
            .map_err(|e| io_failure(e, false))?;
        stream
            .set_write_timeout(Some(timeouts.io))
            .map_err(|e| io_failure(e, false))?;
        return Ok(ControlConnection::Tcp(stream));
    }
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let stream = UnixStream::connect(address).map_err(|error| io_failure(error, false))?;
        stream
            .set_read_timeout(Some(timeouts.io))
            .map_err(|e| io_failure(e, false))?;
        stream
            .set_write_timeout(Some(timeouts.io))
            .map_err(|e| io_failure(e, false))?;
        Ok(ControlConnection::Unix(stream))
    }
    #[cfg(not(unix))]
    {
        Err(Error::new(
            "invalid_endpoint",
            "Tyller control address is not a loopback socket",
        ))
    }
}

fn exchange(
    address: &str,
    request: &ControlRequest,
    timeouts: Timeouts,
) -> Result<ControlResponse, Error> {
    let wire = encode_request(request)?;
    let mut stream = connect_control(address, &timeouts)?;
    stream
        .write_all(&wire)
        .map_err(|error| io_failure(error, true))?;
    stream.flush().map_err(|error| io_failure(error, true))?;
    let mut reader = BufReader::new(stream);
    read_response(&mut reader, &request.id)
}

fn encode_request(request: &ControlRequest) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec(request).map_err(|error| {
        Error::new(
            "serialization_error",
            format!("could not encode request: {error}"),
        )
    })?;
    bytes.push(b'\n');
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(Error::new(
            "message_too_large",
            "Tyller request exceeded the protocol limit",
        ));
    }
    Ok(bytes)
}

fn read_response(reader: &mut impl BufRead, request_id: &str) -> Result<ControlResponse, Error> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((MAX_MESSAGE_BYTES + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| io_failure(error, true))?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(Error::new(
            "message_too_large",
            "Tyller response exceeded the protocol limit",
        ));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(Error::new(
            "invalid_response",
            "Tyller returned an incomplete response",
        ));
    }
    let response: ControlResponse = serde_json::from_slice(&bytes).map_err(|error| {
        Error::new(
            "invalid_response",
            format!("Tyller returned invalid JSON: {error}"),
        )
    })?;
    let matched_id =
        response.id == request_id || (!response.ok && response.id == SERVER_RESPONSE_ID);
    if response.protocol != PROTOCOL_VERSION || !matched_id {
        return Err(Error::new(
            "invalid_response",
            "Tyller returned a mismatched protocol version or request id",
        ));
    }
    Ok(response)
}

fn io_failure(error: io::Error, after_send: bool) -> Error {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Error::new(
            "timeout",
            if after_send {
                "Tyller control request timed out; outcome is unknown"
            } else {
                "Tyller control connection timed out"
            },
        ),
        _ => Error::new("io_error", format!("control connection failed: {error}")),
    }
}

pub fn request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{sequence}", std::process::id())
}

#[cfg(test)]
mod tests;

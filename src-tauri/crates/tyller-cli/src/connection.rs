//! The connection to the running app.

use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tyller_control_protocol::{
    ControlDescriptor, ControlRequest, ControlResponse, MAX_MESSAGE_BYTES, PROTOCOL_VERSION,
    SERVER_RESPONSE_ID,
};

use super::{io_error, CliError, Timeouts, EXIT_PROTOCOL, EXIT_UNAVAILABLE};

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);

pub(super) enum ControlConnection {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl Read for ControlConnection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            ControlConnection::Tcp(stream) => stream.read(buf),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.read(buf),
        }
    }
}

impl Write for ControlConnection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            ControlConnection::Tcp(stream) => stream.write(buf),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            ControlConnection::Tcp(stream) => stream.flush(),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.flush(),
        }
    }
}

impl ControlConnection {
    pub(super) fn set_read_timeout(&self, duration: Option<Duration>) -> std::io::Result<()> {
        match self {
            ControlConnection::Tcp(stream) => stream.set_read_timeout(duration),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.set_read_timeout(duration),
        }
    }
    pub(super) fn set_write_timeout(&self, duration: Option<Duration>) -> std::io::Result<()> {
        match self {
            ControlConnection::Tcp(stream) => stream.set_write_timeout(duration),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.set_write_timeout(duration),
        }
    }
}

pub(super) fn connect_control(
    address: &str,
    timeouts: &Timeouts,
) -> Result<ControlConnection, CliError> {
    if let Ok(addr) = address.parse::<SocketAddr>() {
        if !addr.ip().is_loopback() {
            return Err(CliError::new(
                "invalid_endpoint",
                "Tyller control address must be loopback-only",
                EXIT_PROTOCOL,
            ));
        }
        let stream = TcpStream::connect_timeout(&addr, timeouts.connect).map_err(io_error)?;
        stream.set_read_timeout(Some(timeouts.io)).ok();
        stream.set_write_timeout(Some(timeouts.io)).ok();
        return Ok(ControlConnection::Tcp(stream));
    }
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let stream = UnixStream::connect(address).map_err(io_error)?;
        stream.set_read_timeout(Some(timeouts.io)).ok();
        stream.set_write_timeout(Some(timeouts.io)).ok();
        Ok(ControlConnection::Unix(stream))
    }
    #[cfg(not(unix))]
    {
        Err(CliError::new(
            "invalid_endpoint",
            "Tyller control address is not a loopback socket",
            EXIT_PROTOCOL,
        ))
    }
}

pub(super) fn load_endpoint() -> Result<ControlDescriptor, CliError> {
    let env_address = env::var("TYLLER_CONTROL_ADDR").ok();
    let env_token = env::var("TYLLER_CONTROL_TOKEN").ok();
    let (descriptor, require_live_process) = match (env_address, env_token) {
        (Some(address), Some(token)) => (
            ControlDescriptor {
                protocol: PROTOCOL_VERSION,
                address,
                token,
                pid: 0,
                app_version: String::new(),
            },
            false,
        ),
        (None, None) => {
            let path = dirs::cache_dir()
                .map(|dir| dir.join("tyller").join("control.json"))
                .ok_or_else(|| {
                    CliError::new(
                        "app_unavailable",
                        "could not locate the user cache directory",
                        EXIT_UNAVAILABLE,
                    )
                })?;
            let bytes = std::fs::read(&path).map_err(|_| {
                CliError::new(
                    "app_unavailable",
                    "Tyller is not running; start the app and try again",
                    EXIT_UNAVAILABLE,
                )
            })?;
            let descriptor = serde_json::from_slice(&bytes).map_err(|error| {
                CliError::new(
                    "invalid_descriptor",
                    format!("invalid Tyller control descriptor: {error}"),
                    EXIT_PROTOCOL,
                )
            })?;
            (descriptor, true)
        }
        _ => {
            return Err(CliError::new(
                "invalid_environment",
                "TYLLER_CONTROL_ADDR and TYLLER_CONTROL_TOKEN must be set together",
                EXIT_PROTOCOL,
            ));
        }
    };
    validate_endpoint(descriptor, require_live_process)
}

pub(super) fn validate_endpoint(
    descriptor: ControlDescriptor,
    require_live_process: bool,
) -> Result<ControlDescriptor, CliError> {
    if descriptor.protocol != PROTOCOL_VERSION {
        return Err(CliError::new(
            "unsupported_protocol",
            format!(
                "Tyller uses control protocol {}, but this CLI supports {PROTOCOL_VERSION}",
                descriptor.protocol
            ),
            EXIT_PROTOCOL,
        ));
    }
    if !(descriptor.token.len() == 32 || descriptor.token.len() == 64)
        || !descriptor
            .token
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(CliError::new(
            "invalid_endpoint",
            "Tyller control token is invalid",
            EXIT_PROTOCOL,
        ));
    }
    validate_control_address(&descriptor.address)?;
    if require_live_process && !process_is_alive(descriptor.pid) {
        return Err(CliError::new(
            "invalid_endpoint",
            "Tyller control process is not running",
            EXIT_PROTOCOL,
        ));
    }
    Ok(descriptor)
}

#[cfg(unix)]
pub(super) fn process_is_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
pub(super) fn process_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            CloseHandle(handle);
            true
        } else {
            GetLastError() == ERROR_ACCESS_DENIED
        }
    }
}

pub(super) fn send_request(
    address: &str,
    request: &ControlRequest,
    timeouts: Timeouts,
) -> Result<ControlResponse, CliError> {
    let mut stream = connect_control(address, &timeouts)?;
    write_request(&mut stream, request)?;
    let mut reader = BufReader::new(stream);
    read_response(&mut reader, request)
}

fn validate_control_address(address: &str) -> Result<(), CliError> {
    if let Ok(addr) = address.parse::<SocketAddr>() {
        if !addr.ip().is_loopback() {
            return Err(CliError::new(
                "invalid_endpoint",
                "Tyller control address must be loopback-only",
                EXIT_PROTOCOL,
            ));
        }
        return Ok(());
    }
    #[cfg(unix)]
    {
        if !address.is_empty() && !address.contains('\n') {
            return Ok(());
        }
    }
    Err(CliError::new(
        "invalid_endpoint",
        "invalid Tyller control address",
        EXIT_PROTOCOL,
    ))
}

pub(super) fn parse_loopback_address(address: &str) -> Result<SocketAddr, CliError> {
    let address: SocketAddr = address.parse().map_err(|error| {
        CliError::new(
            "invalid_endpoint",
            format!("invalid Tyller control address: {error}"),
            EXIT_PROTOCOL,
        )
    })?;
    if !address.ip().is_loopback() {
        return Err(CliError::new(
            "invalid_endpoint",
            "Tyller control address must be loopback-only",
            EXIT_PROTOCOL,
        ));
    }
    Ok(address)
}

pub(super) fn write_request(
    writer: &mut impl Write,
    request: &ControlRequest,
) -> Result<(), CliError> {
    serde_json::to_writer(&mut *writer, request).map_err(|error| {
        CliError::new(
            "serialization_error",
            format!("could not encode request: {error}"),
            EXIT_PROTOCOL,
        )
    })?;
    writer.write_all(b"\n").map_err(io_error)?;
    writer.flush().map_err(io_error)
}

pub(super) fn read_response(
    reader: &mut impl BufRead,
    request: &ControlRequest,
) -> Result<ControlResponse, CliError> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((MAX_MESSAGE_BYTES + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(io_error)?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(CliError::new(
            "message_too_large",
            "Tyller response exceeded the protocol limit",
            EXIT_PROTOCOL,
        ));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(CliError::new(
            "invalid_response",
            "Tyller returned an incomplete response",
            EXIT_PROTOCOL,
        ));
    }
    let response: ControlResponse = serde_json::from_slice(&bytes).map_err(|error| {
        CliError::new(
            "invalid_response",
            format!("Tyller returned invalid JSON: {error}"),
            EXIT_PROTOCOL,
        )
    })?;
    let matched_id =
        response.id == request.id || (!response.ok && response.id == SERVER_RESPONSE_ID);
    if response.protocol != PROTOCOL_VERSION || !matched_id {
        return Err(CliError::new(
            "invalid_response",
            "Tyller returned a mismatched protocol version or request id",
            EXIT_PROTOCOL,
        ));
    }
    Ok(response)
}

pub(super) fn request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{sequence}", std::process::id())
}

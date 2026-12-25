use std::env;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tyller_control_protocol::{
    CallerContext, ControlDescriptor, ControlRequest, ControlResponse, OpenParams,
    MAX_MESSAGE_BYTES, METHOD_CAPABILITIES, METHOD_IDENTIFY, METHOD_OPEN, METHOD_PING,
    METHOD_REMOTE_ASSIGN, METHOD_REMOTE_INVENTORY, PROTOCOL_VERSION, SERVER_RESPONSE_ID,
};

pub mod askpass;
mod help;
pub mod hook;
pub mod serve;
mod public;
mod agent_cli;
mod mcp;
mod next;
// Trusted profile-specific app resolution is supplied by the integrator
// (deliverable 5); until that file lands this declaration is the exact
// seam I fills. `pub(crate)` keeps the resolver off the public API.
pub(crate) mod solid_app;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(7);
const EXIT_USAGE: u8 = 2;
const EXIT_UNAVAILABLE: u8 = 3;
const EXIT_PROTOCOL: u8 = 4;
const EXIT_REQUEST: u8 = 5;
static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, PartialEq)]
enum Action {
    Help,
    Version,
    Request { method: &'static str, params: Value },
}

#[derive(Debug, PartialEq)]
struct Config {
    json: bool,
    action: Action,
}

#[derive(Debug)]
struct CliError {
    code: String,
    message: String,
    exit: u8,
}

impl CliError {
    fn new(code: impl Into<String>, message: impl Into<String>, exit: u8) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            exit,
        }
    }
}

#[derive(Clone, Copy)]
struct Timeouts {
    connect: Duration,
    io: Duration,
}

const DEFAULT_TIMEOUTS: Timeouts = Timeouts {
    connect: CONNECT_TIMEOUT,
    io: IO_TIMEOUT,
};

enum ControlConnection {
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
    fn set_read_timeout(&self, duration: Option<Duration>) -> std::io::Result<()> {
        match self {
            ControlConnection::Tcp(stream) => stream.set_read_timeout(duration),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.set_read_timeout(duration),
        }
    }
    fn set_write_timeout(&self, duration: Option<Duration>) -> std::io::Result<()> {
        match self {
            ControlConnection::Tcp(stream) => stream.set_write_timeout(duration),
            #[cfg(unix)]
            ControlConnection::Unix(stream) => stream.set_write_timeout(duration),
        }
    }
}

fn connect_control(address: &str, timeouts: &Timeouts) -> Result<ControlConnection, CliError> {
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

const CLI_GROUPS: [&str; 2] = ["agent", "task"];

/// Whether these program arguments are a command-line verb this binary answers
/// in its own process, before installing the runtime or opening a window.
pub fn cli_call(args: &[OsString]) -> bool {
    cli_call_in(args, Path::new(""))
}

fn cli_call_in(args: &[OsString], base: &Path) -> bool {
    let Some(first) = args.first().and_then(|arg| arg.to_str()) else {
        return false;
    };
    if first == "hook" {
        return true;
    }
    if first == "mcp" {
        return args.len() == 1 || args[1].to_str().is_some_and(agent_cli::is_help);
    }
    if !CLI_GROUPS.contains(&first) {
        return false;
    }
    let Some(second) = args.get(1).and_then(|arg| arg.to_str()) else {
        return false;
    };
    !(base.join(first).exists() && !agent_cli::known(first, second))
}

/// Answers a command-line verb in this process and returns its exit code as a
/// number. Call it only when [`cli_call`] is true.
pub fn cli_code(args: Vec<OsString>) -> u8 {
    if args.first().is_some_and(|arg| arg == "hook") && help_wanted(&args).is_none() {
        let _ = hook::main(&args[1..]);
        return 0;
    }
    match run(args.clone()) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{}", failure_line(args, &error));
            error.exit
        }
    }
}

pub fn main_entry() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    // OpenSSH starts this binary as SSH_ASKPASS with a one-attempt token.
    if env::var_os(tyller_control_protocol::askpass::ENV_ASKPASS).is_some_and(|value| value == "1") {
        return askpass::main(&args);
    }
    ExitCode::from(cli_code(args))
}

/// The command `help ...` or a `--help` asks about. Agent and task commands
/// look for `--help` themselves, as it may also be a value there.
fn help_wanted(args: &[OsString]) -> Option<String> {
    let words: Vec<_> = args.iter().map_while(|arg| arg.to_str()).take_while(|arg| *arg != "--").collect();
    let (first, rest) = words.split_first()?;
    if *first == "help" {
        return (!rest.is_empty() && !rest.contains(&"--json")).then(|| rest.join(" "));
    }
    let asks = rest.iter().any(|arg| agent_cli::is_help(arg));
    (asks && !CLI_GROUPS.contains(first)).then(|| {
        let two = format!("{first} {}", rest[0]);
        if help::forms(&two).next().is_some() { two } else { (*first).to_owned() }
    })
}

fn run(args: Vec<OsString>) -> Result<(), CliError> {
    if let Some(command) = help_wanted(&args) {
        print!("{}", help::text(&command));
        return Ok(());
    }
    if is_agent_command(&args) {
        let words = args.into_iter().map(|arg| arg.into_string().map_err(|_| usage_error("Expected UTF-8"))).collect::<Result<Vec<_>,_>>()?;
        let (op, params) = match agent_cli::parse(&words).map_err(usage_error)? {
            agent_cli::Parsed::Call(op, params) => (op, params),
            agent_cli::Parsed::Help(command) => {
                print!("{}", help::text(&command));
                return Ok(());
            }
        };
        if op == "agent_wait" {
            return wait_command(params);
        }
        return public::run(&op,params,true).map_err(|mut error| {
            // Tyller names the field, the caller typed the option.
            if op == "agent_spawn" && error.message.starts_with("provider is required") {
                error.message.insert_str(0, "--");
            }
            error
        });
    }
    if args.first().is_some_and(|arg| arg=="mcp") {
        if args.len()!=1 { return Err(usage_error("Usage: tyller mcp")); }
        return mcp::run().map_err(io_error);
    }
    // P2-D: --remote-serve is parsed before normal launch routing and
    // hands off to the verified Solid app; never auto-starts otherwise.
    if let Some(opts) = serve::parse_serve_args(args.iter()).map_err(|e| CliError::new("usage", e, EXIT_USAGE))? {
        let status = serve::run_serve_resolved(&opts).map_err(|e| CliError::new("io", e.to_string(), EXIT_UNAVAILABLE))?;
        if !status.success() { return Err(CliError::new("io", "Solid app exited unsuccessfully", EXIT_UNAVAILABLE)); }
        return Ok(());
    }
    let config = parse_args(args)?;
    match config.action {
        Action::Help => {
            print!("{}", help::text(""));
            Ok(())
        }
        Action::Version => {
            println!("tyller {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Action::Request { method, params } => {
            if tyller_control_protocol::public::OPS.contains(&method) {
                return public::run(method, params, config.json);
            }
            let endpoint = load_endpoint()?;
            let caller = env::var("TYLLER_PANE_ID")
                .ok()
                .and_then(|value| value.parse::<u32>().ok());
            let request = ControlRequest {
                protocol: PROTOCOL_VERSION,
                id: request_id(),
                token: endpoint.token,
                method: method.to_string(),
                params,
                caller: CallerContext { pane_id: caller },
            };
            let response = send_request(&endpoint.address, &request, DEFAULT_TIMEOUTS)?;
            if !response.ok {
                let error = response.error.unwrap_or_else(|| {
                    tyller_control_protocol::ControlError::new(
                        "request_failed",
                        "Tyller rejected the request",
                    )
                });
                return Err(CliError::new(error.code, error.message, EXIT_REQUEST));
            }
            let result = response.result.unwrap_or(Value::Null);
            print_result(method, result, config.json);
            Ok(())
        }
    }
}

fn parse_args(mut args: Vec<OsString>) -> Result<Config, CliError> {
    let json = extract_json_flag(&mut args);
    if args.is_empty() {
        return Ok(Config {
            json,
            action: Action::Help,
        });
    }

    let command = args.remove(0);
    let command_text = command.to_str();
    let action = match command_text {
        Some("help" | "--help" | "-h") => no_extra_args(args, Action::Help)?,
        Some("--version" | "-V" | "version") => no_extra_args(args, Action::Version)?,
        Some("ping") => request_without_params(args, METHOD_PING)?,
        Some("capabilities") => request_without_params(args, METHOD_CAPABILITIES)?,
        Some("identify") => request_without_params(args, METHOD_IDENTIFY)?,
        Some("terminals") => request_without_params(args,"list_terminals")?,
        Some("selection") => request_without_params(args,"get_selection")?,
        Some("notify") => public::parse("notify",args)?,
        Some("layout") => public::parse("manage_layout",args)?,
        Some("context") => request_without_params(args,"get_context")?,
        Some("diff") => public::parse("show_diff", args)?,
        Some("preview") => public::parse("show_preview", args)?,
        Some("diagnostics") => public::parse("get_diagnostics", args)?,
        Some("open-file") => public::parse("open_file", args)?,
        Some("open") => parse_open(args)?,
        Some("remote") => parse_remote(args)?,
        Some("--") => {
            args.insert(0, command);
            parse_open(args)?
        }
        Some(value) if value.starts_with('-') => {
            return Err(usage_error(format!("unknown option '{value}'")));
        }
        _ => {
            args.insert(0, command);
            parse_open(args)?
        }
    };
    Ok(Config { json, action })
}

/// Agent commands print JSON without a flag, so their refusals keep the code too.
fn failure_line(mut args: Vec<OsString>, error: &CliError) -> String {
    if extract_json_flag(&mut args) || is_agent_command(&args) {
        json!({ "ok": false, "error": { "code": error.code, "message": error.message } }).to_string()
    } else {
        format!("tyller: {}", error.message)
    }
}

fn is_agent_command(args: &[OsString]) -> bool {
    args.len() >= 2 && matches!(args[0].to_str(), Some("agent" | "task"))
}

fn extract_json_flag(args: &mut Vec<OsString>) -> bool {
    let mut json = false;
    let mut after_separator = false;
    args.retain(|arg| {
        if after_separator {
            return true;
        }
        if arg == "--" {
            after_separator = true;
            return true;
        }
        if arg == "--json" {
            json = true;
            return false;
        }
        true
    });
    json
}

fn no_extra_args(args: Vec<OsString>, action: Action) -> Result<Action, CliError> {
    if args.is_empty() {
        Ok(action)
    } else {
        Err(usage_error("unexpected arguments"))
    }
}

fn request_without_params(args: Vec<OsString>, method: &'static str) -> Result<Action, CliError> {
    no_extra_args(
        args,
        Action::Request {
            method,
            params: json!({}),
        },
    )
}

fn parse_open(args: Vec<OsString>) -> Result<Action, CliError> {
    let mut path: Option<OsString> = None;
    let mut line = None;
    let mut focus = true;
    let mut options = true;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.to_str() {
            Some("--") if options => options = false,
            Some("--line" | "-l") if options => {
                index += 1;
                let value = args
                    .get(index)
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| usage_error("--line requires a positive integer"))?;
                let parsed = value
                    .parse::<u32>()
                    .ok()
                    .filter(|line| *line > 0)
                    .ok_or_else(|| usage_error("--line requires a positive integer"))?;
                line = Some(parsed);
            }
            Some("--no-focus") if options => focus = false,
            Some(value) if options && value.starts_with('-') => {
                return Err(usage_error(format!("unknown open option '{value}'")));
            }
            _ if path.is_none() => path = Some(arg.clone()),
            _ => return Err(usage_error("open accepts exactly one file path")),
        }
        index += 1;
    }

    let path = path.ok_or_else(|| usage_error("open requires a file path"))?;
    let canonical = std::fs::canonicalize(PathBuf::from(path)).map_err(|error| {
        CliError::new(
            "path_not_found",
            format!("cannot resolve file path: {error}"),
            EXIT_USAGE,
        )
    })?;
    if !canonical.is_file() {
        return Err(CliError::new(
            "not_a_file",
            format!("path is not a regular file: {}", canonical.display()),
            EXIT_USAGE,
        ));
    }
    let path = canonical.into_os_string().into_string().map_err(|_| {
        CliError::new(
            "non_utf8_path",
            "Tyller cannot open a path that is not valid UTF-8",
            EXIT_USAGE,
        )
    })?;
    let params = serde_json::to_value(OpenParams {
        path,
        line,
        column: None,
        focus,
    })
    .map_err(|error| {
        CliError::new(
            "serialization_error",
            format!("could not encode open request: {error}"),
            EXIT_PROTOCOL,
        )
    })?;
    Ok(Action::Request {
        method: METHOD_OPEN,
        params,
    })
}

fn parse_remote(args: Vec<OsString>) -> Result<Action, CliError> {
    let mut args = args.into_iter();
    let Some(subcommand) = args.next() else {
        return Err(usage_error("remote requires inventory or assign"));
    };
    match subcommand.to_str() {
        Some("inventory") => {
            if args.next().is_some() {
                return Err(usage_error("remote inventory accepts no arguments"));
            }
            Ok(Action::Request {
                method: METHOD_REMOTE_INVENTORY,
                params: json!({}),
            })
        }
        Some("assign") => parse_remote_assign(args.collect()),
        _ => Err(usage_error("unknown remote command; expected inventory or assign")),
    }
}

fn parse_remote_assign(args: Vec<OsString>) -> Result<Action, CliError> {
    let mut device: Option<String> = None;
    let mut epoch: Option<u64> = None;
    let mut spaces: Vec<String> = Vec::new();
    let mut clear = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index]
            .to_str()
            .ok_or_else(|| usage_error("remote assign arguments must be valid UTF-8"))?;
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (arg, None),
        };
        match flag {
            "--device" => {
                if device.is_some() {
                    return Err(usage_error("--device may only be given once"));
                }
                let parsed = option_value(&args, &mut index, inline, "--device")?;
                if parsed.trim().is_empty() {
                    return Err(usage_error("--device requires a nonempty device ID"));
                }
                device = Some(parsed);
            }
            "--epoch" => {
                if epoch.is_some() {
                    return Err(usage_error("--epoch may only be given once"));
                }
                let raw = option_value(&args, &mut index, inline, "--epoch")?;
                let parsed = raw
                    .parse::<u64>()
                    .map_err(|_| usage_error("--epoch requires a non-negative integer"))?;
                epoch = Some(parsed);
            }
            "--space" => {
                let parsed = option_value(&args, &mut index, inline, "--space")?;
                if parsed.trim().is_empty() {
                    return Err(usage_error("--space requires a nonempty space ID"));
                }
                if !spaces.iter().any(|existing| existing == &parsed) {
                    spaces.push(parsed);
                }
            }
            "--clear" => {
                if inline.is_some() {
                    return Err(usage_error("--clear does not take a value"));
                }
                if clear {
                    return Err(usage_error("--clear may only be given once"));
                }
                clear = true;
            }
            _ => return Err(usage_error(format!("unknown remote assign option '{arg}'"))),
        }
        index += 1;
    }
    let device = device.ok_or_else(|| usage_error("remote assign requires --device ID"))?;
    let expected_epoch =
        epoch.ok_or_else(|| usage_error("remote assign requires --epoch N"))?;
    if clear && !spaces.is_empty() {
        return Err(usage_error("--clear cannot be combined with --space"));
    }
    if !clear && spaces.is_empty() {
        return Err(usage_error("remote assign requires --space ID or --clear"));
    }
    let space_ids = if clear { Vec::new() } else { spaces };
    Ok(Action::Request {
        method: METHOD_REMOTE_ASSIGN,
        params: json!({
            "deviceId": device,
            "expectedEpoch": expected_epoch,
            "spaceIds": space_ids,
        }),
    })
}

fn option_value(
    args: &[OsString],
    index: &mut usize,
    inline: Option<&str>,
    name: &str,
) -> Result<String, CliError> {
    if let Some(value) = inline {
        if value.is_empty() {
            return Err(usage_error(format!("{name} requires a value")));
        }
        return Ok(value.to_string());
    }
    *index += 1;
    args.get(*index)
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| usage_error(format!("{name} requires a value")))
}

fn usage_error(message: impl Into<String>) -> CliError {
    CliError::new("usage", message, EXIT_USAGE)
}

fn load_endpoint() -> Result<ControlDescriptor, CliError> {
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

fn validate_endpoint(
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
fn process_is_alive(pid: u32) -> bool {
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
fn process_is_alive(pid: u32) -> bool {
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

fn send_request(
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

fn parse_loopback_address(address: &str) -> Result<SocketAddr, CliError> {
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

fn write_request(writer: &mut impl Write, request: &ControlRequest) -> Result<(), CliError> {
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

fn read_response(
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

fn io_error(error: std::io::Error) -> CliError {
    CliError::new(
        "io_error",
        format!("control connection failed: {error}"),
        EXIT_UNAVAILABLE,
    )
}

fn request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{sequence}", std::process::id())
}

fn wait_error(error: tyller_sdk::Error) -> CliError {
    CliError::new(error.code, error.message, EXIT_REQUEST)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WaitStop {
    Cancelled,
    Closed,
}

#[derive(Debug)]
enum WaitOutcome {
    /// The answer, and all current runs and tasks it was made from.
    Done(Value, WaitState),
    Stopped(WaitStop),
}

#[derive(Clone, Debug)]
pub(crate) struct WaitState {
    pub(crate) agents: Value,
    pub(crate) tasks: Value,
}

/// Reads the task array from a task_list answer when the host offers it.
pub(crate) fn task_items(response: &Value) -> Value {
    if let Some(tasks) = response.get("tasks") {
        tasks.clone()
    } else if response.is_array() {
        response.clone()
    } else {
        json!([])
    }
}

/// One look at the runs and, when offered, the tasks.
pub(crate) fn wait_state(
    tasks_offered: &mut bool,
    mut call: impl FnMut(&str) -> Result<Value, tyller_sdk::Error>,
) -> Result<WaitState, CliError> {
    let mut agents = call("agent_list").map_err(wait_error)?;
    // Without workers the list is an answer with a hint.
    if let Some(workers) = agents.get_mut("workers") {
        agents = workers.take();
    }
    let tasks = if *tasks_offered {
        match call("task_list") {
            Ok(response) => task_items(&response),
            Err(error) if error.code == "unsupported" => {
                *tasks_offered = false;
                json!([])
            }
            Err(error) => return Err(wait_error(error)),
        }
    } else {
        json!([])
    };
    Ok(WaitState { agents, tasks })
}

fn wait_command(params: Value) -> Result<(), CliError> {
    let client = tyller_sdk::Client::connect().map_err(wait_error)?;
    let mut tasks_offered = client.operations().iter().any(|op| op == "task_list");
    let outcome = wait_loop(
        &params,
        || wait_state(&mut tasks_offered, |op| client.call(op, json!({}))),
        |millis| {
            std::thread::sleep(Duration::from_millis(millis));
            None
        },
    )?;
    match outcome {
        WaitOutcome::Done(mut result, state) => {
            next::add(next::Way::Cli, &mut result, next::after_wait(&state));
            print_result("agent_wait", result, true);
            Ok(())
        }
        WaitOutcome::Stopped(WaitStop::Cancelled) => Err(CliError::new(
            "cancelled",
            "agent wait was cancelled",
            EXIT_REQUEST,
        )),
        WaitOutcome::Stopped(WaitStop::Closed) => Err(CliError::new(
            "closed",
            "agent wait lost its connection",
            EXIT_REQUEST,
        )),
    }
}

fn wait_loop(
    params: &Value,
    mut fetch: impl FnMut() -> Result<WaitState, CliError>,
    mut sleep_ms: impl FnMut(u64) -> Option<WaitStop>,
) -> Result<WaitOutcome, CliError> {
    let seconds = params.get("seconds").and_then(Value::as_u64).unwrap_or(50);
    if !(1..=600).contains(&seconds) {
        return Err(CliError::new(
            "invalid_params",
            "seconds must be from 1 to 600",
            EXIT_USAGE,
        ));
    }
    let mut baseline = match params.get("since") {
        None => None,
        Some(Value::String(since)) => Some(Snapshot::parse(since)),
        Some(_) => {
            return Err(CliError::new(
                "usage",
                "since must be a string",
                EXIT_USAGE,
            ))
        }
    };
    let fresh = baseline.is_none();
    let total = seconds * 1000;
    let started = std::time::Instant::now();
    let mut elapsed = 0;
    loop {
        let state = fetch()?;
        // Slow answers count too, so a wait keeps inside the caller's limit.
        elapsed = elapsed.max(started.elapsed().as_millis() as u64);
        let current = Snapshot::of(&state.agents, &state.tasks);
        let cursor = current.encode();
        if fresh {
            if baseline.is_none() && settled_agent(&state) {
                return Ok(WaitOutcome::Done(json!({
                    "changed":true,
                    "cursor":cursor,
                    "agents":state.agents,
                    "tasks":state.tasks,
                }), state));
            }
            match &baseline {
                Some(base) if *base != current => {
                    return Ok(WaitOutcome::Done(json!({
                        "changed":true,
                        "cursor":cursor,
                        "agents":state.agents,
                        "tasks":state.tasks,
                    }), state));
                }
                Some(_) => {}
                None => baseline = Some(current),
            }
        } else if let Some(base) = &baseline {
            if *base != current {
                let agents = base.changed_agents(&state.agents);
                let run_ids: Vec<String> = agents
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|run| run["runId"].as_str().map(str::to_owned))
                    .collect();
                let tasks = base.changed_tasks(&state.tasks, &run_ids);
                return Ok(WaitOutcome::Done(json!({
                    "changed":true,
                    "cursor":cursor,
                    "agents":agents,
                    "tasks":tasks,
                }), state));
            }
        }
        if elapsed >= total {
            let answer = if fresh {
                json!({
                    "changed":false,
                    "cursor":cursor,
                    "agents":state.agents,
                    "tasks":state.tasks,
                })
            } else {
                json!({"changed":false,"cursor":cursor})
            };
            return Ok(WaitOutcome::Done(answer, state));
        }
        let step = (total - elapsed).min(2000);
        if let Some(stop) = sleep_ms(step) {
            return Ok(WaitOutcome::Stopped(stop));
        }
        elapsed += step;
    }
}

/// A completed worker counts only when nothing else runs or waits for
/// approval: it has nothing new to tell.
fn settled_agent(state: &WaitState) -> bool {
    let busy = next::busy(state);
    state.agents.as_array().into_iter().flatten().any(|run| {
        if run["complete"] == true {
            return !busy;
        }
         run.get("report").is_some_and(|report| !report.is_null())
            || matches!(
                run["status"].as_str(),
                Some("reported" | "question" | "failed" | "complete" | "done" | "ended" | "stopped")
            )
    })
}

/// What a wait compares: the six fields of every listed run and
/// `[id, personRevision]` for the tasks a person has touched. A task's
/// coordinator changes stay out of the cursor, so they never wake the waiter.
#[derive(Clone, Debug, Default, PartialEq)]
struct Snapshot {
    agents: Vec<Value>,
    tasks: Vec<Value>,
}

impl Snapshot {
    fn of(agents: &Value, tasks: &Value) -> Self {
        let mut snapshot = Self {
            agents: agent_items(agents),
            tasks: tasks
                .as_array()
                .into_iter()
                .flatten()
                .filter(|task| task["personRevision"].as_u64().unwrap_or(0) > 0)
                .map(|task| json!([task["id"], task["personRevision"]]))
                .collect(),
        };
        snapshot.sort();
        snapshot
    }

    /// Reads a cursor from this or an earlier version. Task tuples with
    /// `personRevision` 0 are dropped because they no longer enter a cursor.
    fn parse(cursor: &str) -> Self {
        let mut snapshot = Self::default();
        for item in serde_json::from_str::<Value>(cursor)
            .ok()
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
        {
            let Some(tuple) = item.as_array() else { continue };
            if tuple.len() == 6 {
                snapshot.agents.push(item);
            } else if tuple.len() == 2 && tuple[1].as_u64().unwrap_or(0) > 0 {
                snapshot.tasks.push(item);
            }
        }
        snapshot.sort();
        snapshot
    }

    fn sort(&mut self) {
        self.agents.sort_by_key(|item| item[0].to_string());
        self.tasks.sort_by_key(|item| item[0].to_string());
    }

    fn encode(&self) -> String {
        let mut items = self.agents.clone();
        items.extend(self.tasks.iter().cloned());
        items.sort_by_key(|item| item[0].to_string());
        Value::Array(items).to_string()
    }

    fn changed_agents(&self, agents: &Value) -> Value {
        let current: Vec<&Value> = agents.as_array().into_iter().flatten().collect();
        let mut result: Vec<Value> = current
            .iter()
            .filter(|run| !self.agents.contains(&run_tuple(run)))
            .map(|run| (*run).clone())
            .collect();
        for tuple in &self.agents {
            let Some(run_id) = tuple[0].as_str() else { continue };
            if !current
                .iter()
                .any(|run| run["runId"].as_str() == Some(run_id))
            {
                result.push(json!({
                    "runId":tuple[0],
                    "name":tuple[1],
                    "status":"gone",
                }));
            }
        }
        Value::Array(result)
    }

    fn changed_tasks(&self, tasks: &Value, run_ids: &[String]) -> Value {
        Value::Array(
            tasks
                .as_array()
                .into_iter()
                .flatten()
                .filter(|task| {
                    let person_changed = task["personRevision"].as_u64().unwrap_or(0) > 0
                        && !self.tasks.contains(&json!([task["id"], task["personRevision"]]));
                    let shares_run = task["runs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .any(|run| run_ids.iter().any(|id| id == run));
                    person_changed || shares_run
                })
                .cloned()
                .collect(),
        )
    }
}

fn run_tuple(run: &Value) -> Value {
    json!([
        run["runId"],
        run["name"],
        run["revision"],
        run["report"],
        run["complete"],
        run["status"]
    ])
}

fn agent_items(agents: &Value) -> Vec<Value> {
    agents
        .as_array()
        .into_iter()
        .flatten()
        .map(run_tuple)
        .collect()
}

#[cfg(test)]
fn cursor_of(agents: &Value, tasks: &Value) -> String {
    Snapshot::of(agents, tasks).encode()
}

fn print_result(method: &str, result: Value, as_json: bool) {
    if as_json {
        println!("{}", json!({ "ok": true, "result": result }));
        return;
    }
    match method {
        METHOD_PING => {
            let version = result
                .get("app_version")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            println!("Tyller {version} is running");
        }
        METHOD_CAPABILITIES => {
            if let Some(methods) = result.get("methods").and_then(Value::as_array) {
                for method in methods.iter().filter_map(Value::as_str) {
                    println!("{method}");
                }
            }
        }
        METHOD_IDENTIFY => {
            let space = result
                .get("space_id")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let tab = result
                .get("tab_id")
                .and_then(Value::as_u64)
                .map_or_else(|| "none".to_string(), |id| id.to_string());
            let pane = result
                .get("pane_id")
                .and_then(Value::as_u64)
                .map_or_else(|| "none".to_string(), |id| id.to_string());
            println!("space={space} tab={tab} pane={pane}");
        }
        METHOD_OPEN => {
            let path = result.get("path").and_then(Value::as_str).unwrap_or("");
            let line = result.get("line").and_then(Value::as_u64);
            if let Some(line) = line {
                println!("Opened {path}:{line} in Tyller");
            } else {
                println!("Opened {path} in Tyller");
            }
        }
        _ => println!("{result}"),
    }
}

#[cfg(test)]
#[path = "tests/lib.rs"]
mod tests;

#[cfg(test)]
mod wait_tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn run_named(id: &str, report: &str) -> Value {
        json!([{"runId":id,"name":"w","revision":1,"report":report,"complete":false,"status":"running"}])
    }

    fn run(report: &str) -> Value {
        run_named("r", report)
    }

    fn task(status: &str, revision: u64, person_revision: u64) -> Value {
        json!([{"id":3,"title":"Fix","status":status,"revision":revision,"personRevision":person_revision}])
    }

    fn state(agents: Value, tasks: Value) -> WaitState {
        WaitState { agents, tasks }
    }

    fn steps(values: Vec<WaitState>) -> impl FnMut() -> Result<WaitState, CliError> {
        let index = RefCell::new(0usize);
        move || {
            let i = *index.borrow();
            *index.borrow_mut() = i + 1;
            Ok(values[i.min(values.len() - 1)].clone())
        }
    }

    fn done(outcome: WaitOutcome) -> Value {
        match outcome {
            WaitOutcome::Done(value, _) => value,
            WaitOutcome::Stopped(stop) => panic!("wait stopped: {stop:?}"),
        }
    }

    #[test]
    fn wait_returns_on_a_report_on_an_exit_and_at_the_end_of_time() {
        let since = cursor_of(&run("working"), &json!([]));
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                steps(vec![
                    state(run("working"), json!([])),
                    state(run("finished"), json!([])),
                ]),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(result["agents"][0]["report"], "finished");
        assert_ne!(result["cursor"], json!(since));
        assert_eq!(result["tasks"], json!([]));

        let since = cursor_of(&run("working"), &json!([]));
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                steps(vec![
                    state(run("working"), json!([])),
                    state(json!([]), json!([])),
                ]),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(
            result["agents"],
            json!([{"runId":"r","name":"w","status":"gone"}]),
            "a run that left the list is named as gone"
        );
        assert_ne!(result["cursor"], json!(since));

        let calls = Cell::new(0);
        let sleeps = Cell::new(0);
        let since = cursor_of(&run("working"), &json!([]));
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                || {
                    calls.set(calls.get() + 1);
                    Ok(state(run("working"), json!([])))
                },
                |millis| {
                    assert_eq!(millis, 1000);
                    sleeps.set(sleeps.get() + 1);
                    None
                },
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false);
        assert_eq!(result["cursor"], json!(since));
        assert_eq!(
            result.as_object().unwrap().keys().collect::<Vec<_>>(),
            vec!["changed", "cursor"],
            "a wait with nothing changed carries no agents or tasks"
        );
        assert_eq!((calls.get(), sleeps.get()), (2, 1));

        let mut first = true;
        let result = done(
            wait_loop(
                &json!({"seconds": 1}),
                || {
                    let value = if std::mem::replace(&mut first, false) {
                        json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":false,"status":"running"}])
                    } else {
                        run("b")
                    };
                    Ok(state(value, json!([])))
                },
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(result["agents"][0]["report"], "b");
    }

    #[test]
    fn a_first_wait_without_a_cursor_returns_at_once_for_settled_workers_and_always_lists_current_items() {
        let task_now = task("in_progress", 2, 0);
        for agents in [
            json!([{"runId":"r","name":"w","revision":1,"report":"done","complete":false,"status":"reported"}]),
            json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":true,"status":"complete"}]),
            json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":false,"status":"ended"}]),
        ] {
            let sleeps = Cell::new(0);
            let result = done(
                wait_loop(
                    &json!({"seconds": 50}),
                    || Ok(state(agents.clone(), task_now.clone())),
                    |_| {
                        sleeps.set(sleeps.get() + 1);
                        None
                    },
                )
                .unwrap(),
            );
            assert_eq!(result["changed"], true, "{agents}");
            assert_eq!(result["agents"], agents);
            assert_eq!(result["tasks"][0]["id"], 3);
            assert_eq!(sleeps.get(), 0, "a settled worker answers at the first look");
        }

        let calls = Cell::new(0);
        let running = json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":false,"status":"running"}]);
        let result = done(
            wait_loop(
                &json!({"seconds": 1}),
                || {
                    calls.set(calls.get() + 1);
                    Ok(state(running.clone(), task_now.clone()))
                },
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false);
        assert_eq!(result["agents"], running, "a first wait with no cursor never hides current runs");
        assert_eq!(result["tasks"][0]["id"], 3, "nor current tasks");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_worker_report_returns_its_task_with_the_current_revision() {
        let agents_before = json!([
            {"runId":"r1","name":"backend","revision":1,"report":null,"complete":false,"status":"running"},
            {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
        ]);
        let tasks_before = json!([
            {"id":3,"title":"Backend","status":"in_progress","revision":2,"personRevision":0,"runs":["r1"]},
            {"id":4,"title":"Frontend","status":"in_progress","revision":1,"personRevision":0,"runs":["r2"]}
        ]);
        let since = cursor_of(&agents_before, &tasks_before);
        assert_eq!(since, cursor_of(&agents_before, &json!([])));
        let agents_after = json!([
            {"runId":"r1","name":"backend","revision":2,"report":"finished","complete":false,"status":"reported"},
            {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
        ]);
        let tasks_after = json!([
            {"id":3,"title":"Backend","status":"waiting","revision":3,"personRevision":0,"runs":["r1"]},
            {"id":4,"title":"Frontend","status":"in_progress","revision":1,"personRevision":0,"runs":["r2"]}
        ]);
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                || Ok(state(agents_after.clone(), tasks_after.clone())),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(result["agents"].as_array().unwrap().len(), 1);
        assert_eq!(result["agents"][0]["runId"], "r1");
        let tasks = result["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1, "the report's task comes along: {tasks:?}");
        assert_eq!(tasks[0]["id"], 3);
        assert_eq!(tasks[0]["revision"], 3);
        assert_eq!(tasks[0]["status"], "waiting");
        assert!(!result["cursor"].as_str().unwrap().contains("[3,"), "the cursor stays as it is");
    }

    #[test]
    fn output_and_silence_do_not_wake_a_wait_but_the_end_does() {
        let run = json!({"runId":"r","name":"w","revision":1,"complete":false,"status":"running"});
        let mut quiet = run.clone();
        quiet["lastOutputAt"] = json!(5);
        quiet["quiet"] = json!(true);
        let at = |runs: Value| Snapshot::of(&runs, &json!([]));
        assert_eq!(at(json!([run])), at(json!([quiet])));
        assert_ne!(at(json!([quiet])), at(json!([])));
    }

    #[test]
    fn a_run_that_left_the_list_is_returned_as_gone_from_the_cursor() {
        let agents_before = json!([
            {"runId":"r1","name":"backend","revision":1,"report":null,"complete":false,"status":"running"},
            {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
        ]);
        let since = cursor_of(&agents_before, &json!([]));
        let agents_after = json!([
            {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
        ]);
        let tasks_after = json!([
            {"id":3,"title":"Backend","status":"waiting","revision":4,"personRevision":0,"runs":["r1","old-run"]}
        ]);
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                || Ok(state(agents_after.clone(), tasks_after.clone())),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(
            result["agents"],
            json!([{"runId":"r1","name":"backend","status":"gone"}])
        );
        let tasks = result["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1, "the gone run's task is returned with its revision: {tasks:?}");
        assert_eq!(tasks[0]["revision"], 4);
    }

    #[test]
    fn wait_wakes_on_a_persons_task_change_and_not_the_coordinators() {
        let since = cursor_of(&json!([]), &task("in_progress", 2, 0));
        assert_eq!(since, "[]", "a task a person never touched stays out of the cursor");
        // A coordinator update raises revision and changes status, not personRevision.
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                steps(vec![
                    state(json!([]), task("done", 3, 0)),
                    state(json!([]), task("done", 4, 0)),
                ]),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false);
        assert!(result.get("tasks").is_none());
        assert!(result.get("agents").is_none());
        assert_eq!(result["cursor"], json!(since));

        // A person's change raises personRevision, so it wakes and returns that task.
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                steps(vec![
                    state(json!([]), task("done", 3, 0)),
                    state(json!([]), task("canceled", 5, 1)),
                ]),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(result["tasks"][0]["status"], "canceled");
        assert_eq!(result["tasks"][0]["personRevision"], 1);
        assert_ne!(result["cursor"], json!(since));
    }

    #[test]
    fn wait_ignores_coordinator_changes_to_a_task_a_person_already_touched() {
        let changed_by_person = task("in_progress", 4, 1);
        let since = cursor_of(&json!([]), &changed_by_person);
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                steps(vec![
                    state(json!([]), changed_by_person),
                    state(json!([]), task("done", 9, 1)),
                ]),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false, "only personRevision wakes the wait");
        assert_eq!(result["cursor"], json!(since));
        assert!(result.get("tasks").is_none());
    }

    #[test]
    fn wait_accepts_a_cursor_without_tasks_and_ones_holding_untouched_tasks() {
        let old_agents = r#"[["r","w",1,"working",false,"running"]]"#;
        let current = state(run("working"), task("in_progress", 2, 0));
        let result = done(
            wait_loop(
                &json!({"since": old_agents, "seconds": 1}),
                || Ok(current.clone()),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false, "an old cursor does not wake for existing tasks");
        assert!(result.get("tasks").is_none());
        let since = result["cursor"].as_str().unwrap().to_string();

        // An earlier cursor carried every task, untouched ones included.
        let old_with_zero = r#"[["r","w",1,"working",false,"running"],[3,0]]"#;
        let result = done(
            wait_loop(
                &json!({"since": old_with_zero, "seconds": 1}),
                || Ok(current.clone()),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false, "an old task tuple with personRevision 0 is ignored");

        // A person's change wakes it and the returned cursor carries the task.
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                || Ok(state(run("working"), task("canceled", 5, 1))),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(result["tasks"][0]["personRevision"], 1);
        assert!(result["cursor"].as_str().unwrap().contains("[3,1]"));
    }

    #[test]
    fn wait_returns_only_the_agents_and_tasks_changed_since_the_cursor() {
        let agents_before = json!([
            {"runId":"a","name":"a","revision":1,"report":"working","complete":false,"status":"running"},
            {"runId":"b","name":"b","revision":1,"report":"working","complete":false,"status":"running"}
        ]);
        let tasks_before = json!([
            {"id":1,"title":"One","status":"in_progress","revision":2,"personRevision":1},
            {"id":2,"title":"Two","status":"planned","revision":1,"personRevision":0}
        ]);
        let since = cursor_of(&agents_before, &tasks_before);
        assert!(since.contains("[1,1]"));
        assert!(!since.contains("[2,0]"), "an untouched task stays out of the cursor");
        let agents_after = json!([
            {"runId":"a","name":"a","revision":1,"report":"working","complete":false,"status":"running"},
            {"runId":"b","name":"b","revision":2,"report":"finished","complete":true,"status":"done"},
            {"runId":"c","name":"c","revision":1,"report":"working","complete":false,"status":"running"}
        ]);
        let tasks_after = json!([
            {"id":1,"title":"One","status":"done","revision":3,"personRevision":1},
            {"id":2,"title":"Two","status":"needs_you","revision":2,"personRevision":0},
            {"id":3,"title":"Three","status":"canceled","revision":1,"personRevision":1}
        ]);
        let result = done(
            wait_loop(
                &json!({"since": since, "seconds": 1}),
                || Ok(state(agents_after.clone(), tasks_after.clone())),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        let agents = result["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 2, "unchanged run a is left out: {agents:?}");
        assert!(agents.iter().all(|run| run["runId"] != "a"));
        assert!(agents.iter().any(|run| run["runId"] == "b" && run["report"] == "finished"));
        assert!(agents.iter().any(|run| run["runId"] == "c"));
        let tasks = result["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1, "only the person-changed task is returned: {tasks:?}");
        assert_eq!(tasks[0]["id"], 3);
        assert_eq!(tasks[0]["personRevision"], 1);
    }

    #[test]
    fn a_first_wait_without_a_cursor_gives_all_current_items_on_a_change() {
        let before = state(
            json!([
                {"runId":"a","name":"a","revision":1,"report":null,"complete":false,"status":"running"},
                {"runId":"b","name":"b","revision":1,"report":null,"complete":false,"status":"running"}
            ]),
            task("in_progress", 2, 0),
        );
        let after_agents = json!([
            {"runId":"a","name":"a","revision":2,"report":"finished","complete":true,"status":"done"},
            {"runId":"b","name":"b","revision":1,"report":"working","complete":false,"status":"running"}
        ]);
        let after = state(after_agents.clone(), task("in_progress", 2, 0));
        let result = done(
            wait_loop(
                &json!({"seconds": 1}),
                steps(vec![before, after]),
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true);
        assert_eq!(result["agents"], after_agents, "without a cursor every current run is shown");
        assert_eq!(result["tasks"][0]["id"], 3, "without a cursor every listed task is shown");
        let cursor = result["cursor"].as_str().unwrap().to_string();
        assert!(cursor.contains("\"a\""));
        assert!(!cursor.contains("[3,0]"));
    }

    #[test]
    fn a_wait_after_a_new_proposal_holds_although_another_worker_is_complete() {
        let agents = json!([{"runId":"r","name":"w","revision":1,"report":"done","complete":true,"status":"complete"}]);
        let proposed = json!([{"id":4,"status":"needs_you","stored":"planned","proposed":true,"runs":[]}]);
        let slept = Cell::new(0);
        let result = done(
            wait_loop(
                &json!({}),
                || Ok(state(agents.clone(), proposed.clone())),
                |millis| {
                    slept.set(slept.get() + millis);
                    None
                },
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false);
        assert_eq!(slept.get(), 50_000, "the default stays under a 60 second tool limit");
    }

    #[test]
    fn slow_answers_count_as_waiting_time() {
        let calls = Cell::new(0);
        let result = done(
            wait_loop(
                &json!({"since": "[]", "seconds": 1}),
                || {
                    calls.set(calls.get() + 1);
                    std::thread::sleep(Duration::from_millis(1100));
                    Ok(state(json!([]), json!([])))
                },
                |_| None,
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], false);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_wait_reads_a_list_without_workers_as_empty() {
        let hint = json!({"workers":[],"next":"You have no worker."});
        let state = wait_state(&mut false, |_| Ok(hint.clone())).unwrap();
        assert_eq!(state.agents, json!([]));
    }

    #[test]
    fn wait_ends_with_the_error_of_a_refused_agent_list() {
        let error = wait_loop(
            &json!({"since": "c", "seconds": 5}),
            || Err(CliError::new("stale_context", "not a worker", EXIT_REQUEST)),
            |_| None,
        )
        .unwrap_err();
        assert_eq!(error.code, "stale_context");
        for seconds in [0, 601] {
            assert!(wait_loop(
                &json!({"seconds": seconds}),
                || Ok(state(json!([]), json!([]))),
                |_| None
            )
            .is_err());
        }
    }

    #[test]
    fn wait_stops_at_once_when_the_caller_cancels_or_closes() {
        let calls = Cell::new(0);
        let since = cursor_of(&run("working"), &json!([]));
        for stop in [WaitStop::Cancelled, WaitStop::Closed] {
            let outcome = wait_loop(
                &json!({"since": since, "seconds": 50}),
                || {
                    calls.set(calls.get() + 1);
                    Ok(state(run("working"), json!([])))
                },
                |_| Some(stop),
            )
            .unwrap();
            assert!(matches!(outcome, WaitOutcome::Stopped(value) if value == stop));
        }
        assert_eq!(calls.get(), 2);
    }
}

#[cfg(test)]
mod cli_call_tests {
    use super::*;

    fn words(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn cli_verbs_are_recognised_but_a_folder_named_agent_still_opens() {
        for verb in [
            vec!["agent", "list"],
            vec!["task", "report"],
            vec!["hook", "codex", "turn"],
            vec!["mcp"],
        ] {
            assert!(cli_call(&words(&verb)), "{verb:?}");
        }
        for values in [
            vec!["mcp", "extra"],
            vec!["agent"],
            vec!["task"],
            vec!["role", "list"],
            vec!["skill", "read"],
            vec!["."],
            vec!["file"],
            vec!["work", "list"],
        ] {
            assert!(!cli_call(&words(&values)), "{values:?}");
        }

        let temp = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(temp.path().join("agent")).expect("agent folder");
        std::fs::create_dir(temp.path().join("task")).expect("task folder");
        assert!(!cli_call_in(&words(&["agent", "bogus"]), temp.path()));
        assert!(!cli_call_in(&words(&["task", "bogus"]), temp.path()));
        assert!(cli_call_in(&words(&["agent", "list"]), temp.path()));
        assert!(cli_call_in(&words(&["task", "report"]), temp.path()));
        assert!(!cli_call_in(&words(&["agent"]), temp.path()));
    }

    #[test]
    fn a_stale_task_update_keeps_the_current_task_in_the_cli_error_output() {
        let message = "task 3 is at revision 6, status in_progress";
        let error = CliError::new("stale_context", message, EXIT_REQUEST);
        let line = failure_line(
            words(&["task", "update", "--task", "3", "--revision", "5", "--status", "waiting"]),
            &error,
        );
        let parsed: Value = serde_json::from_str(&line).expect("agent errors are JSON");
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["error"]["code"], "stale_context");
        assert_eq!(parsed["error"]["message"], message);
    }

    #[test]
    fn cli_code_is_the_exit_code_as_a_number() {
        assert_eq!(cli_code(words(&["--version"])), 0);
        assert_eq!(cli_code(words(&["agent", "bogus"])), EXIT_USAGE);
        assert_eq!(cli_code(words(&["ping", "--wat"])), EXIT_USAGE);
    }
}

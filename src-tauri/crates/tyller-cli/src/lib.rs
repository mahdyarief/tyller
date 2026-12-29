mod args;
mod connection;
mod wait;

use std::env;
use std::ffi::OsString;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{json, Value};
use tyller_control_protocol::{
    CallerContext, ControlRequest, METHOD_CAPABILITIES, METHOD_IDENTIFY, METHOD_OPEN, METHOD_PING,
    PROTOCOL_VERSION,
};
#[cfg(test)]
use tyller_control_protocol::{
    ControlDescriptor, ControlResponse, MAX_MESSAGE_BYTES, METHOD_REMOTE_ASSIGN,
    METHOD_REMOTE_INVENTORY, SERVER_RESPONSE_ID,
};

use args::{extract_json_flag, parse_args};
pub use connection::process_is_alive;
use connection::{
    connect_control, load_endpoint, parse_loopback_address, read_response, send_request,
    validate_endpoint, write_request,
};
use tyller_sdk::request_id;
use wait::{
    all_tasks, wait_command, wait_error, wait_loop, wait_state, WaitOutcome, WaitState, WaitStop,
};
#[cfg(test)]
use wait::{cursor_of, Snapshot};

mod agent_cli;
pub mod askpass;
mod help;
pub mod hook;
mod mcp;
mod next;
mod public;
pub mod serve;
// Trusted profile-specific app resolution is supplied by the integrator
// (deliverable 5); until that file lands this declaration is the exact
// seam I fills. `pub(crate)` keeps the resolver off the public API.
pub(crate) mod solid_app;

const PREVIEW_GUIDE: &str = "For a mind map, write <name>.mm.md as a Markdown outline with one # title and nested headings or lists for branches (up to 500 nodes and 100,000 characters). For a Mermaid diagram, write <name>.mmd. Then call show_preview with the file path or run `tyller preview <file>`.";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(7);
const EXIT_USAGE: u8 = 2;
const EXIT_UNAVAILABLE: u8 = 3;
const EXIT_PROTOCOL: u8 = 4;
const EXIT_REQUEST: u8 = 5;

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
    if env::var_os(tyller_control_protocol::askpass::ENV_ASKPASS).is_some_and(|value| value == "1")
    {
        return askpass::main(&args);
    }
    ExitCode::from(cli_code(args))
}

/// The command `help ...` or a `--help` asks about. Agent and task commands
/// look for `--help` themselves, as it may also be a value there.
fn help_wanted(args: &[OsString]) -> Option<String> {
    let words: Vec<_> = args
        .iter()
        .map_while(|arg| arg.to_str())
        .take_while(|arg| *arg != "--")
        .collect();
    let (first, rest) = words.split_first()?;
    if *first == "help" {
        return (!rest.is_empty() && !rest.contains(&"--json")).then(|| rest.join(" "));
    }
    let asks = rest.iter().any(|arg| agent_cli::is_help(arg));
    (asks && !CLI_GROUPS.contains(first)).then(|| {
        let two = format!("{first} {}", rest[0]);
        if help::forms(&two).next().is_some() {
            two
        } else {
            (*first).to_owned()
        }
    })
}

fn run(args: Vec<OsString>) -> Result<(), CliError> {
    if let Some(command) = help_wanted(&args) {
        print!("{}", help::text(&command));
        return Ok(());
    }
    if is_agent_command(&args) {
        let words = args
            .into_iter()
            .map(|arg| arg.into_string().map_err(|_| usage_error("Expected UTF-8")))
            .collect::<Result<Vec<_>, _>>()?;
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
        return public::run(&op, params, true).map_err(|mut error| {
            // Tyller names the field, the caller typed the option.
            if op == "agent_spawn" && error.message.starts_with("provider is required") {
                error.message.insert_str(0, "--");
            }
            error
        });
    }
    if args.first().is_some_and(|arg| arg == "mcp") {
        if args.len() != 1 {
            return Err(usage_error("Usage: tyller mcp"));
        }
        return mcp::run().map_err(io_error);
    }
    // P2-D: --remote-serve is parsed before normal launch routing and
    // hands off to the verified Solid app; never auto-starts otherwise.
    if let Some(opts) =
        serve::parse_serve_args(args.iter()).map_err(|e| CliError::new("usage", e, EXIT_USAGE))?
    {
        let status = serve::run_serve_resolved(&opts)
            .map_err(|e| CliError::new("io", e.to_string(), EXIT_UNAVAILABLE))?;
        if !status.success() {
            return Err(CliError::new(
                "io",
                "Solid app exited unsuccessfully",
                EXIT_UNAVAILABLE,
            ));
        }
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

/// Agent commands print JSON without a flag, so their refusals keep the code too.
fn failure_line(mut args: Vec<OsString>, error: &CliError) -> String {
    if extract_json_flag(&mut args) || is_agent_command(&args) {
        json!({ "ok": false, "error": { "code": error.code, "message": error.message } })
            .to_string()
    } else {
        format!("tyller: {}", error.message)
    }
}

fn is_agent_command(args: &[OsString]) -> bool {
    args.len() >= 2 && matches!(args[0].to_str(), Some("agent" | "task"))
}

fn usage_error(message: impl Into<String>) -> CliError {
    CliError::new("usage", message, EXIT_USAGE)
}

fn io_error(error: std::io::Error) -> CliError {
    CliError::new(
        "io_error",
        format!("control connection failed: {error}"),
        EXIT_UNAVAILABLE,
    )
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
#[path = "tests/wait.rs"]
mod wait_tests;

#[cfg(test)]
#[path = "tests/cli_call.rs"]
mod cli_call_tests;

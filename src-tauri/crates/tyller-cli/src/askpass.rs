//! `tyller-cli` as OpenSSH's `SSH_ASKPASS` program. Tyller starts `ssh` with
//! `TYLLER_SSH_ASKPASS=1`, its control endpoint and a token for this one
//! connection; `ssh` runs this with its prompt as the argument. The answer
//! goes to stdout, the only place `ssh` reads it from; it is never logged.
//! A dismissed dialog, or any failure, exits 1: `ssh` reads that as no
//! answer and stops asking.

use std::ffi::OsString;
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::process::ExitCode;
use std::time::Duration;

use tyller_control_protocol::askpass::{
    AskpassAnswer, AskpassParams, ASKPASS_WAIT, CANCELLED, METHOD_ASKPASS,
};
use tyller_control_protocol::{
    CallerContext, ControlDescriptor, ControlRequest, ControlResponse, PROTOCOL_VERSION,
};

use crate::{
    io_error, parse_loopback_address, read_response, request_id, validate_endpoint, write_request,
    CliError,
};

const CONNECT: Duration = Duration::from_secs(2);
/// Past the user's time, so the app's own timeout answer arrives first.
const SLACK: Duration = Duration::from_secs(15);

pub fn main(args: &[OsString]) -> ExitCode {
    let code = run(
        args,
        |name| std::env::var(name).ok(),
        send,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    );
    ExitCode::from(code)
}

pub(crate) fn run(
    args: &[OsString],
    lookup: impl Fn(&str) -> Option<String>,
    send: impl FnOnce(&str, &ControlRequest) -> Result<ControlResponse, CliError>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    match ask(args, &lookup, send) {
        Ok(Reply::Text(answer)) => {
            let written = out
                .write_all(answer.as_bytes())
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush());
            u8::from(written.is_err())
        }
        Ok(Reply::Exit(code)) => code,
        Err(error) => {
            if error.code != CANCELLED {
                let _ = writeln!(err, "tyller askpass: {}", error.message);
            }
            1
        }
    }
}

enum Reply {
    Text(String),
    Exit(u8),
}

fn ask(
    args: &[OsString],
    lookup: &impl Fn(&str) -> Option<String>,
    send: impl FnOnce(&str, &ControlRequest) -> Result<ControlResponse, CliError>,
) -> Result<Reply, CliError> {
    // Only the endpoint Tyller gave this `ssh`; never the descriptor file,
    // which would let any `ssh` ask through whichever Tyller is running.
    let (Some(address), Some(token)) = (
        lookup("TYLLER_CONTROL_ADDR"),
        lookup("TYLLER_CONTROL_TOKEN"),
    ) else {
        return Err(CliError::new(
            "invalid_environment",
            "TYLLER_CONTROL_ADDR and TYLLER_CONTROL_TOKEN are not set",
            1,
        ));
    };
    let endpoint = validate_endpoint(
        ControlDescriptor {
            protocol: PROTOCOL_VERSION,
            address,
            token,
            pid: 0,
            app_version: String::new(),
        },
        false,
    )?;
    let prompt = args
        .iter()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let hint = lookup("SSH_ASKPASS_PROMPT").filter(|hint| !hint.is_empty());
    let confirm = hint.as_deref() == Some("confirm");
    let notice = hint.as_deref() == Some("none");
    let params = AskpassParams { prompt, hint };
    let request = ControlRequest {
        protocol: PROTOCOL_VERSION,
        id: request_id(),
        token: endpoint.token,
        method: METHOD_ASKPASS.to_string(),
        params: serde_json::to_value(params).expect("askpass params serialize"),
        caller: CallerContext::default(),
    };
    let response = send(&endpoint.address, &request)?;
    if !response.ok {
        let error = response.error.unwrap_or_else(|| {
            tyller_control_protocol::ControlError::new(
                "request_failed",
                "Tyller refused the question",
            )
        });
        return Err(CliError::new(error.code, error.message, 1));
    }
    let answer: AskpassAnswer = serde_json::from_value(response.result.unwrap_or_default())
        .map_err(|_| CliError::new("invalid_response", "Tyller returned no answer", 1))?;
    if confirm {
        return Ok(Reply::Exit(u8::from(!answer.confirmed)));
    }
    if notice {
        return Ok(Reply::Exit(0));
    }
    Ok(Reply::Text(answer.answer))
}

fn send(address: &str, request: &ControlRequest) -> Result<ControlResponse, CliError> {
    let address = parse_loopback_address(address)?;
    let mut stream = TcpStream::connect_timeout(&address, CONNECT).map_err(io_error)?;
    stream.set_write_timeout(Some(CONNECT)).ok();
    stream.set_read_timeout(Some(ASKPASS_WAIT + SLACK)).ok();
    write_request(&mut stream, request)?;
    read_response(&mut BufReader::new(stream), request)
}

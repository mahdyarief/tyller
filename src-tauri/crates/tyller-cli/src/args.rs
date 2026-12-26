//! Parses the command line.

use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::json;
use tyller_control_protocol::{
    OpenParams, METHOD_CAPABILITIES, METHOD_IDENTIFY, METHOD_OPEN, METHOD_PING,
    METHOD_REMOTE_ASSIGN, METHOD_REMOTE_INVENTORY,
};

use super::{public, usage_error, Action, CliError, Config, EXIT_PROTOCOL, EXIT_USAGE};

pub(super) fn parse_args(mut args: Vec<OsString>) -> Result<Config, CliError> {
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
        Some("terminals") => request_without_params(args, "list_terminals")?,
        Some("selection") => request_without_params(args, "get_selection")?,
        Some("notify") => public::parse("notify", args)?,
        Some("layout") => public::parse("manage_layout", args)?,
        Some("context") => request_without_params(args, "get_context")?,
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

pub(super) fn extract_json_flag(args: &mut Vec<OsString>) -> bool {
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
        _ => Err(usage_error(
            "unknown remote command; expected inventory or assign",
        )),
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
    let expected_epoch = epoch.ok_or_else(|| usage_error("remote assign requires --epoch N"))?;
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

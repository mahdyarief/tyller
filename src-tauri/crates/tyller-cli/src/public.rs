use super::*;
use tyller_sdk::Client;

pub(super) fn parse(method: &'static str, args: Vec<OsString>) -> Result<Action, CliError> {
    let mut args = args
        .into_iter()
        .map(|arg| arg.into_string().map_err(|_| usage_error("Expected UTF-8")))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter();
    let mut params = json!({});
    if matches!(method, "notify" | "manage_layout") {
        let first = args.next().ok_or_else(|| usage_error("Missing argument"))?;
        if method == "notify" {
            params["message"] = json!(first)
        } else {
            let field = if first == "resize" {
                "percent"
            } else {
                "tabId"
            };
            params["action"] = json!(first);
            if let Some(n) = args.next() {
                params[field] = json!(n
                    .parse::<u32>()
                    .map_err(|_| usage_error("Expected a number"))?)
            }
        }
        if args.next().is_some() {
            return Err(usage_error("Too many arguments"));
        }
        tyller_control_protocol::public::validate(method, params.clone()).map_err(usage_error)?;
        return Ok(Action::Request { method, params });
    }
    let mut literal = false;
    while let Some(arg) = args.next() {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if !literal && arg.starts_with('-') {
            let (key, value) = match (method, arg.as_str()) {
                ("get_diagnostics", "--revision" | "--offset") | ("open_file", "--line") => {
                    let value = args
                        .next()
                        .and_then(|s| s.parse::<u32>().ok())
                        .ok_or_else(|| usage_error("Expected an integer"))?;
                    (&arg[2..], json!(value))
                }
                ("show_preview", "--mode") => (
                    "mode",
                    json!(args
                        .next()
                        .ok_or_else(|| usage_error("Expected preview or split"))?),
                ),
                ("show_preview", "--beside") => ("beside", json!(true)),
                ("show_diff", "--staged") => ("staged", json!(true)),
                ("open_file" | "show_preview" | "show_diff", "--focus" | "--no-focus") => {
                    ("focus", json!(arg == "--focus"))
                }
                _ => return Err(usage_error("Unexpected option")),
            };
            if params.get(key).is_some() {
                return Err(usage_error("Repeated option"));
            }
            params[key] = value;
        } else {
            if params.get("path").is_some() || arg.is_empty() {
                return Err(usage_error("Expected one file"));
            }
            let path = std::path::absolute(arg).map_err(io_error)?;
            params["path"] = json!(path.to_str().ok_or_else(|| usage_error("Expected UTF-8"))?);
        }
    }
    tyller_control_protocol::public::validate(method, params.clone()).map_err(usage_error)?;
    Ok(Action::Request { method, params })
}

pub(super) fn run(method: &str, params: Value, as_json: bool) -> Result<(), CliError> {
    let client = Client::connect().map_err(wait_error)?;
    let mut result = if method == "task_list" && params["after"].is_null() {
        all_tasks(|args| client.call(method, args))
    } else {
        client.call(method, params)
    }
    .map_err(wait_error)?;
    let next = next::after_call(method, &result, || {
        let mut tasks_offered = client.operations().iter().any(|op| op == "task_list");
        wait_state(&mut tasks_offered, |op, args| client.call(op, args)).ok()
    });
    next::add(next::Way::Cli, &mut result, next);
    print_result(method, result, as_json);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_args() {
        let Action::Request { params, .. } = parse(
            "show_preview",
            ["a b.mmd", "--mode", "split", "--beside", "--no-focus"]
                .map(OsString::from)
                .into(),
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(params["mode"], "split");
        assert_eq!(params["focus"], false);
        assert!(PathBuf::from(params["path"].as_str().unwrap()).is_absolute());
        assert!(parse(
            "get_diagnostics",
            ["file", "--focus"].map(OsString::from).into()
        )
        .is_err());
    }
}

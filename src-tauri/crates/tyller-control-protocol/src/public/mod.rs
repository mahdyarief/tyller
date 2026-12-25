//! Strict validation of the public terminal operations exposed to MCP callers.
//!
//! Every operation accepts only its documented fields and returns the args
//! with defaults filled in. Anything else, including transport metadata such
//! as `origin`, `pane` or `token`, is rejected as `invalid_params`.

use serde_json::{json, Map, Value};

pub mod agents;
pub const OPS: &[&str] = &[
    "get_context",
    "get_selection",
    "notify",
    "list_terminals",
    "manage_layout",
    "show_diff",
    "open_file",
    "show_preview",
    "get_diagnostics",
];

const MAX_PATH_BYTES: usize = 4096;

fn invalid(message: impl Into<String>) -> String {
    format!("invalid_params: {}", message.into())
}

pub fn validate(op: &str, args: Value) -> Result<Value, String> {
    if agents::AGENT_OPS.contains(&op) {
        return agents::validate(op, args);
    }
    if !OPS.contains(&op) {
        return Err(format!("unsupported: {op}"));
    }
    let obj = args
        .as_object()
        .ok_or_else(|| invalid("args must be an object"))?;
    match op {
        "notify" => {
            no_extra_fields(obj, &["message"])?;
            let text = obj
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| {
                    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
                })
                .ok_or_else(|| invalid("expected a short status"))?;
            Ok(json!({"message":text}))
        }
        "manage_layout" => {
            no_extra_fields(obj, &["action", "tabId", "percent"])?;
            let action = obj
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("missing action"))?;
            let tab = opt_positive_u32(obj, "tabId")?;
            let percent = opt_positive_u32(obj, "percent")?;
            match (action, tab, percent) {
                ("split" | "focus", Some(_), None)
                | ("restore", None, None)
                | ("resize", None, Some(20..=80)) => Ok(args),
                _ => Err(invalid("invalid layout parameters")),
            }
        }
        "get_context" | "get_selection" | "list_terminals" => {
            no_extra_fields(obj, &[])?;
            Ok(Value::Object(Map::new()))
        }
        "show_diff" => {
            no_extra_fields(obj, &["path", "staged", "focus"])?;
            Ok(
                json!({"path":path_field(obj,"path")?, "staged":opt_bool(obj,"staged",false)?, "focus":opt_bool(obj,"focus",false)?}),
            )
        }
        "open_file" => {
            no_extra_fields(obj, &["path", "line", "column", "focus"])?;
            let path = path_field(obj, "path")?;
            let line = opt_positive_u32(obj, "line")?;
            let column = opt_positive_u32(obj, "column")?;
            let focus = opt_bool(obj, "focus", false)?;
            let mut out = Map::new();
            out.insert("path".to_string(), Value::String(path));
            if let Some(line) = line {
                out.insert("line".to_string(), Value::from(line));
            }
            if let Some(column) = column {
                out.insert("column".to_string(), Value::from(column));
            }
            out.insert("focus".to_string(), Value::Bool(focus));
            Ok(Value::Object(out))
        }
        "show_preview" => {
            no_extra_fields(obj, &["path", "mode", "beside", "focus"])?;
            let path = path_field(obj, "path")?;
            let mode = match obj.get("mode") {
                None => "preview",
                Some(Value::String(mode)) if mode == "preview" || mode == "split" => mode.as_str(),
                Some(_) => return Err(invalid("mode must be preview or split")),
            };
            let beside = opt_bool(obj, "beside", true)?;
            let focus = opt_bool(obj, "focus", false)?;
            Ok(json!({
                "path": path,
                "mode": mode,
                "beside": beside,
                "focus": focus,
            }))
        }
        "get_diagnostics" => {
            no_extra_fields(obj, &["path", "offset", "revision"])?;
            let path = path_field(obj, "path")?;
            let offset = opt_u32(obj, "offset")?.unwrap_or(0);
            let revision = opt_u32(obj, "revision")?;
            if offset > 0 && revision.is_none() {
                return Err(invalid(
                    "revision is required when offset is greater than 0",
                ));
            }
            let mut out = Map::new();
            out.insert("path".to_string(), Value::String(path));
            out.insert("offset".to_string(), Value::from(offset));
            if let Some(revision) = revision {
                out.insert("revision".to_string(), Value::from(revision));
            }
            Ok(Value::Object(out))
        }
        _ => unreachable!("OPS covers every handled operation"),
    }
}

fn no_extra_fields(obj: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(format!("unexpected field: {key}")));
        }
    }
    Ok(())
}

fn path_field(obj: &Map<String, Value>, key: &str) -> Result<String, String> {
    let value = obj
        .get(key)
        .ok_or_else(|| invalid(format!("{key} is required")))?;
    let path = value
        .as_str()
        .ok_or_else(|| invalid(format!("{key} must be a string")))?;
    if path.trim().is_empty() {
        return Err(invalid(format!("{key} must not be blank")));
    }
    if path.contains('\0') {
        return Err(invalid(format!("{key} must not contain NUL")));
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(invalid(format!("{key} exceeds {MAX_PATH_BYTES} bytes")));
    }
    Ok(path.to_string())
}

fn opt_u32(obj: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| invalid(format!("{key} must be a u32"))),
    }
}

fn opt_positive_u32(obj: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match opt_u32(obj, key)? {
        Some(0) => Err(invalid(format!("{key} must be greater than 0"))),
        other => Ok(other),
    }
}

fn opt_bool(obj: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match obj.get(key) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(format!("{key} must be a boolean"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_notification_are_strict() {
        assert!(validate("manage_layout", json!({"action":"split","tabId":1})).is_ok());
        assert!(validate("manage_layout", json!({"action":"resize","percent":10})).is_err());
        assert!(validate("manage_layout", json!({"action":"close","tabId":1})).is_err());
        assert!(validate("notify", json!({"message":"bad\ntext"})).is_err());
        assert!(validate("get_selection", json!({"approved":true})).is_err());
    }
    #[test]
    fn ops_lists_the_public_operations() {
        assert_eq!(
            OPS,
            &[
                "get_context",
                "get_selection",
                "notify",
                "list_terminals",
                "manage_layout",
                "show_diff",
                "open_file",
                "show_preview",
                "get_diagnostics"
            ][..]
        );
    }

    #[test]
    fn unknown_operations_are_unsupported() {
        let err = validate("run_command", json!({})).unwrap_err();
        assert!(err.starts_with("unsupported:"), "{err}");
    }

    #[test]
    fn non_object_args_are_invalid_params() {
        for op in OPS {
            let err = validate(op, json!(null)).unwrap_err();
            assert!(err.starts_with("invalid_params:"), "{op}: {err}");
        }
    }

    #[test]
    fn get_context_accepts_only_an_empty_object() {
        assert_eq!(validate("get_context", json!({})).unwrap(), json!({}));
        for extra in ["origin", "pane", "token", "path"] {
            let mut args = Map::new();
            args.insert(extra.to_string(), json!(1));
            let err = validate("get_context", Value::Object(args)).unwrap_err();
            assert!(err.starts_with("invalid_params:"), "{extra}: {err}");
        }
    }

    #[test]
    fn open_file_normalizes_defaults() {
        assert_eq!(
            validate("open_file", json!({"path": "/tmp/a.rs"})).unwrap(),
            json!({"path": "/tmp/a.rs", "focus": false})
        );
        assert_eq!(
            validate(
                "open_file",
                json!({"path": "/tmp/a.rs", "line": 3, "column": 7, "focus": true})
            )
            .unwrap(),
            json!({"path": "/tmp/a.rs", "line": 3, "column": 7, "focus": true})
        );
    }

    #[test]
    fn open_file_rejects_invalid_fields() {
        let cases = [
            json!({}),
            json!({"path": ""}),
            json!({"path": "   "}),
            json!({"path": "a\0b"}),
            json!({"path": "a".repeat(4097)}),
            json!({"path": "a", "line": 0}),
            json!({"path": "a", "line": -1}),
            json!({"path": "a", "line": 1.5}),
            json!({"path": "a", "line": "1"}),
            json!({"path": "a", "column": 0}),
            json!({"path": "a", "column": u64::from(u32::MAX) + 1}),
            json!({"path": "a", "focus": "yes"}),
            json!({"path": "a", "token": "secret"}),
            json!({"path": "a", "origin": "remote"}),
            json!({"path": "a", "pane": 1}),
            json!({"path": 1}),
        ];
        for case in cases {
            let err = validate("open_file", case.clone()).unwrap_err();
            assert!(err.starts_with("invalid_params:"), "{case}: {err}");
        }
    }

    #[test]
    fn open_file_accepts_path_at_the_byte_limit() {
        let path = "a".repeat(4096);
        assert_eq!(
            validate("open_file", json!({"path": path})).unwrap(),
            json!({"path": path, "focus": false})
        );
    }

    #[test]
    fn show_preview_normalizes_defaults() {
        assert_eq!(
            validate("show_preview", json!({"path": "/tmp/a.md"})).unwrap(),
            json!({"path": "/tmp/a.md", "mode": "preview", "beside": true, "focus": false})
        );
        assert_eq!(
            validate(
                "show_preview",
                json!({"path": "/tmp/a.md", "mode": "split", "beside": false, "focus": true})
            )
            .unwrap(),
            json!({"path": "/tmp/a.md", "mode": "split", "beside": false, "focus": true})
        );
    }

    #[test]
    fn show_preview_rejects_invalid_fields() {
        let cases = [
            json!({}),
            json!({"path": " "}),
            json!({"path": "a", "mode": "window"}),
            json!({"path": "a", "mode": 1}),
            json!({"path": "a", "beside": 1}),
            json!({"path": "a", "focus": "true"}),
            json!({"path": "a", "token": "secret"}),
            json!({"path": "a", "revision": 1}),
        ];
        for case in cases {
            let err = validate("show_preview", case.clone()).unwrap_err();
            assert!(err.starts_with("invalid_params:"), "{case}: {err}");
        }
    }

    #[test]
    fn get_diagnostics_defaults_and_revision_rule() {
        assert_eq!(
            validate("get_diagnostics", json!({"path": "/tmp/a.rs"})).unwrap(),
            json!({"path": "/tmp/a.rs", "offset": 0})
        );
        assert_eq!(
            validate(
                "get_diagnostics",
                json!({"path": "/tmp/a.rs", "offset": 0, "revision": 4})
            )
            .unwrap(),
            json!({"path": "/tmp/a.rs", "offset": 0, "revision": 4})
        );
        assert_eq!(
            validate(
                "get_diagnostics",
                json!({"path": "/tmp/a.rs", "offset": 5, "revision": 0})
            )
            .unwrap(),
            json!({"path": "/tmp/a.rs", "offset": 5, "revision": 0})
        );
        let err =
            validate("get_diagnostics", json!({"path": "/tmp/a.rs", "offset": 1})).unwrap_err();
        assert!(err.starts_with("invalid_params:"), "{err}");
    }

    #[test]
    fn get_diagnostics_rejects_invalid_fields() {
        let cases = [
            json!({}),
            json!({"path": ""}),
            json!({"path": "a\0b"}),
            json!({"path": "a".repeat(4097)}),
            json!({"path": "a", "offset": -1}),
            json!({"path": "a", "offset": 1.5}),
            json!({"path": "a", "offset": u64::from(u32::MAX) + 1, "revision": 1}),
            json!({"path": "a", "offset": 1, "revision": "1"}),
            json!({"path": "a", "token": "secret"}),
            json!({"path": "a", "pane": 2}),
        ];
        for case in cases {
            let err = validate("get_diagnostics", case.clone()).unwrap_err();
            assert!(err.starts_with("invalid_params:"), "{case}: {err}");
        }
    }
}

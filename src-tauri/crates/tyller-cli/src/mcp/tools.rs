//! How the tools describe themselves.

use serde_json::{json, Value};

pub(super) fn annotations(op: &str) -> Option<Value> {
    match op {
        "get_context" | "list_terminals" | "get_diagnostics" => {
            Some(json!({ "readOnlyHint": true }))
        }
        _ => None,
    }
}

pub(super) fn description(op: &str) -> &'static str {
    match op {
        "file_read" => "Read an existing Space-relative text file (8 KiB excerpt). May need human approval.",
        "file_write" => "Replace an existing Space-relative text file with content. Never include secrets.",
        "recipe_run" => "Run a human-defined named recipe in an isolated read-only project copy. No command overrides.",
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

pub(super) fn schema(op: &str) -> Value {
    match op {
        "file_read" | "file_write" | "recipe_run" => {
            let key = if op == "recipe_run" { "name" } else { "path" };
            let mut s = json!({"type":"object","additionalProperties":false,"required":[key],"properties":{(key):{"type":"string","minLength":1,"maxLength":512},"task":{"type":"integer","minimum":1}}});
            if op == "file_write" {
                s["properties"]["content"] = json!({"type":"string","maxLength":32768});
                s["required"] = json!(["path", "content"]);
            }
            s
        }
        "notify" => {
            json!({"type":"object","properties":{"message":{"type":"string","maxLength":256}},"required":["message"],"additionalProperties":false})
        }
        "manage_layout" => {
            json!({"type":"object","properties":{"action":{"enum":["focus","split","resize","restore"]},"tabId":{"type":"integer","minimum":1},"percent":{"type":"integer","minimum":20,"maximum":80}},"required":["action"],"additionalProperties":false})
        }
        "get_context" | "get_selection" | "list_terminals" => json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false,
        }),
        "show_diff" => {
            json!({"type":"object","properties":{"path":{"type":"string"},"staged":{"type":"boolean"},"focus":{"type":"boolean"}},"additionalProperties":false,"required":["path"]})
        }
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

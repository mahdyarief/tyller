#[cfg(test)]
use std::path::{Path, PathBuf};

use serde::Serialize;
#[cfg(test)]
use serde_json::{json, Value};

#[cfg(test)]
use super::agent_json;

/// How an agent's config describes a hook, and which shell runs it on Windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Style {
    Claude,
    Codex,
    Gemini,
    Antigravity,
    CommandCode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dialect {
    Posix,
    Cmd,
    PowerShell,
}

struct EventSpec {
    event: &'static str,
    /// Seconds; Gemini's millisecond field is derived from it.
    timeout: Option<u32>,
    /// Observe-only events that never need to delay the agent.
    background: bool,
    /// Installed when true; a Tyller group for an unwanted event is removed.
    wanted: bool,
}

const fn event(event: &'static str) -> EventSpec {
    EventSpec {
        event,
        timeout: None,
        background: false,
        wanted: true,
    }
}

const fn background(event: &'static str) -> EventSpec {
    EventSpec {
        event,
        timeout: None,
        background: true,
        wanted: true,
    }
}

const fn timed(event: &'static str, timeout: u32) -> EventSpec {
    EventSpec {
        event,
        timeout: Some(timeout),
        background: false,
        wanted: true,
    }
}

impl EventSpec {
    /// Supported by the adapters but not installed until something consumes it.
    const fn off(mut self) -> Self {
        self.wanted = false;
        self
    }
}

struct AgentSpec {
    agent: &'static str,
    dir: &'static str,
    file: &'static str,
    style: Style,
    events: &'static [EventSpec],
}

/// Longer than the longest decision wait the CLI accepts plus its socket
/// slack, so Tyller always answers before the agent gives up on the hook.
const DECISION_HOOK_TIMEOUT: u32 = tyller_control_protocol::hook::MAX_DECISION_SECS + 60;

const AGENTS: &[AgentSpec] = &[
    AgentSpec {
        agent: "claude",
        dir: ".claude",
        file: "settings.json",
        style: Style::Claude,
        events: &[
            event("SessionStart"),
            event("UserPromptSubmit"),
            background("PreToolUse").off(),
            timed("PermissionRequest", DECISION_HOOK_TIMEOUT),
            background("PostToolUse").off(),
            background("PostToolUseFailure").off(),
            event("Notification"),
            event("Stop"),
            event("StopFailure").off(),
            event("SubagentStart").off(),
            event("SubagentStop").off(),
            timed("SessionEnd", 5),
        ],
    },
    AgentSpec {
        agent: "codex",
        dir: ".codex",
        file: "hooks.json",
        style: Style::Codex,
        events: &[
            event("SessionStart"),
            event("UserPromptSubmit"),
            background("PreToolUse").off(),
            timed("PermissionRequest", DECISION_HOOK_TIMEOUT),
            background("PostToolUse").off(),
            event("Stop"),
        ],
    },
    AgentSpec {
        agent: "gemini",
        dir: ".gemini",
        file: "settings.json",
        style: Style::Gemini,
        events: &[
            event("SessionStart"),
            event("BeforeAgent"),
            event("BeforeTool").off(),
            event("AfterTool").off(),
            event("Notification"),
            event("AfterAgent"),
            event("SessionEnd"),
        ],
    },
    AgentSpec {
        agent: "antigravity",
        dir: ".gemini/config",
        file: "hooks.json",
        style: Style::Antigravity,
        events: &[event("SessionStart"), event("PreInvocation"), event("Stop")],
    },
    AgentSpec {
        agent: "openclaude",
        dir: ".openclaude",
        file: "settings.json",
        style: Style::Claude,
        events: &[
            event("SessionStart"),
            event("UserPromptSubmit"),
            timed("PermissionRequest", DECISION_HOOK_TIMEOUT),
            event("Stop"),
            timed("SessionEnd", 5),
        ],
    },
    // It has no event for a sent prompt or a permission question, so only its
    // tool calls tell that it works. They are not in the background: a late one
    // would show a finished turn as working.
    AgentSpec {
        agent: "commandcode",
        dir: ".commandcode",
        file: "settings.json",
        style: Style::CommandCode,
        events: &[
            event("SessionStart"),
            event("PreToolUse"),
            event("PostToolUse"),
            event("Stop"),
        ],
    },
];

const PI_EXTENSION_DIR: &str = ".pi/agent/extensions";
const PI_EXTENSION_FILE: &str = "tyller-notifications.ts";
const PI_EXTENSION_FAMILY: &str = "tyller-pi-notifications-v";
struct PiHook {
    pi_event: &'static str,
    hook: &'static str,
    /// JavaScript object literal of payload fields, from the Pi event `e`.
    fields: &'static str,
    wanted: bool,
}

const PI_HOOKS: &[PiHook] = &[
    PiHook {
        pi_event: "session_start",
        hook: "SessionStart",
        fields: "{ source: e.reason }",
        wanted: true,
    },
    PiHook {
        pi_event: "before_agent_start",
        hook: "UserPromptSubmit",
        fields: "{ prompt: e.prompt }",
        wanted: true,
    },
    PiHook {
        pi_event: "tool_execution_start",
        hook: "PreToolUse",
        fields: "{ tool_name: e.toolName, tool_use_id: e.toolCallId, tool_input: e.args }",
        wanted: false,
    },
    PiHook {
        pi_event: "tool_execution_end",
        hook: "PostToolUse",
        fields: "{ tool_name: e.toolName, tool_use_id: e.toolCallId, is_error: e.isError }",
        wanted: false,
    },
    PiHook {
        pi_event: "agent_settled",
        hook: "Stop",
        fields: "{ aborted: e.aborted, last_assistant_message: takeMessage() }",
        wanted: true,
    },
    PiHook {
        pi_event: "session_shutdown",
        hook: "SessionEnd",
        fields: "{ reason: e.reason }",
        wanted: true,
    },
];

const PI_HEAD: &str = r#"// tyller-pi-notifications-v2
import { spawn } from "node:child_process";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

export default function (pi: ExtensionAPI) {
  const cli = process.env.TYLLER_CLI;
  if (!cli || !process.env.TYLLER_PANE_ID) return;

  const attempt = <T>(read: () => T): T | undefined => {
    try {
      return read();
    } catch {
      return undefined;
    }
  };

  const send = (event: string, ctx: any, extra: Record<string, unknown> = {}) => {
    attempt(() => {
      const child = spawn(cli, ["hook", "pi", event], {
        stdio: ["pipe", "ignore", "ignore"],
        windowsHide: true,
      });
      child.on("error", () => {});
      child.stdin.on("error", () => {});
      child.stdin.end(
        JSON.stringify({
          session_id: attempt(() => ctx.sessionManager.getSessionId()),
          transcript_path: attempt(() => ctx.sessionManager.getSessionFile()),
          cwd: ctx.cwd,
          ...extra,
        }),
      );
    });
  };

  let lastMessage: string | undefined;
  const takeMessage = () => {
    const text = lastMessage;
    lastMessage = undefined;
    return text;
  };

  pi.on("message_end", (e: any) => {
    const message = e.message;
    if (message?.role !== "assistant") return;
    const text = attempt(() =>
      (Array.isArray(message.content) ? message.content : [])
        .filter((part: any) => part?.type === "text")
        .map((part: any) => part.text)
        .join(""),
    );
    if (text) lastMessage = text;
  });

"#;

/// The Pi extension: one handler per wanted entry of `PI_HOOKS`.
fn pi_extension() -> String {
    let mut out = String::from(PI_HEAD);
    for hook in PI_HOOKS.iter().filter(|hook| hook.wanted) {
        out.push_str(&format!(
            "  pi.on(\"{}\", (e: any, ctx: any) => send(\"{}\", ctx, {}));\n",
            hook.pi_event, hook.hook, hook.fields
        ));
    }
    out.push_str("}\n");
    out
}

const OPENCODE_PLUGIN_DIR: &str = ".config/opencode/plugins/tyller-notifications";
const OPENCODE_TUI_FILE: &str = "tui.js";
const OPENCODE_FAMILY: &str = "tyller-opencode-notifications-v";
const OPENCODE_TUI: &str = include_str!("agent_opencode_tui.js");
/// opencode calls a local plugin without a server part broken, so this one has
/// an empty part beside `tui.js`.
const OPENCODE_SERVER_FILE: &str = "index.js";
const OPENCODE_SERVER: &str = "// tyller-opencode-notifications-v1\n\
    export default { id: \"tyller.notifications\", setup() {} };\n";

const KILO_PLUGIN_DIR: &str = ".config/kilo/tyller-notifications";
const KILO_FAMILY: &str = "tyller-kilo-notifications-v";
const KILO_TUI: &str = include_str!("agent_kilo_tui.js");
/// Kilo loads a terminal plugin only from a list in `tui.json` or `tui.jsonc`
/// and reads both. The second one, because Kilo moves a person's older settings
/// into `tui.json` only while that file does not exist.
const KILO_LIST_FILE: &str = "tui.jsonc";
const KILO_LIST_ENTRY: &str = "./tyller-notifications/tui.js";

/// What the same files and entries were called before the rename to Tyller:
/// (agent, old file from home, the family that marks it as ours).
const OLD_OWNED: [(&str, &str, &str); 5] = [
    (
        "pi",
        ".pi/agent/extensions/terax-notifications.ts",
        "terax-pi-notifications-v",
    ),
    (
        "opencode",
        ".config/opencode/plugins/terax-notifications/tui.js",
        "terax-opencode-notifications-v",
    ),
    (
        "opencode",
        ".config/opencode/plugins/terax-notifications/index.js",
        "terax-opencode-notifications-v",
    ),
    (
        "kilo",
        ".config/kilo/terax-notifications/tui.js",
        "terax-kilo-notifications-v",
    ),
    (
        "kilo",
        ".config/kilo/terax-notifications/index.js",
        "terax-kilo-notifications-v",
    ),
];
const OLD_KILO_LIST_ENTRY: &str = "./terax-notifications/tui.js";
/// Antigravity's top-level name for our hooks before the rename.
const OLD_ROOT: &str = "terax";
const OLD_CLI_VAR: &str = "TERAX_CLI";

/// Hook commands that older Tyller versions wrote (OSC markers, a CONOUT$
/// helper); recognised so an install migrates them.
const LEGACY_MARKERS: [&str; 3] = ["notify;Terax;", "terax;notify", "__terax_notify"];

#[derive(Serialize, Debug, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HooksPlan {
    pub agent: String,
    pub action: String,
    pub path: String,
    /// File contents now; `None` when the file does not exist.
    pub before: Option<String>,
    /// File contents after applying; `None` when the file would be removed.
    pub after: Option<String>,
    pub changed: bool,
}
#[tauri::command]
#[specta::specta]
pub async fn agent_enable_hooks(agent: String) -> Result<(), String> {
    super::fs::blocking(move || run_action(&agent, Action::Install)).await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_disable_hooks(agent: String) -> Result<(), String> {
    super::fs::blocking(move || run_action(&agent, Action::Uninstall)).await
}

/// What installing or removing would change, for a diff preview.
#[tauri::command]
#[specta::specta]
pub async fn agent_hooks_plan(agent: String, action: String) -> Result<HooksPlan, String> {
    let action = Action::parse(&action)?;
    super::fs::blocking(move || plan(&agent, action)).await
}

/// Applies a previewed plan; refused when the file changed after the preview.
#[tauri::command]
#[specta::specta]
pub async fn agent_hooks_apply(
    agent: String,
    action: String,
    before: Option<String>,
) -> Result<(), String> {
    let action = Action::parse(&action)?;
    super::fs::blocking(move || {
        let current = plan(&agent, action)?;
        if current.before != before {
            return Err(format!(
                "{} changed since the preview; review the new diff first",
                current.path
            ));
        }
        apply_plan(&current)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_hooks_status(agent: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || hooks_status(&agent))
        .await
        .unwrap_or(false)
}

/// True when every hook Tyller installs is present and current.
fn hooks_status(agent: &str) -> bool {
    plan(agent, Action::Install).is_ok_and(|plan| !plan.changed)
}

// The raw OSC 777 bytes older hooks emitted. Kept so an old Windows hook
// config still pointing at `__terax_notify` keeps working until it is migrated.
#[cfg(any(windows, test))]
fn conout_marker(agent: &str, event: &str) -> String {
    format!("\x1b]777;notify;Terax;{agent};{event}\x07")
}

#[cfg(windows)]
pub fn emit_conout_marker(agent: &str, event: &str) {
    use std::io::Write;
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};

    if std::env::var_os("TYLLER_TERMINAL").is_none() {
        return;
    }
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
    {
        let _ = f.write_all(conout_marker(agent, event).as_bytes());
    }
}

mod hooks;
mod plan;

pub(crate) use hooks::move_to_new_name;
use hooks::Action;
#[cfg(test)]
use hooks::{
    find, group_is_ours, hook_command, hook_group, json_after, move_to_new_name_in, pi_after,
};
pub(crate) use plan::turn_on_hooks;
#[cfg(test)]
pub(crate) use plan::turn_on_hooks_in;
use plan::{apply_plan, plan, run_action};
#[cfg(test)]
use plan::{config_path, plan_at, plan_in, read_existing};
#[cfg(all(test, unix))]
use plan::{create_temp, write_atomic};

#[cfg(test)]
#[path = "tests/agent.rs"]
mod tests;

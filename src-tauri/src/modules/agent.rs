use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{json, Value};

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
    ("pi", ".pi/agent/extensions/terax-notifications.ts", "terax-pi-notifications-v"),
    ("opencode", ".config/opencode/plugins/terax-notifications/tui.js", "terax-opencode-notifications-v"),
    ("opencode", ".config/opencode/plugins/terax-notifications/index.js", "terax-opencode-notifications-v"),
    ("kilo", ".config/kilo/terax-notifications/tui.js", "terax-kilo-notifications-v"),
    ("kilo", ".config/kilo/terax-notifications/index.js", "terax-kilo-notifications-v"),
];
const OLD_KILO_LIST_ENTRY: &str = "./terax-notifications/tui.js";
/// Antigravity's top-level name for our hooks before the rename.
const OLD_ROOT: &str = "terax";
const OLD_CLI_VAR: &str = "TERAX_CLI";

/// Hook commands that older Tyller versions wrote (OSC markers, a CONOUT$
/// helper); recognised so an install migrates them.
const LEGACY_MARKERS: [&str; 3] = ["notify;Terax;", "terax;notify", "__terax_notify"];

fn find(agent: &str) -> Result<&'static AgentSpec, String> {
    AGENTS
        .iter()
        .find(|s| s.agent == agent)
        .ok_or_else(|| format!("unknown agent {agent}"))
}

fn shell_for(style: Style, windows: bool) -> Dialect {
    match (style, windows) {
        (_, false) => Dialect::Posix,
        (Style::Claude, true) => Dialect::PowerShell,
        (Style::Codex | Style::Gemini | Style::Antigravity | Style::CommandCode, true) => Dialect::Cmd,
    }
}

/// Runs the CLI Tyller exposes through `TYLLER_CLI`, and prints an empty JSON
/// object where there is none (outside Tyller, or a stale path) because some
/// agents reject an empty stdout. No user data is interpolated.
fn hook_command(dialect: Dialect, agent: &str, event: &str) -> String {
    match dialect {
        Dialect::Posix => {
            format!(r#"[ -n "$TYLLER_CLI" ] && "$TYLLER_CLI" hook {agent} {event} || printf '{{}}'"#)
        }
        Dialect::Cmd => {
            format!(r#"if defined TYLLER_CLI ("%TYLLER_CLI%" hook {agent} {event}) else (echo {{}})"#)
        }
        Dialect::PowerShell => format!(
            r#"if ($env:TYLLER_CLI) {{ & $env:TYLLER_CLI hook {agent} {event} }} else {{ '{{}}' }}"#
        ),
    }
}

fn hook_group(spec: &AgentSpec, event: &EventSpec, windows: bool) -> Value {
    let command = hook_command(shell_for(spec.style, windows), spec.agent, event.event);
    let mut hook = json!({ "type": "command", "command": command });
    match spec.style {
        Style::Claude => {
            if windows {
                hook["shell"] = json!("powershell");
            }
            if let Some(timeout) = event.timeout {
                hook["timeout"] = json!(timeout);
            }
            if event.background {
                hook["async"] = json!(true);
            }
        }
        Style::Codex => {
            if windows {
                hook["commandWindows"] = hook["command"].clone();
            }
            if let Some(timeout) = event.timeout {
                hook["timeout"] = json!(timeout);
            }
            // Codex starts each hook through the login shell, which is too
            // slow to sit in front of every tool call.
            if event.background {
                hook["async"] = json!(true);
            }
        }
        Style::Gemini => {
            hook["name"] = json!("tyller");
            if let Some(timeout) = event.timeout {
                hook["timeout"] = json!(u64::from(timeout) * 1000);
            }
        }
        Style::CommandCode => {}
        // Its lifecycle events list the commands without a matcher group.
        Style::Antigravity => return hook,
    }
    let mut group = json!({ "hooks": [hook] });
    if spec.style == Style::Gemini {
        group["matcher"] = json!("*");
    }
    if spec.style == Style::CommandCode && event.event.ends_with("ToolUse") {
        group["matcher"] = json!(".*");
    }
    group
}

fn command_is_ours(command: &str) -> bool {
    LEGACY_MARKERS.iter().any(|marker| command.contains(marker))
        || ((command.contains("TYLLER_CLI") || command.contains(OLD_CLI_VAR)) && command.contains(" hook "))
}

/// A matcher group is ours when it exists only to run Tyller commands, so a
/// group the user added their own commands to is never taken apart.
fn group_is_ours(group: &Value) -> bool {
    if let Some(command) = group.get("command").and_then(Value::as_str) {
        return command_is_ours(command);
    }
    let Some(hooks) = group.get("hooks").and_then(Value::as_array) else {
        return false;
    };
    !hooks.is_empty()
        && hooks.iter().all(|hook| {
            hook.get("command")
                .and_then(Value::as_str)
                .is_some_and(command_is_ours)
        })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Install,
    Uninstall,
}

impl Action {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "install" => Ok(Self::Install),
            "uninstall" => Ok(Self::Uninstall),
            other => Err(format!("unknown action {other}")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
        }
    }
}

fn blank(contents: Option<&str>) -> bool {
    contents.is_none_or(|text| text.trim().is_empty())
}

/// The config text after the action; `None` when the file would not exist.
fn json_after(
    spec: &AgentSpec,
    existing: Option<&str>,
    action: Action,
    windows: bool,
    path: &Path,
) -> Result<Option<String>, String> {
    if let Some(text) = existing.filter(|text| !text.trim().is_empty()) {
        agent_json::validate(text).map_err(|error| {
            format!(
                "{} is not valid JSON ({error}); refusing to edit",
                path.display()
            )
        })?;
    }
    let mut text = existing.filter(|_| !blank(existing)).map(str::to_string);
    // Antigravity names each set of hooks at the top level.
    let root = if spec.style == Style::Antigravity { "tyller" } else { "hooks" };
    // The set under the old name goes, with either action: no agent keeps both.
    if spec.style == Style::Antigravity {
        if let Some(mut current) = text.take() {
            for event in spec.events {
                current = agent_json::remove_matching(&current, &[OLD_ROOT, event.event], &group_is_ours)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
            }
            text = Some(current);
        }
    }
    match action {
        Action::Install => {
            let created = text.is_none();
            let mut current = text.take().unwrap_or_else(|| "{}".to_string());
            for event in spec.events {
                let edited = if event.wanted {
                    let group = hook_group(spec, event, windows);
                    agent_json::upsert(&current, &[root, event.event], &group, &group_is_ours)
                } else {
                    agent_json::remove_matching(&current, &[root, event.event], &group_is_ours)
                };
                current = edited.map_err(|error| format!("{}: {error}", path.display()))?;
            }
            if created {
                current.push('\n');
            }
            Ok(Some(current))
        }
        Action::Uninstall => {
            let Some(mut current) = text else {
                return Ok(existing.map(str::to_string));
            };
            for event in spec.events {
                current =
                    agent_json::remove_matching(&current, &[root, event.event], &group_is_ours)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
            }
            Ok(Some(current))
        }
    }
}

/// A file that is Tyller's as a whole: `family` marks every version of it.
fn owned_after(
    existing: Option<&str>,
    action: Action,
    path: &Path,
    family: &str,
    contents: String,
) -> Result<Option<String>, String> {
    let foreign = existing.is_some_and(|text| !text.trim().is_empty() && !text.contains(family));
    match action {
        Action::Install if foreign => Err(format!(
            "{} is not managed by Tyller; refusing to overwrite",
            path.display()
        )),
        Action::Install => Ok(Some(contents)),
        Action::Uninstall if foreign => Ok(existing.map(str::to_string)),
        Action::Uninstall => Ok(None),
    }
}

fn pi_after(existing: Option<&str>, action: Action, path: &Path) -> Result<Option<String>, String> {
    owned_after(existing, action, path, PI_EXTENSION_FAMILY, pi_extension())
}

/// Brings the server part of the opencode plugin in line with `action`;
/// returns whether that was, or would be, a change.
fn opencode_server(tui: &Path, action: Action, write: bool) -> Result<bool, String> {
    let path = tui.with_file_name(OPENCODE_SERVER_FILE);
    let existing = read_existing(&path)?;
    let after = owned_after(
        existing.as_deref(),
        action,
        &path,
        OPENCODE_FAMILY,
        OPENCODE_SERVER.to_string(),
    )?;
    let changed = after != existing;
    if write && changed {
        write_or_remove(&path, after.as_deref())?;
    }
    Ok(changed)
}

/// Brings Kilo's list of terminal plugins in line with `action`; returns
/// whether that was, or would be, a change.
fn kilo_list(tui: &Path, action: Action, write: bool) -> Result<bool, String> {
    let path = tui
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", tui.display()))?
        .with_file_name(KILO_LIST_FILE);
    let existing = read_existing(&path)?;
    let text = existing.as_deref().filter(|_| !blank(existing.as_deref()));
    let ours = |item: &Value| item == KILO_LIST_ENTRY || item == OLD_KILO_LIST_ENTRY;
    let after = match action {
        Action::Install => {
            agent_json::upsert(text.unwrap_or("{}\n"), &["plugin"], &json!(KILO_LIST_ENTRY), &ours)
                .map(Some)
        }
        Action::Uninstall => match text {
            None => Ok(existing.clone()),
            Some(text) => agent_json::remove_matching(text, &["plugin"], &ours)
                .map(|left| (left == text || left.trim() != "{}").then_some(left)),
        },
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    let changed = after != existing;
    if write && changed {
        write_or_remove(&path, after.as_deref())?;
    }
    Ok(changed)
}

/// The second file of an agent whose plugin needs one beside its own.
fn companion(agent: &str, path: &Path, action: Action, write: bool) -> Result<bool, String> {
    match agent {
        "opencode" => opencode_server(path, action, write),
        "kilo" => kilo_list(path, action, write),
        _ => Ok(false),
    }
}

/// Removes what this agent has under the old name, each file only when its
/// family mark proves it ours; returns whether that was, or would be, a change.
fn retire_old(home: &Path, agent: &str, write: bool) -> Result<bool, String> {
    let mut changed = false;
    for (_, file, family) in OLD_OWNED.iter().filter(|(owner, ..)| *owner == agent) {
        let path = home.join(file);
        if !read_existing(&path)?.is_some_and(|text| text.contains(family)) {
            continue;
        }
        changed = true;
        if write {
            write_or_remove(&path, None)?;
            // Only an empty folder goes; a person's own file keeps it.
            let _ = path.parent().map(std::fs::remove_dir);
        }
    }
    Ok(changed)
}

/// Whether `agent` still has hooks, a plugin or an entry under the old name.
fn has_old(home: &Path, agent: &str) -> bool {
    if retire_old(home, agent, false).unwrap_or(false) {
        return true;
    }
    if matches!(agent, "pi" | "opencode") {
        return false;
    }
    let Ok(path) = config_path(home, agent) else { return false };
    let path = if agent == "kilo" { home.join(".config/kilo").join(KILO_LIST_FILE) } else { path };
    read_existing(&path).ok().flatten().is_some_and(|text| {
        text.contains(OLD_CLI_VAR)
            || text.contains(OLD_KILO_LIST_ENTRY)
            || LEGACY_MARKERS.iter().any(|marker| text.contains(marker))
    })
}

/// At start: every agent that had our hooks under the old name gets them under
/// the new one, and the old ones go. An agent that never had them is not touched.
pub(crate) fn move_to_new_name() {
    match home() {
        Ok(home) => move_to_new_name_in(&home),
        Err(error) => log::warn!("agent hooks not moved to the new name: {error}"),
    }
}

pub(crate) fn move_to_new_name_in(home: &Path) {
    let agents = AGENTS.iter().map(|spec| spec.agent).chain(["pi", "opencode", "kilo"]);
    for agent in agents.filter(|agent| has_old(home, agent)) {
        if let Err(error) = plan_in(home, agent, Action::Install).and_then(|plan| apply_plan(&plan)) {
            log::warn!("{agent} hooks not moved to the new name: {error}");
        }
    }
}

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

fn home() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "could not resolve home dir".to_string())
}

fn config_path(home: &Path, agent: &str) -> Result<PathBuf, String> {
    let (dir, file) = match agent {
        "pi" => (PI_EXTENSION_DIR, PI_EXTENSION_FILE),
        "opencode" => (OPENCODE_PLUGIN_DIR, OPENCODE_TUI_FILE),
        "kilo" => (KILO_PLUGIN_DIR, OPENCODE_TUI_FILE),
        _ => {
            let spec = find(agent)?;
            (spec.dir, spec.file)
        }
    };
    Ok(home.join(dir).join(file))
}

/// The home folder a config path of `agent` lies in, for the files beside it.
fn home_of(path: &Path, agent: &str) -> PathBuf {
    let depth = match agent {
        "pi" | "kilo" => 4,
        "opencode" => 5,
        _ => return PathBuf::new(),
    };
    path.ancestors().nth(depth).map(Path::to_path_buf).unwrap_or_default()
}

fn read_existing(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

fn plan_at(
    agent: &str,
    action: Action,
    path: &Path,
    existing: Option<String>,
    windows: bool,
) -> Result<HooksPlan, String> {
    let after = if agent == "pi" {
        pi_after(existing.as_deref(), action, path)?
    } else if agent == "opencode" {
        owned_after(existing.as_deref(), action, path, OPENCODE_FAMILY, OPENCODE_TUI.to_string())?
    } else if agent == "kilo" {
        owned_after(existing.as_deref(), action, path, KILO_FAMILY, KILO_TUI.to_string())?
    } else {
        json_after(find(agent)?, existing.as_deref(), action, windows, path)?
    };
    // Asked first: a second file Tyller may not edit refuses the plan before any write.
    let changed = companion(agent, path, action, false)?
        || retire_old(&home_of(path, agent), agent, false)?
        || after != existing;
    Ok(HooksPlan {
        agent: agent.to_string(),
        action: action.as_str().to_string(),
        path: path.display().to_string(),
        before: existing,
        after,
        changed,
    })
}

fn plan(agent: &str, action: Action) -> Result<HooksPlan, String> {
    plan_in(&home()?, agent, action)
}

fn plan_in(home: &Path, agent: &str, action: Action) -> Result<HooksPlan, String> {
    let path = config_path(home, agent)?;
    let existing = read_existing(&path)?;
    plan_at(agent, action, &path, existing, cfg!(windows))
}

/// Writes through a symlink instead of replacing it (dotfile managers link
/// these files), and keeps the permissions the user chose.
fn write_target(path: &Path) -> Result<PathBuf, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|e| format!("resolve {}: {e}", path.display()))
        }
        Ok(_) => Ok(path.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(e) => Err(format!("inspect {}: {e}", path.display())),
    }
}

fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let target = write_target(path)?;
    let dir = target
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", target.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mut file, tmp) = create_temp(dir, &name)?;
    let written = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    // Widening to the target's mode is safe: the contents were private until now.
    if let Ok(metadata) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, metadata.permissions());
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename into {}: {e}", target.display())
    })
}

/// A fresh, private (0600 on Unix) sibling of the target, never shared with a
/// concurrent write.
fn create_temp(dir: &Path, name: &str) -> Result<(std::fs::File, PathBuf), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{name}.tyller-tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(&tmp)
        .map_err(|e| format!("create {}: {e}", tmp.display()))?;
    Ok((file, tmp))
}

fn apply_plan(plan: &HooksPlan) -> Result<(), String> {
    let path = PathBuf::from(&plan.path);
    if read_existing(&path)? != plan.before {
        return Err(format!(
            "{} changed since the preview; review the new diff first",
            path.display()
        ));
    }
    if !plan.changed {
        return Ok(());
    }
    companion(&plan.agent, &path, Action::parse(&plan.action)?, true)?;
    retire_old(&home_of(&path, &plan.agent), &plan.agent, true)?;
    if plan.after == plan.before {
        return Ok(());
    }
    write_or_remove(&path, plan.after.as_deref())
}

fn write_or_remove(path: &Path, contents: Option<&str>) -> Result<(), String> {
    match contents {
        Some(contents) => write_atomic(path, contents),
        None => {
            let target = write_target(path)?;
            std::fs::remove_file(&target).map_err(|e| format!("remove {}: {e}", target.display()))
        }
    }
}

fn run_action(agent: &str, action: Action) -> Result<(), String> {
    apply_plan(&plan(agent, action)?)
}

/// Agents whose hooks Tyller turns on itself when it starts them as a worker or
/// coordinator; the others wait for a person to enable them.
const TURNED_ON_AT_START: [&str; 4] = ["opencode", "openclaude", "commandcode", "kilo"];

/// Does what the Enable button does, before Tyller starts `program`. A failure
/// never stops the start: the next task then begins a new conversation.
pub(crate) fn turn_on_hooks(program: &str) {
    if let Err(error) = home().and_then(|home| turn_on_hooks_in(&home, program)) {
        log::warn!("agent hooks not turned on: {error}");
    }
}

pub(crate) fn turn_on_hooks_in(home: &Path, program: &str) -> Result<(), String> {
    let stem = Path::new(program).file_stem().and_then(|stem| stem.to_str());
    match TURNED_ON_AT_START.into_iter().find(|agent| Some(*agent) == stem) {
        Some(agent) => apply_plan(&plan_in(home, agent, Action::Install)?),
        None => Ok(()),
    }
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

#[cfg(test)]
#[path = "tests/agent.rs"]
mod tests;

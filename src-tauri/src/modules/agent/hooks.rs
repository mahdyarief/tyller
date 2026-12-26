use std::path::Path;

use serde_json::{json, Value};

use super::plan::{apply_plan, config_path, home, plan_in, read_existing, write_or_remove};
use super::{
    pi_extension, AgentSpec, Dialect, EventSpec, Style, AGENTS, KILO_LIST_ENTRY, KILO_LIST_FILE,
    LEGACY_MARKERS, OLD_CLI_VAR, OLD_KILO_LIST_ENTRY, OLD_OWNED, OLD_ROOT, OPENCODE_FAMILY,
    OPENCODE_SERVER, OPENCODE_SERVER_FILE, PI_EXTENSION_FAMILY,
};
use crate::modules::agent_json;

pub(super) fn find(agent: &str) -> Result<&'static AgentSpec, String> {
    AGENTS
        .iter()
        .find(|s| s.agent == agent)
        .ok_or_else(|| format!("unknown agent {agent}"))
}

fn shell_for(style: Style, windows: bool) -> Dialect {
    match (style, windows) {
        (_, false) => Dialect::Posix,
        (Style::Claude, true) => Dialect::PowerShell,
        (Style::Codex | Style::Gemini | Style::Antigravity | Style::CommandCode, true) => {
            Dialect::Cmd
        }
    }
}

/// Runs the CLI Tyller exposes through `TYLLER_CLI`, and prints an empty JSON
/// object where there is none (outside Tyller, or a stale path) because some
/// agents reject an empty stdout. No user data is interpolated.
pub(super) fn hook_command(dialect: Dialect, agent: &str, event: &str) -> String {
    match dialect {
        Dialect::Posix => {
            format!(
                r#"[ -n "$TYLLER_CLI" ] && "$TYLLER_CLI" hook {agent} {event} || printf '{{}}'"#
            )
        }
        Dialect::Cmd => {
            format!(
                r#"if defined TYLLER_CLI ("%TYLLER_CLI%" hook {agent} {event}) else (echo {{}})"#
            )
        }
        Dialect::PowerShell => format!(
            r#"if ($env:TYLLER_CLI) {{ & $env:TYLLER_CLI hook {agent} {event} }} else {{ '{{}}' }}"#
        ),
    }
}

pub(super) fn hook_group(spec: &AgentSpec, event: &EventSpec, windows: bool) -> Value {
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
        || ((command.contains("TYLLER_CLI") || command.contains(OLD_CLI_VAR))
            && command.contains(" hook "))
}

/// A matcher group is ours when it exists only to run Tyller commands, so a
/// group the user added their own commands to is never taken apart.
pub(super) fn group_is_ours(group: &Value) -> bool {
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
pub(super) enum Action {
    Install,
    Uninstall,
}

impl Action {
    pub(super) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "install" => Ok(Self::Install),
            "uninstall" => Ok(Self::Uninstall),
            other => Err(format!("unknown action {other}")),
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
        }
    }
}

pub(super) fn blank(contents: Option<&str>) -> bool {
    contents.is_none_or(|text| text.trim().is_empty())
}

/// The config text after the action; `None` when the file would not exist.
pub(super) fn json_after(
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
    let root = if spec.style == Style::Antigravity {
        "tyller"
    } else {
        "hooks"
    };
    // The set under the old name goes, with either action: no agent keeps both.
    if spec.style == Style::Antigravity {
        if let Some(mut current) = text.take() {
            for event in spec.events {
                current =
                    agent_json::remove_matching(&current, &[OLD_ROOT, event.event], &group_is_ours)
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
pub(super) fn owned_after(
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

pub(super) fn pi_after(
    existing: Option<&str>,
    action: Action,
    path: &Path,
) -> Result<Option<String>, String> {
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
        Action::Install => agent_json::upsert(
            text.unwrap_or("{}\n"),
            &["plugin"],
            &json!(KILO_LIST_ENTRY),
            &ours,
        )
        .map(Some),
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
pub(super) fn companion(
    agent: &str,
    path: &Path,
    action: Action,
    write: bool,
) -> Result<bool, String> {
    match agent {
        "opencode" => opencode_server(path, action, write),
        "kilo" => kilo_list(path, action, write),
        _ => Ok(false),
    }
}

/// Removes what this agent has under the old name, each file only when its
/// family mark proves it ours; returns whether that was, or would be, a change.
pub(super) fn retire_old(home: &Path, agent: &str, write: bool) -> Result<bool, String> {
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
    let Ok(path) = config_path(home, agent) else {
        return false;
    };
    let path = if agent == "kilo" {
        home.join(".config/kilo").join(KILO_LIST_FILE)
    } else {
        path
    };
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
    let agents = AGENTS
        .iter()
        .map(|spec| spec.agent)
        .chain(["pi", "opencode", "kilo"]);
    for agent in agents.filter(|agent| has_old(home, agent)) {
        if let Err(error) = plan_in(home, agent, Action::Install).and_then(|plan| apply_plan(&plan))
        {
            log::warn!("{agent} hooks not moved to the new name: {error}");
        }
    }
}

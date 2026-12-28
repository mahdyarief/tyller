//! Whether a CLI agent's start command can be found before it is typed into a
//! terminal. Only a hint: a shell alias or function is invisible to a PATH
//! lookup on this machine, so "not found" never blocks a launch.
//!
//! Native local/WSL only. The probe extracts a plain executable name and
//! never executes arbitrary command syntax; an unknown program (variables,
//! subshells, globs, relative paths) yields `None`. A server over SSH is
//! never asked here, so a local answer is never used to claim an SSH agent
//! exists (the web policy already classifies this command `Read`).

use tauri::{AppHandle, Manager};
use tyller_pty_core::agent_detect::{default_agents, register_agents, KnownAgent};
pub(crate) use tyller_state::settings::is_env_name;
use tyller_state::settings::{argument_words, split_command, AgentPermission};
use tyller_state::settings::{starts_freebuff, AgentBrief, Settings, FREEBUFF, FREEBUFF_AUTH};
use tyller_state::settings_store::{SettingsStore, SETTINGS_TOPIC};
use tyller_state::Change;

/// An agent ready to start as a process, without a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgent {
    /// The command as the owner wrote it, to show before approval.
    pub command: String,
    pub program: String,
    pub permission: AgentPermission,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub brief: AgentBrief,
    pub model_flag: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveError {
    UnknownAgent,
    UnsupportedCommand,
}

impl ResolveError {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownAgent => "unknown_agent",
            Self::UnsupportedCommand => "unsupported_command",
        }
    }
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownAgent => {
                "This agent is not in Settings > CLI Agents, or it is turned off."
            }
            Self::UnsupportedCommand => {
                "This agent's command needs a shell (a pipe, variable, substitution or alias). \
                 It still works in an agent tab; a worker needs a plain program and arguments."
            }
        })
    }
}

/// How a worker starts agent `id` in `scope` (`local`, `wsl:<distro>` or
/// `ssh:<host>`). Only the owner's settings decide the command.
pub fn resolve(settings: &Settings, id: &str, scope: &str) -> Result<ResolvedAgent, ResolveError> {
    let agent = settings
        .agent_launch(id, scope)
        .ok_or(ResolveError::UnknownAgent)?;
    let windows = cfg!(windows) && scope == "local";
    let (env, mut words) =
        split_command(&agent.command, windows).ok_or(ResolveError::UnsupportedCommand)?;
    let program = words.remove(0);
    let (permission, extra) = settings.agent_preferences(id, true);
    let mut command = agent.command;
    let permission = if starts_freebuff(id, &command) {
        AgentPermission::Ask
    } else {
        let extra = argument_words(extra, windows).ok_or(ResolveError::UnsupportedCommand)?;
        append_words(&mut command, &extra, windows);
        words.extend(extra);
        permission
    };
    Ok(ResolvedAgent {
        command,
        permission: effective_mode(&program, permission, scope),
        program,
        args: words,
        env,
        brief: agent.brief,
        model_flag: agent.model_flag,
    })
}

/// The program a start command runs, or `None` when that cannot be told
/// without a shell (variables, subshells, globs, `~`, relative paths).
pub(crate) fn command_program(command: &str) -> Option<String> {
    let mut words = command.split_whitespace();
    loop {
        let word = words.next()?;
        // `FOO=1 claude`: leading variable assignments.
        if let Some(eq) = word.find('=') {
            let name = &word[..eq];
            if eq > 0 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
        }
        if matches!(word, "env" | "exec" | "command") {
            continue;
        }
        let word = word.trim_matches(|c| c == '"' || c == '\'');
        if word.is_empty()
            || word.starts_with('-')
            || word.contains(|c: char| "$`()[]{};|&<>*?~!\"'".contains(c))
        {
            return None;
        }
        let has_separator = word.contains('/') || word.contains('\\');
        if has_separator && !std::path::Path::new(word).is_absolute() && !word.starts_with('/') {
            return None;
        }
        return Some(word.to_string());
    }
}

/// What a terminal recognises as an agent. Freebuff behind another agent's
/// command stays Freebuff: it has rules of its own. The defaults come last, so
/// `claude` is still Claude when its own command is another one.
fn known_agents(settings: &Settings) -> Vec<KnownAgent> {
    settings
        .agent_commands()
        .iter()
        .filter(|(id, command)| id == FREEBUFF || !starts_freebuff(id, command))
        .filter_map(|(id, command)| KnownAgent::new(id, command))
        .chain(default_agents())
        .collect()
}

/// Passes settings on to the windows and gives every terminal the agents in them.
pub(crate) fn follow_settings(
    publish: impl Fn(&'static str, Change) + Send + Sync + 'static,
) -> impl Fn(&'static str, Change) + Send + Sync + 'static {
    move |topic, change| {
        if let (SETTINGS_TOPIC, Change::Replace(value)) = (topic, &change) {
            let agents = ["cliAgents", "agentLaunchCommands"]
                .into_iter()
                .filter_map(|key| Some((key.to_owned(), value.get(key)?.clone())))
                .collect();
            register_agents(known_agents(&Settings::from_store(agents)));
        }
        publish(topic, change);
    }
}

/// Looks for freebuff-auth where a worker's program is looked up, and stores
/// what a Freebuff without its own command starts. The first look can take
/// seconds (login shell), so never call it while holding a lock.
pub(crate) fn find_freebuff_auth(app: &AppHandle) {
    let found = super::agent_adapters::executable(FREEBUFF_AUTH, None).is_ok();
    if let Some(store) = app.try_state::<SettingsStore>() {
        store.set_freebuff_auth(found);
    }
}

fn available_here(program: &str) -> Option<bool> {
    // Mirrors `lsp::resolve_binary`: search PATH (including the login
    // shell's PATH, e.g. ~/.local/bin) without spawning anything.
    Some(crate::modules::lsp::resolve_binary(program).is_some())
}

#[cfg(windows)]
fn available_in_wsl(distro: &str, program: &str) -> Option<bool> {
    use crate::modules::workspace::{normalize_wsl_value, wsl_exec_capture, wsl_login_shell};
    // The user's shell, interactive, so PATH from `.bashrc` (nvm, ~/.local/bin)
    // and aliases count. fish has its own syntax; plain sh is the fallback.
    let shell = wsl_login_shell(distro.to_string()).unwrap_or_else(|_| "sh".into());
    let shell = if shell.ends_with("fish") {
        "sh".to_string()
    } else {
        shell
    };
    const SCRIPT: &str = r#"if command -v -- "$1" >/dev/null 2>&1; then echo tyller-found; else echo tyller-missing; fi"#;
    let out = wsl_exec_capture(distro, &shell, &["-lic", SCRIPT, "tyller", program]).ok()?;
    match normalize_wsl_value(out, "").as_str() {
        "tyller-found" => Some(true),
        "tyller-missing" => Some(false),
        _ => None,
    }
}

#[cfg(not(windows))]
fn available_in_wsl(_distro: &str, _program: &str) -> Option<bool> {
    None
}

/// `Some(found)` for this machine or a WSL distro; `None` when it cannot be
/// told. A server over SSH is never asked: its PATH is the server's.
#[tauri::command]
#[specta::specta]
pub async fn agent_command_available(
    app: AppHandle,
    command: String,
    distro: Option<String>,
) -> Result<Option<bool>, String> {
    let Some(program) = command_program(&command) else {
        return Ok(None);
    };
    super::fs::blocking(move || {
        // The agent menu and settings page ask this when they open.
        find_freebuff_auth(&app);
        Ok(match distro.as_deref() {
            Some(distro) if !distro.is_empty() => available_in_wsl(distro, &program),
            _ => available_here(&program),
        })
    })
    .await
}

fn append_words(command: &mut String, words: &[String], windows: bool) {
    for word in words {
        command.push(' ');
        if !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./:=,+@".contains(&b))
        {
            command.push_str(word);
        } else {
            command.push('\'');
            command.push_str(&word.replace('\'', if windows { "''" } else { "'\\''" }));
            command.push('\'');
        }
    }
}

fn effective_mode(program: &str, mode: AgentPermission, scope: &str) -> AgentPermission {
    #[cfg(unix)]
    // SAFETY: geteuid takes no arguments and has no preconditions.
    let root = scope == "local" && unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let root = false;
    if mode == AgentPermission::Full
        && program.rsplit('/').next() == Some("claude")
        && (root || scope.starts_with("ssh:root@"))
    {
        AgentPermission::Ask
    } else {
        mode
    }
}

/// Formats only caller-supplied text. Never probes or runs the command.
#[tauri::command]
#[specta::specta]
pub fn agent_launch_preview(
    id: String,
    command: String,
    extra_args: String,
    scope: String,
    interactive: AgentPermission,
    workers: AgentPermission,
) -> Result<(String, String, bool), String> {
    use super::agent_adapters::permission_args;
    if starts_freebuff(&id, &command) {
        return Ok((command.clone(), command, false));
    }
    let windows = cfg!(windows) && scope == "local";
    let extra = argument_words(&extra_args, windows)
        .ok_or("Quote special characters and close all quotes.")?;
    use tyller_state::settings::{builtin_agents, split_at_program};
    let Some(((_, mut words), end)) = split_at_program(&command, windows) else {
        if !extra.is_empty() {
            return Err("Use a plain start command to add arguments.".into());
        }
        return Ok((command, "Requires a plain command".into(), false));
    };
    let program = words.remove(0);
    let mut base = command;
    append_words(&mut base, &extra, windows);
    words.extend(extra);
    let builtin = builtin_agents().iter().any(|a| a.id == id);
    let show = |mode| {
        let mut line = base.clone();
        if builtin {
            let options = permission_args(&program, &words, effective_mode(&program, mode, &scope));
            if !options.is_empty() {
                line.insert_str(end, &format!(" {}", options.join(" ")));
            }
        }
        line
    };
    let tab = show(interactive);
    if tab.encode_utf16().count() > 256 {
        return Err("Keep the complete start command within 256 characters.".into());
    }
    let full = permission_args(&program, &[], AgentPermission::Full);
    let own = builtin
        && !full.is_empty()
        && permission_args(&program, &words, AgentPermission::Full).len() < full.len();
    Ok((tab, show(workers), own))
}

#[cfg(test)]
mod tests;

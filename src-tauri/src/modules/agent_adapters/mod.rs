//! Turns a resolved agent into the exact process a worker starts.
//!
//! Pure argv construction: nothing here spawns a process and no step goes
//! through a shell. Program, arguments and environment come only from the
//! owner's settings; a request adds the model and the brief, each as its own
//! argument. An automatic brief is typed into the terminal later, never put
//! in argv; this module itself only builds the launch.

use std::fmt;
use std::path::Path;
use tyller_state::settings::AgentPermission;

use serde::Serialize;
#[cfg(unix)]
pub(crate) use tyller_state::settings::names_freebuff;
pub use tyller_state::settings::valid_agent_id;
use tyller_state::settings::AgentBrief;

use crate::modules::agent_command::{is_env_name, ResolvedAgent};
use crate::modules::lsp;

pub mod reach;
pub(crate) mod trust;
mod workers;
pub(crate) use workers::worker;

// Windows caps a process command line at 32767 UTF-16 units, so keep the
// single brief argument well below that on its own.
const MAX_BRIEF_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterError {
    InvalidBrief,
    InvalidExecutable,
    InvalidModel,
    ModelUnsupported,
    Unavailable,
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidBrief => "invalid brief",
            Self::InvalidExecutable => {
                "unsupported_command: a worker needs a program name or an absolute path to a \
                 program that starts without a shell"
            }
            Self::InvalidModel => "invalid_params",
            Self::ModelUnsupported => "model_unsupported",
            Self::Unavailable => "CLI unavailable",
        })
    }
}

impl std::error::Error for AdapterError {}

/// Everything the owner reviews and the PTY starts. Serialized whole into the
/// approval digest, so any change after the review refuses the approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Launch {
    /// The command as the owner wrote it, for display.
    pub command: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The person pastes the brief; it is not in `argv`.
    pub manual: bool,
    /// Tyller may type the brief into the terminal instead of the person pasting it.
    pub auto: bool,
}

impl Launch {
    /// What ran, to show after it ended: without the task and without values
    /// of environment variables, also those given to `env`.
    pub(crate) fn ran(&self, brief: &str) -> String {
        let words = self.argv.iter().filter(|word| *word != brief).map(|word| {
            let name = word
                .split_once('=')
                .map(|(name, _)| name)
                .filter(|name| is_env_name(name));
            match name {
                Some(name) => format!("{name}=..."),
                None if word.contains(char::is_whitespace) => format!("'{word}'"),
                None => word.clone(),
            }
        });
        words.collect::<Vec<_>>().join(" ")
    }
}

pub fn launch(
    agent: ResolvedAgent,
    model: Option<&str>,
    brief: &str,
    tools: &[String],
) -> Result<Launch, AdapterError> {
    check_model(&agent, model)?;
    let manual = matches!(agent.brief, AgentBrief::Manual { .. });
    validate_brief(brief, manual)?;
    let auto = matches!(agent.brief, AgentBrief::Manual { auto: true })
        && !never_auto(&agent.program, &agent.args);
    let mut argv = vec![agent.program];
    argv.extend(tools.iter().cloned());
    argv.extend(permission_args(&argv[0], &agent.args, agent.permission));
    argv.extend(agent.args);
    if let (Some(flag), Some(model)) = (agent.model_flag, model) {
        argv.extend([flag, model.to_string()]);
    }
    match agent.brief {
        AgentBrief::Argument => argv.push(brief.to_string()),
        AgentBrief::Flag { flag } => argv.extend([flag, brief.to_string()]),
        AgentBrief::Manual { .. } => {}
    }
    Ok(Launch {
        command: agent.command,
        argv,
        env: agent.env,
        manual,
        auto,
    })
}

/// The options of its [`workers::Worker::full_access`] this command lacks. They go right after the
/// program, before a subcommand such as `codex resume`. Chosen by the program
/// alone: behind a shell or a runner nothing is added.
pub(crate) fn permission_args(
    program: &str,
    args: &[String],
    mode: AgentPermission,
) -> Vec<String> {
    if mode == AgentPermission::Ask {
        return Vec::new();
    }
    let Some(worker) = workers::of_program(&file_stem(program)) else {
        return Vec::new();
    };
    let given = |option: &str| {
        args.iter().any(|arg| {
            arg.split('=').next() == Some(option)
                // A short option may hold its value: `-anever`.
                || (option.len() == 2 && arg.starts_with(option))
        })
    };
    if worker.decided.is_some_and(|decided| decided(args)) {
        return Vec::new();
    }
    let full: Vec<_> = worker
        .full_access
        .iter()
        .filter(|(option, same)| {
            let flag = option.split(' ').next().unwrap_or(option);
            !given(flag) && !same.iter().any(|same| given(same))
        })
        .flat_map(|(option, _)| option.split(' ').map(str::to_owned))
        .collect();
    if mode == AgentPermission::Full || full.is_empty() {
        return full;
    }
    worker.auto.iter().map(|word| (*word).to_owned()).collect()
}

/// A shell would run the task as commands, so Tyller never types into one.
const SHELLS: [&str; 12] = [
    "sh",
    "bash",
    "dash",
    "zsh",
    "fish",
    "pwsh",
    "powershell",
    "cmd",
    "ksh",
    "csh",
    "tcsh",
    "nu",
];

fn file_stem(value: &str) -> String {
    Path::new(value)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default()
}

fn is_shell(value: &str) -> bool {
    let stem = file_stem(value);
    SHELLS.contains(&stem.as_str())
}

fn is_env(value: &str) -> bool {
    file_stem(value) == "env"
}

fn words(value: &str) -> impl Iterator<Item = &str> {
    value.split_whitespace().chain(std::iter::once(value))
}

fn never_auto(program: &str, args: &[String]) -> bool {
    is_shell(program) || (is_env(program) && args.iter().any(|arg| words(arg).any(is_shell)))
}

pub fn check_model(agent: &ResolvedAgent, model: Option<&str>) -> Result<(), AdapterError> {
    match model {
        Some(model) if !valid_model(model) => Err(AdapterError::InvalidModel),
        Some(_) if agent.model_flag.is_none() => Err(AdapterError::ModelUnsupported),
        _ => Ok(()),
    }
}

/// A leading dash would reach the agent CLI as an option.
pub fn valid_model(model: &str) -> bool {
    (1..=64).contains(&model.len())
        && !model.starts_with('-')
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/[]-".contains(&b))
}

/// The absolute program to start. A relative path would depend on where Tyller
/// itself runs, and Windows starts `.cmd` and `.bat` files through a shell.
/// `path` is the PATH the owner's command sets, which a shell also uses for
/// the lookup. Without one it is the login shell's PATH, as in the launcher.
pub fn executable(program: &str, path: Option<&str>) -> Result<String, AdapterError> {
    executable_in(program, path.or(lsp::login_path()))
}

fn executable_in(program: &str, search: Option<&str>) -> Result<String, AdapterError> {
    let path = Path::new(program);
    if path.components().count() != 1 && !path.is_absolute() {
        return Err(AdapterError::InvalidExecutable);
    }
    // An empty or relative entry would mean the folder Tyller runs in.
    let search = search.and_then(|path| {
        std::env::join_paths(std::env::split_paths(path).filter(|dir| dir.is_absolute()))
            .ok()?
            .into_string()
            .ok()
    });
    let found =
        lsp::resolve_binary_in(program, search.as_deref()).ok_or(AdapterError::Unavailable)?;
    let native = !cfg!(windows)
        || found
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"));
    found
        .to_str()
        .filter(|_| native && found.is_absolute())
        .map(str::to_owned)
        .ok_or(AdapterError::InvalidExecutable)
}

fn validate_brief(brief: &str, manual: bool) -> Result<(), AdapterError> {
    // shortcut: a leading '-' is rejected instead of using a '--' separator,
    // check every agent accepts '--' before relaxing this.
    let invalid = brief.trim().is_empty()
        || brief.len() > MAX_BRIEF_BYTES
        || (brief.starts_with('-') && !manual)
        || brief
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'));
    if invalid {
        return Err(AdapterError::InvalidBrief);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

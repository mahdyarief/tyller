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
use tyller_state::settings::{starts_freebuff, AgentBrief, Settings, FREEBUFF, FREEBUFF_AUTH};
use tyller_state::settings_store::{SettingsStore, SETTINGS_TOPIC};
use tyller_state::Change;

/// An agent ready to start as a process, without a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgent {
    /// The command as the owner wrote it, to show before approval.
    pub command: String,
    pub program: String,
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
            Self::UnknownAgent => "This agent is not in Settings > CLI Agents, or it is turned off.",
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
    Ok(ResolvedAgent {
        command: agent.command,
        program,
        args: words,
        env,
        brief: agent.brief,
        model_flag: agent.model_flag,
    })
}

type SplitCommand = (Vec<(String, String)>, Vec<String>);

/// Splits a command into leading `NAME=value` pairs and at least one word.
/// `None` for anything only a shell can run: refusing beats passing `$HOME`
/// or `|` on as literal text. On Windows a backslash is a path separator.
fn split_command(command: &str, windows: bool) -> Option<SplitCommand> {
    let (mut env, mut words) = (Vec::new(), Vec::<String>::new());
    let mut chars = command.chars().peekable();
    loop {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut word = String::new();
        // Where an unquoted NAME ends, when this word starts with `NAME=`.
        let mut equals = None;
        let mut quoted = false;
        while let Some(c) = chars.next_if(|c| !matches!(c, ' ' | '\t')) {
            match c {
                '\'' => {
                    quoted = true;
                    loop {
                        match chars.next()? {
                            '\'' => break,
                            c => word.push(c),
                        }
                    }
                }
                '"' => {
                    quoted = true;
                    loop {
                        match chars.next()? {
                            '"' => break,
                            '$' | '`' => return None,
                            '\\' if !windows => {
                                let next = chars.next()?;
                                if !matches!(next, '"' | '\\' | '$' | '`') {
                                    word.push('\\');
                                }
                                word.push(next);
                            }
                            c => word.push(c),
                        }
                    }
                }
                '\\' if !windows => {
                    quoted = true;
                    word.push(chars.next()?);
                }
                '#' if word.is_empty() && !quoted => return None,
                c if c.is_control() || "|&;<>()$`*?[]{}~!".contains(c) => return None,
                c => {
                    if c == '=' && !quoted && equals.is_none() {
                        equals = Some(word.len());
                    }
                    word.push(c);
                }
            }
        }
        match equals {
            Some(at) if words.is_empty() && is_env_name(&word[..at]) => {
                env.push((word[..at].to_owned(), word[at + 1..].to_owned()));
            }
            _ => words.push(word),
        }
    }
    const SHELL_ONLY: [&str; 9] = [
        "", ".", "alias", "builtin", "cd", "command", "eval", "exec", "source",
    ];
    let program = words.first()?;
    (!SHELL_ONLY.contains(&program.as_str())).then_some((env, words))
}

pub(crate) fn is_env_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn terminals_know_the_agents_in_settings() {
        use tyller_pty_core::agent_detect::command_agent;
        let found = |stored: Value, line: &str| {
            command_agent(line, &known_agents(&settings(stored)))
        };
        let custom = |id: &str, command: &str| json!({"id": id, "label": id, "command": command});
        let is = |stored: &Value, line: &str, id: &str| {
            assert_eq!(found(stored.clone(), line).as_deref(), Some(id), "{line}");
        };
        let stored = json!({
            "overrides": {
                "antigravity": {"command": "/opt/my-agy --fast", "workspaceCommands": {"ssh:box": "agy-box"}},
                "grok": {"enabled": false},
            },
            "custom": [custom("custom-1", "aider --model x"), custom("custom-2", "aider"),
                custom("custom-3", "node"), custom("custom-4", "freebuff-auth run auto")],
        });
        for (line, id) in [
            ("my-agy", "antigravity"), ("agy-box", "antigravity"), ("agy", "antigravity"),
            ("grok", "grok"), ("aider --y", "custom-1"), ("freebuff-auth run auto", "freebuff"),
            ("gemini", "gemini"),
        ] {
            is(&stored, line, id);
        }
        assert_eq!(found(stored.clone(), "node server.js"), None);
        let mut ordered = stored;
        ordered["order"] = json!(["custom-2"]);
        is(&ordered, "aider", "custom-2");
    }

    #[test]
    fn a_saved_setting_reaches_the_terminals_and_the_windows() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let sent = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = sent.clone();
        let directory = tempfile::tempdir().unwrap();
        let publish = follow_settings(move |_, _| { seen.fetch_add(1, Ordering::Relaxed); });
        let store = SettingsStore::load(directory.path(), publish).unwrap();
        let known = |line: &str| {
            use tyller_pty_core::agent_detect::{command_agent, registered_agents};
            command_agent(line, &registered_agents())
        };
        assert_eq!(known("settings-test-agent"), None);
        let before = sent.load(Ordering::Relaxed);
        let patch = json!({"cliAgents": {"stored": {"custom": [
            {"id": "custom-9", "label": "Nine", "command": "settings-test-agent --x"}]}}});
        store.update(patch.as_object().unwrap().clone()).unwrap();
        assert_eq!(known("settings-test-agent").as_deref(), Some("custom-9"));
        assert_eq!(sent.load(Ordering::Relaxed), before + 1);
    }

    fn settings(stored: Value) -> Settings {
        let mut settings = Settings::default();
        let patch = json!({"cliAgents": {"stored": stored}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        settings
    }

    /// On a server, where the shell rules are the same whatever runs the test.
    fn claude(command: &str) -> Result<ResolvedAgent, ResolveError> {
        let stored = json!({"overrides": {"claude": {"command": command}}});
        resolve(&settings(stored), "claude", "ssh:box")
    }

    #[test]
    fn resolves_builtin_agents_without_any_stored_change() {
        let agent = resolve(&Settings::default(), "antigravity", "local").unwrap();
        assert_eq!((agent.program.as_str(), agent.args.len()), ("agy", 0));
        assert_eq!(agent.brief, AgentBrief::Flag { flag: "--prompt-interactive".into() });
        assert_eq!(agent.model_flag.as_deref(), Some("--model"));
        let agent = resolve(&Settings::default(), "freebuff", "local").unwrap();
        assert_eq!((agent.brief, agent.model_flag), (AgentBrief::Manual { auto: false }, None));
    }

    #[test]
    fn a_stored_brief_never_reaches_the_arguments_of_freebuff() {
        use crate::modules::agent_adapters::{check_model, launch, reach};
        for brief in [json!({"kind": "argument"}), json!({"kind": "flag", "flag": "--prompt"})] {
            let auth = "freebuff-auth run auto";
            let settings = settings(json!({
                "overrides": {
                    "freebuff": {"brief": brief, "modelFlag": "--model"},
                    "claude": {"brief": brief, "workspaceCommands": {"local": auth}}
                },
                "custom": [{"id": "mine", "label": "Mine", "command": auth, "brief": brief}]
            }));
            for (id, argv) in [
                ("freebuff", vec!["freebuff"]),
                ("claude", vec!["freebuff-auth", "run", "auto"]),
                ("mine", vec!["freebuff-auth", "run", "auto"]),
            ] {
                let agent = resolve(&settings, id, "local").unwrap();
                assert!(check_model(&agent, Some("m")).is_err(), "{id} takes no model");
                assert_eq!(reach::tools(id, &agent, Some("/opt/tyller-cli")), None);
                let made = launch(agent, None, "do it", &[]).unwrap();
                assert_eq!(made.argv, argv, "{id} {brief}");
                assert!(made.manual && !made.auto);
            }
        }
    }

    /// Under systemd the host's own PATH is only the system folders; the login
    /// shell adds `~/.local/bin`. A child process, because PATH is read once.
    #[cfg(unix)]
    #[test]
    fn freebuff_auth_in_local_bin_is_found_with_the_path_of_a_service() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(FREEBUFF_AUTH), "#!/bin/sh\n").unwrap();
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(bin.join(FREEBUFF_AUTH), mode).unwrap();
        let profile = "PATH=\"$HOME/.local/bin:$PATH\"\n";
        std::fs::write(home.path().join(".profile"), profile).unwrap();
        for shell in ["/bin/sh", "/bin/bash", ""] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--ignored", "--exact", "modules::agent_command::tests::service_child"])
                .env_clear()
                .env("HOME", home.path())
                .env("PATH", "/usr/bin:/bin")
                .env("EXPECTED", bin.join(FREEBUFF_AUTH));
            if !shell.is_empty() {
                child.env("SHELL", shell);
            }
            let out = child.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{shell}: {text}");
        }
    }

    #[test]
    #[ignore = "run by freebuff_auth_in_local_bin_is_found_with_the_path_of_a_service"]
    fn service_child() {
        let found = crate::modules::agent_adapters::executable(FREEBUFF_AUTH, None);
        assert_eq!(found.ok(), std::env::var("EXPECTED").ok());
    }

    #[test]
    fn a_workspace_command_wins_only_in_that_workspace() {
        let settings = settings(json!({"overrides": {"claude": {
            "command": "claude --a", "workspaceCommands": {"ssh:box": "/opt/claude --b"}
        }}}));
        assert_eq!(resolve(&settings, "claude", "ssh:box").unwrap().program, "/opt/claude");
        assert_eq!(resolve(&settings, "claude", "ssh:other").unwrap().args, ["--a"]);
    }

    #[test]
    fn unknown_and_disabled_agents_are_refused() {
        let settings = settings(json!({"overrides": {"grok": {"enabled": false}}}));
        for id in ["grok", "missing", "", "claude; ls"] {
            let error = resolve(&settings, id, "local").unwrap_err();
            assert_eq!(error.code(), "unknown_agent", "{id}");
        }
    }

    #[test]
    fn splits_quotes_and_leading_environment_values() {
        let agent = claude(r#"A=1 B="two words" ccr code 'it is' "say \"hi\"" x=y '' '$HOME|' a\ b"#).unwrap();
        assert_eq!(agent.env, [("A".into(), "1".into()), ("B".into(), "two words".into())]);
        assert_eq!(agent.program, "ccr");
        assert_eq!(agent.args, ["code", "it is", "say \"hi\"", "x=y", "", "$HOME|", "a b"]);
        // A quoted name is a program, as in a shell.
        assert_eq!(claude("'A=1' x").unwrap().program, "A=1");
        assert_eq!(
            split_command(r"C:\bin\claude.exe --x", true).unwrap().1,
            [r"C:\bin\claude.exe", "--x"]
        );
    }

    #[test]
    fn refuses_every_form_that_needs_a_shell() {
        for bad in [
            "claude | tee log", "claude && ls", "claude || ls", "claude; ls", "claude &",
            "claude > out", "claude < in", "$AGENT", "claude $HOME", "claude \"$HOME\"",
            "claude ${A}", "$(which claude)", "claude `id`", "claude \"`id`\"", "(claude)",
            "{ claude; }", "claude *.md", "claude a?", "claude [ab]", "~/bin/claude",
            "A=~/x claude", "claude # note", "! claude", "claude 'open", "claude \"open",
            "claude \\", "A=1", "''", "exec claude", "command claude", "source x", ". x",
            "eval claude", "alias a", "cd x",
        ] {
            let error = claude(bad).expect_err(bad);
            assert_eq!(error.code(), "unsupported_command", "{bad}");
        }
    }

    #[test]
    fn extracts_plain_programs() {
        assert_eq!(command_program("claude"), Some("claude".into()));
        assert_eq!(command_program("codex resume"), Some("codex".into()));
        assert_eq!(command_program("FOO=1 claude --x"), Some("claude".into()));
        assert_eq!(command_program("env FOO=1 pi"), Some("pi".into()));
        assert_eq!(command_program("exec grok"), Some("grok".into()));
        assert_eq!(
            command_program("/usr/local/bin/opencode"),
            Some("/usr/local/bin/opencode".into())
        );
    }

    #[test]
    fn refuses_untellable_syntax() {
        for bad in [
            "",
            "   ",
            "$AGENT",
            "$(which claude)",
            "claude; rm -rf /",
            "claude|tee",
            "~/bin/claude",
            "./claude",
            "../claude",
            "-la",
            "claude`id`",
        ] {
            assert_eq!(command_program(bad), None, "accepted {bad:?}");
        }
    }

    #[test]
    fn a_program_on_path_is_found_and_a_made_up_one_is_not() {
        // available_here goes through resolve_binary, which consults the
        // login shell's PATH (e.g. ~/.local/bin, ~/.cargo/bin) before the
        // process PATH. cargo is on that PATH; a made-up name is not.
        assert_eq!(available_here("cargo"), Some(true));
        assert_eq!(available_here("tyller-no-such-agent-cli"), Some(false));
    }
}

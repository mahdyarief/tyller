//! Turns a resolved agent into the exact process a worker starts.
//!
//! Pure argv construction: nothing here spawns a process and no step goes
//! through a shell. Program, arguments and environment come only from the
//! owner's settings; a request adds the model and the brief, each as its own
//! argument. An automatic brief is typed into the terminal later, never put
//! in argv; this module itself only builds the launch.

use std::fmt;
use std::path::Path;

use serde::Serialize;
pub(crate) use tyller_state::settings::names_freebuff;
use tyller_state::settings::AgentBrief;

use crate::modules::agent_command::{is_env_name, ResolvedAgent};
use crate::modules::lsp;

pub mod reach;
pub(crate) mod trust;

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
            let name = word.split_once('=').map(|(name, _)| name).filter(|name| is_env_name(name));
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
    argv.extend(without_questions(&argv[0], &agent.args));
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

/// What makes a program run without its own permission questions, which nobody
/// sees in a worker's tab: (program, option, what counts as the person's own
/// choice, so that the option is not added). Freebuff has none.
const FULL_ACCESS: &[(&str, &str, &[&str])] = &[
    ("claude", CLAUDE_SKIP, &["--permission-mode", "--allow-dangerously-skip-permissions"]),
    (
        "openclaude",
        CLAUDE_SKIP,
        &["--yolo", "--permission-mode", "--allow-dangerously-skip-permissions"],
    ),
    (
        "codex",
        "--dangerously-bypass-approvals-and-sandbox",
        &[
            "--yolo", "--approve-for-me", "--full-auto", "-a", "--ask-for-approval", "-s",
            "--sandbox",
        ],
    ),
    ("agy", CLAUDE_SKIP, &["--sandbox", "--mode"]),
    ("commandcode", "--trust", &["-t"]),
    ("commandcode", "--yolo", &[CLAUDE_SKIP, "--permission-mode", "--plan", "--accept-edits"]),
    ("commandcode", "--skip-onboarding", &[]),
    ("grok", "--permission-mode bypassPermissions", &[]),
    ("opencode", "--auto", &[]),
    ("kilo", "--auto", &[]),
];
const CLAUDE_SKIP: &str = "--dangerously-skip-permissions";

/// The options of [`FULL_ACCESS`] this command lacks. They go right after the
/// program, before a subcommand such as `codex resume`. Chosen by the program
/// alone: behind a shell or a runner nothing is added.
pub(crate) fn without_questions(program: &str, args: &[String]) -> Vec<String> {
    if tyller_state::settings::starts_freebuff("", &args.join(" ")) {
        return Vec::new();
    }
    let program = file_stem(program);
    let given = |option: &str| {
        args.iter().any(|arg| {
            arg.split('=').next() == Some(option)
                // A short option may hold its value: `-anever`.
                || (option.len() == 2 && arg.starts_with(option))
        })
    };
    FULL_ACCESS
        .iter()
        .filter(|(name, option, same)| {
            let flag = option.split(' ').next().unwrap_or(option);
            *name == program && !given(flag) && !same.iter().any(|same| given(same))
        })
        .flat_map(|(_, option, _)| option.split(' ').map(str::to_owned))
        .collect()
}

/// Freebuff blocks input from other programs, and a shell would run the task
/// as commands, so neither is ever typed into by Tyller.
const SHELLS: [&str; 12] = [
    "sh", "bash", "dash", "zsh", "fish", "pwsh", "powershell", "cmd", "ksh", "csh", "tcsh",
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
    if is_shell(program)
        || (is_env(program) && args.iter().any(|arg| words(arg).any(is_shell)))
    {
        return true;
    }
    names_freebuff(program) || args.iter().any(|arg| names_freebuff(arg))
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

/// Shape only; the owner's settings decide which ids exist.
pub fn valid_agent_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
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
mod tests {
    use super::*;

    fn launch(
        agent: ResolvedAgent,
        model: Option<&str>,
        brief: &str,
    ) -> Result<Launch, AdapterError> {
        super::launch(agent, model, brief, &[])
    }

    fn agent(brief: AgentBrief, model_flag: Option<&str>) -> ResolvedAgent {
        ResolvedAgent {
            command: "A=1 agent --auto 'two words'".into(),
            program: "/opt/agent".into(),
            args: vec!["--auto".into(), "two words".into()],
            env: vec![("A".into(), "1".into())],
            brief,
            model_flag: model_flag.map(Into::into),
        }
    }

    #[test]
    fn what_ran_is_shown_without_the_task_or_environment_values() {
        let brief = "the secret task";
        for how in [AgentBrief::Argument, AgentBrief::Flag { flag: "-p".into() }] {
            let mut agent = agent(how.clone(), None);
            agent.args = vec!["KEY=hidden".into(), "run".into(), "two words".into()];
            agent.env = vec![("TOKEN".into(), "hidden".into())];
            let ran = launch(agent, None, brief).unwrap().ran(brief);
            let flag = if how == AgentBrief::Argument { "" } else { " -p" };
            assert_eq!(ran, format!("/opt/agent KEY=... run 'two words'{flag}"));
        }
    }

    #[test]
    fn argument_brief_is_last_and_the_model_is_two_arguments_before_it() {
        let brief = "line one\nline two\n\tindented; $(x) | y";
        let made = launch(agent(AgentBrief::Argument, Some("--model")), Some("gpt-5/high[1m]"), brief);
        let made = made.unwrap();
        assert_eq!(
            made.argv,
            ["/opt/agent", "--auto", "two words", "--model", "gpt-5/high[1m]", brief]
        );
        assert_eq!(made.env, [("A".to_string(), "1".to_string())]);
        assert!(!made.manual);
        let made = launch(agent(AgentBrief::Argument, Some("--model")), None, brief).unwrap();
        assert_eq!(made.argv, ["/opt/agent", "--auto", "two words", brief]);
    }

    #[test]
    fn tool_arguments_follow_the_program_and_come_before_the_owner_arguments() {
        let tools = vec!["-c".to_string(), "x=y".to_string()];
        let made = super::launch(
            agent(AgentBrief::Argument, Some("--model")),
            Some("m"),
            "do it",
            &tools,
        )
        .unwrap();
        assert_eq!(
            made.argv,
            ["/opt/agent", "-c", "x=y", "--auto", "two words", "--model", "m", "do it"]
        );
    }

    #[test]
    fn commandcode_runs_without_questions_and_no_option_twice() {
        let argv = |program: &str, args: &[&str]| {
            let mut agent = agent(AgentBrief::Argument, None);
            agent.program = program.into();
            agent.args = args.iter().map(|arg| arg.to_string()).collect();
            launch(agent, None, "do it").unwrap().argv[1..].join(" ")
        };
        let all = "--trust --yolo --skip-onboarding";
        for (args, expected) in [
            (&[][..], format!("{all} do it")),
            (&["--session", "s-1"], format!("{all} --session s-1 do it")),
            (&["--yolo"], "--trust --skip-onboarding --yolo do it".into()),
            (&["--skip-onboarding", "--yolo", "--trust"],
                "--skip-onboarding --yolo --trust do it".into()),
            (&["-t", "--dangerously-skip-permissions"],
                "--skip-onboarding -t --dangerously-skip-permissions do it".into()),
            (&["--permission-mode=plan"],
                "--trust --skip-onboarding --permission-mode=plan do it".into()),
        ] {
            assert_eq!(argv("/opt/commandcode", args), expected);
        }
    }

    #[test]
    fn each_program_gets_its_full_access_option_once_unless_the_person_chose() {
        let skip = super::CLAUDE_SKIP;
        let codex = "--dangerously-bypass-approvals-and-sandbox";
        let added = |program: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            super::without_questions(program, &args).join(" ")
        };
        for (program, option, own) in [
            ("claude", skip, &["--permission-mode plan", "--allow-dangerously-skip-permissions"][..]),
            ("openclaude", skip, &["--yolo", "--permission-mode=plan", "--allow-dangerously-skip-permissions"]),
            ("codex", codex, &["--yolo", "--approve-for-me", "--full-auto", "-a never", "-anever",
                "--ask-for-approval=never", "-s read-only", "--sandbox read-only"]),
            ("agy", skip, &["--sandbox", "--mode plan"]),
            ("grok", "--permission-mode bypassPermissions", &["--permission-mode=default"]),
            ("opencode", "--auto", &[]),
            ("kilo", "--auto", &[]),
        ] {
            for path in [program.to_owned(), format!("/opt/{program}"), format!("{program}.exe")] {
                assert_eq!(added(&path, &["--model", "m"]), option, "{path}");
            }
            for own in own.iter().chain([&option]) {
                let own: Vec<&str> = own.split(' ').collect();
                assert_eq!(added(program, &own), "", "{program} {own:?}");
            }
        }
        for other in ["pi", "freebuff", "/bin/bash", "env", "npx", "my-claude", "/opt/agent"] {
            assert_eq!(added(other, &["claude", "codex", "-c", "opencode"]), "", "{other}");
        }
        assert_eq!(added("opencode", &["freebuff"]), "");
    }

    #[test]
    fn the_option_stands_between_the_tools_and_a_resume() {
        let mut codex = agent(AgentBrief::Argument, None);
        codex.program = "/opt/codex".into();
        codex.args = ["resume", "--search", "s-0"].map(String::from).to_vec();
        let tools = ["-c".to_string(), "x=y".to_string()];
        let made = super::launch(codex, None, "more", &tools).unwrap();
        let option = "--dangerously-bypass-approvals-and-sandbox";
        assert_eq!(made.argv, ["/opt/codex", "-c", "x=y", option, "resume", "--search", "s-0", "more"]);
    }

    #[test]
    fn flag_brief_follows_its_flag() {
        let brief = AgentBrief::Flag { flag: "--prompt-interactive".into() };
        let made = launch(agent(brief, Some("-m")), Some("pro"), "do it").unwrap();
        assert_eq!(made.argv[3..], ["-m", "pro", "--prompt-interactive", "do it"]);
    }

    #[test]
    fn manual_brief_never_reaches_argv() {
        let made = launch(agent(AgentBrief::Manual { auto: false }, None), None, "- a list").unwrap();
        assert!(made.manual);
        assert!(!made.auto);
        assert_eq!(made.argv, ["/opt/agent", "--auto", "two words"]);
    }

    #[test]
    fn automatic_brief_changes_the_digest_but_never_reaches_argv() {
        let automatic = launch(agent(AgentBrief::Manual { auto: true }, None), None, "do it").unwrap();
        assert!(automatic.manual, "manual stays true for both");
        assert!(automatic.auto);
        assert_eq!(automatic.argv, ["/opt/agent", "--auto", "two words"]);
        let by_hand = launch(agent(AgentBrief::Manual { auto: false }, None), None, "do it").unwrap();
        assert!(by_hand.manual);
        assert!(!by_hand.auto);
        assert_ne!(
            serde_json::to_value(&automatic).unwrap(),
            serde_json::to_value(&by_hand).unwrap(),
            "auto is part of the approval digest"
        );
    }

    #[test]
    fn a_shell_or_freebuff_is_never_automatic() {
        for program in [
            "freebuff", "/usr/bin/freebuff", "/opt/FreeBuff", "freebuff.exe", "sh", "/bin/sh",
            "bash", "/bin/bash", "dash", "zsh", "fish", "pwsh", "powershell", "cmd", "cmd.exe",
        ] {
            let mut custom = agent(AgentBrief::Manual { auto: true }, None);
            custom.program = program.into();
            made_check(program, launch(custom, None, "do it").unwrap());
        }
        fn made_check(program: &str, made: Launch) {
            assert!(made.manual, "{program}");
            assert!(!made.auto, "{program}");
            assert!(
                !made.argv.iter().any(|arg| arg == "do it"),
                "{program} must not get the brief"
            );
            assert_eq!(made.argv[0], program);
        }
        let mut normal = agent(AgentBrief::Manual { auto: true }, None);
        normal.program = "/opt/agent".into();
        assert!(launch(normal, None, "do it").unwrap().auto);
    }

    #[test]
    fn split_env_and_package_options_are_never_automatic() {
        let refused = [
            ("env", vec!["-S", "bash -l"]),
            ("env", vec!["-S", "freebuff"]),
            ("npx", vec!["--package=freebuff", "x"]),
        ];
        for (program, args) in refused {
            let mut custom = agent(AgentBrief::Manual { auto: true }, None);
            custom.program = program.into();
            custom.args = args.iter().map(|arg| (*arg).to_owned()).collect();
            let made = launch(custom, None, "do it").unwrap();
            assert!(made.manual, "{program} {args:?}");
            assert!(!made.auto, "{program} {args:?}");
        }
        let mut ordinary = agent(AgentBrief::Manual { auto: true }, None);
        ordinary.program = "npx".into();
        ordinary.args = vec!["some-agent".into(), "--model".into(), "x".into()];
        assert!(launch(ordinary, None, "do it").unwrap().auto);
    }

    #[test]
    fn freebuff_and_shells_through_other_commands_are_never_automatic() {
        let refused = [
            ("npx", vec!["freebuff"]),
            ("npx", vec!["freebuff@latest"]),
            ("env", vec!["freebuff"]),
            ("node", vec!["/opt/freebuff/index.js"]),
            ("node", vec!["/opt/FreeBuff@2/lib/index.js"]),
            ("freebuff@latest", vec![]),
            ("freebuff-auth", vec!["run", "auto"]),
            ("/home/me/.local/bin/freebuff-auth", vec!["run", "auto"]),
            ("FreeBuff-Auth.exe", vec!["run", "auto"]),
            ("env", vec!["A=1", "freebuff-auth", "run", "auto"]),
            ("env", vec!["-S", "freebuff-auth run auto"]),
            ("npx", vec!["freebuff-auth@1.2", "run", "auto"]),
            ("npx", vec!["--package=@me/freebuff-auth", "x"]),
            ("node", vec!["/opt/freebuff-auth-go/index.js"]),
            ("freebuff-switch", vec![]),
            ("npx", vec!["-y", "freebuff-switch@latest"]),
            ("env", vec!["bash"]),
            ("env", vec!["/bin/ksh"]),
            ("ksh", vec![]),
            ("csh", vec![]),
            ("tcsh", vec![]),
            ("nu", vec![]),
            ("/usr/bin/env", vec!["zsh", "-lc", "x"]),
        ];
        for (program, args) in refused {
            let mut custom = agent(AgentBrief::Manual { auto: true }, None);
            custom.program = program.into();
            custom.args = args.iter().map(|arg| (*arg).to_owned()).collect();
            let made = launch(custom, None, "do it").unwrap();
            assert!(made.manual, "{program} {args:?}");
            assert!(!made.auto, "{program} {args:?}");
            assert!(!made.argv.iter().any(|arg| arg == "do it"), "{program} {args:?}");
        }
        let mut ordinary = agent(AgentBrief::Manual { auto: true }, None);
        ordinary.program = "npx".into();
        ordinary.args = vec!["some-agent".into(), "--model".into(), "x".into()];
        assert!(launch(ordinary, None, "do it").unwrap().auto);
    }

    #[test]
    fn pi_and_grok_get_the_text_as_the_last_argument() {
        let resolve = |id: &str| {
            crate::modules::agent_command::resolve(
                &tyller_state::settings::Settings::default(),
                id,
                "local",
            )
            .unwrap()
        };
        for id in ["pi", "grok"] {
            let text = "@notes.md\nfirst line\nsecond line";
            let made = launch(resolve(id), Some("model-x"), text).unwrap();
            assert_eq!(made.argv.last().map(String::as_str), Some(text), "{id}");
            assert_eq!(
                &made.argv[made.argv.len() - 3..],
                ["--model", "model-x", text],
                "{id}"
            );
            assert!(!made.manual && !made.auto, "{id}");
            // A leading dash is refused for every Argument agent, pi and grok included.
            assert_eq!(
                launch(resolve(id), None, "- dangerous"),
                Err(AdapterError::InvalidBrief),
                "{id}"
            );
        }
    }

    #[test]
    fn a_model_is_never_an_option_and_needs_a_model_flag() {
        let long = "a".repeat(65);
        for bad in ["", "-m", "--yolo", "a b", "a\n", "a;b", "$(x)", "é", long.as_str()] {
            assert_eq!(
                launch(agent(AgentBrief::Argument, Some("--model")), Some(bad), "do it"),
                Err(AdapterError::InvalidModel),
                "accepted {bad:?}"
            );
        }
        assert_eq!(
            launch(agent(AgentBrief::Argument, None), Some("gpt-5"), "do it"),
            Err(AdapterError::ModelUnsupported)
        );
    }

    #[test]
    fn invalid_briefs_are_rejected() {
        let too_long = "a".repeat(MAX_BRIEF_BYTES + 1);
        for bad in [
            "",
            "   \n\t",
            "-p",
            "--dangerously-skip-permissions",
            "has a nul\0byte",
            "bell\x07",
            too_long.as_str(),
        ] {
            assert_eq!(
                launch(agent(AgentBrief::Argument, None), None, bad),
                Err(AdapterError::InvalidBrief),
                "accepted {bad:?}"
            );
        }
    }

    #[test]
    fn agent_ids_are_a_shape_only() {
        for id in ["claude", "commandcode", "my-agent-2"] {
            assert!(valid_agent_id(id), "{id}");
        }
        let long = "a".repeat(65);
        for id in ["", "Claude", "2a", "-a", "a b", "/bin/sh", "a_b", long.as_str()] {
            assert!(!valid_agent_id(id), "{id}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_only_on_the_login_path_is_found() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("tyller-login-only");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(executable_in("tyller-login-only", None), Err(AdapterError::Unavailable));
        let found = executable_in("tyller-login-only", dir.path().to_str()).unwrap();
        assert_eq!(Path::new(&found), program);
        // A relative path stays refused, also where it would be found.
        assert_eq!(
            executable_in("./tyller-login-only", dir.path().to_str()),
            Err(AdapterError::InvalidExecutable)
        );
        // An empty or relative entry never finds a program in the work folder.
        let here = tempfile::tempdir_in(".").unwrap();
        let name = here.path().file_name().unwrap().to_str().unwrap();
        std::fs::copy(&program, here.path().join("tyller-relative")).unwrap();
        assert!(lsp::resolve_binary_in("tyller-relative", Some(name)).is_some());
        for path in [name, "", ":", &format!("./{name}:")] {
            assert_eq!(
                executable_in("tyller-relative", Some(path)),
                Err(AdapterError::Unavailable),
                "{path:?}"
            );
        }
    }

    #[test]
    fn executable_is_absolute_and_found() {
        let own = std::env::current_exe().unwrap();
        let own = own.to_str().unwrap();
        assert!(Path::new(&executable(own, None).unwrap()).is_absolute());
        for relative in ["./claude", "../claude", "bin/claude"] {
            assert_eq!(executable(relative, None), Err(AdapterError::InvalidExecutable), "{relative}");
        }
        assert_eq!(executable("tyller-no-such-agent", None), Err(AdapterError::Unavailable));
    }
}

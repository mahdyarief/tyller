//! The command that reopens an agent's conversation after Tyller restarted.
//!
//! A hook reports the agent's session id for its pane; a fresh shell in that
//! pane then types the resume command once, so the conversation comes back
//! instead of a bare prompt. Pure: no shell is spawned here — nothing in this
//! module launches a process, including in tests.
//!
//! Leaf identity is kept separate from shell identity: the session id stored
//! on a leaf (`session:{agent,sessionId}`) is this module's input, never the
//! PTY/shell `session_id`. The caller binds an authenticated hook update to
//! the live pane/instance, validates, and only then asks I's sole writer to
//! record it; resume fires once, after a confirmed fresh owner spawn with a
//! validated prior session — never on renderer rebuild, attach, replay,
//! duplicate hooks, or a stale session.

use std::path::Path;

use tyller_control_protocol::hook::AgentName;
use tyller_state::settings::AgentBrief;

use crate::modules::agent_command::ResolvedAgent;

/// Longest session id accepted. Every supported agent uses a UUID or a short
/// prefixed id; anything longer is not one of theirs.
const MAX_SESSION_ID: usize = 256;

/// A session id is typed into the shell, so it is restricted to characters no
/// shell has to quote: letters, digits, `.`, `_`, `:` and `-`. This shape
/// also makes option injection impossible (a leading `-` is allowed by the
/// char set but never reaches a flag position: the id is always the final
/// argv element after the agent's own flag, and `resume_argv` rejects ids
/// that start with `-`).
pub fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= MAX_SESSION_ID
        && !session_id.starts_with('-')
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

/// How a program takes the id of the session it must continue.
enum Give {
    /// `program --option <id>`, after the owner's own arguments.
    Option(&'static str),
    /// `program subcommand <id>`: the subcommand comes first.
    Subcommand(&'static str),
}

/// What may stand beside the id when a worker continues with a new brief.
struct FollowUp {
    /// Options without a value, then options with exactly one.
    flags: &'static [&'static str],
    valued: &'static [&'static str],
    /// The option that takes the brief; `None` when it is the last argument.
    brief: Option<&'static str>,
}

/// How one agent continues a conversation: the only place that knows it.
struct Continue {
    agent: AgentName,
    program: &'static str,
    give: Give,
    /// `None`: only the plain command after a restart is known, no hook
    /// reports the id that `give` takes, or the program drops the brief beside
    /// it, so a follow-up starts anew.
    follow_up: Option<FollowUp>,
}

/// Checked against each CLI's own `--help` on 2026-12-23 (claude 2.1.357,
/// codex 0.180.0, opencode 2.6.7, agy 1.6.1) or its documentation (pi, gemini,
/// grok); openclaude 0.39.2 and commandcode 1.100.3 and kilo 7.11.3 on 2026-12-24. An option that is not listed could be a subcommand, choose another
/// session or swallow the id, so it starts a new conversation. For opencode
/// that includes `--server` and `--standalone`: another server may not have the
/// session, and opencode silently creates one for an id it does not know.
const CONTINUE: &[Continue] = &[
    Continue {
        agent: AgentName::Claude,
        program: "claude",
        give: Give::Option("--resume"),
        follow_up: Some(FollowUp {
            flags: &[
                "--allow-dangerously-skip-permissions", "--chrome",
                "--dangerously-skip-permissions", "--disable-slash-commands", "--ide",
                "--no-chrome", "--strict-mcp-config", "--verbose",
            ],
            valued: &[
                "--agent", "--append-system-prompt", "--effort", "--fallback-model", "--model",
                "--permission-mode", "--plugin-dir", "--setting-sources", "--settings",
            ],
            brief: None,
        }),
    },
    Continue {
        agent: AgentName::Codex,
        program: "codex",
        give: Give::Subcommand("resume"),
        follow_up: Some(FollowUp {
            flags: &[
                "--approve-for-me", "--dangerously-bypass-approvals-and-sandbox",
                "--no-alt-screen", "--oss", "--search", "--strict-config", "--yolo",
            ],
            valued: &[
                "-a", "--ask-for-approval", "-c", "--config", "--disable", "--enable", "-m",
                "--model", "-p", "--profile", "-s", "--sandbox",
            ],
            brief: None,
        }),
    },
    Continue {
        agent: AgentName::OpenCode,
        program: "opencode",
        give: Give::Option("--session"),
        follow_up: Some(FollowUp {
            flags: &["--auto", "--print-logs"],
            valued: &["--log-level"],
            brief: Some("--prompt"),
        }),
    },
    Continue {
        agent: AgentName::Antigravity,
        program: "agy",
        give: Give::Option("--conversation"),
        follow_up: Some(FollowUp {
            flags: &["--dangerously-skip-permissions", "--no-server", "--sandbox"],
            valued: &["--add-dir", "--effort", "--mode", "--model"],
            brief: Some("--prompt-interactive"),
        }),
    },
    Continue {
        agent: AgentName::Pi,
        program: "pi",
        give: Give::Option("--session"),
        follow_up: Some(FollowUp { flags: &[], valued: &["--model"], brief: None }),
    },
    Continue {
        agent: AgentName::Gemini,
        program: "gemini",
        give: Give::Option("--resume"),
        follow_up: None,
    },
    Continue {
        agent: AgentName::Grok,
        program: "grok",
        give: Give::Option("--resume"),
        follow_up: None,
    },
    Continue {
        agent: AgentName::OpenClaude,
        program: "openclaude",
        give: Give::Option("--resume"),
        follow_up: Some(FollowUp {
            flags: &[
                "--allow-dangerously-skip-permissions", "--chrome",
                "--dangerously-skip-permissions", "--disable-slash-commands", "--ide",
                "--no-chrome", "--strict-mcp-config", "--verbose", "--yolo",
            ],
            valued: &[
                "--agent", "--append-system-prompt", "--effort", "--fallback-model", "--model",
                "--permission-mode", "--plugin-dir", "--provider", "--setting-sources",
                "--settings",
            ],
            brief: None,
        }),
    },
    Continue {
        agent: AgentName::CommandCode,
        program: "commandcode",
        // Its `--resume` opens the session but drops the task after it.
        give: Give::Option("--session"),
        follow_up: Some(FollowUp {
            flags: &[
                "--accept-edits", "--dangerously-skip-permissions", "--local-only",
                "--no-auto-update", "--plan", "--skip-onboarding", "-t", "--trust", "--yolo",
            ],
            valued: &["--effort", "-m", "--model", "--permission-mode", "--theme"],
            brief: None,
        }),
    },
    Continue {
        agent: AgentName::Kilo,
        program: "kilo",
        give: Give::Option("--session"),
        // Only its home screen sends `--prompt`; `--session` opens another
        // screen, which drops it, and the worker would wait forever.
        follow_up: None,
    },
];

/// The argv that resumes `session_id` for `agent`; `None` for an id Tyller may
/// not type.
pub fn resume_argv(agent: AgentName, session_id: &str) -> Option<Vec<String>> {
    let entry = CONTINUE.iter().find(|entry| entry.agent == agent)?;
    let (Give::Option(word) | Give::Subcommand(word)) = entry.give;
    valid_session_id(session_id)
        .then(|| [entry.program, word, session_id].map(str::to_owned).to_vec())
}

/// The entry of agent `id` that starts `program`. A custom agent is whatever
/// its program is; its label and id say nothing.
fn entry(id: &str, program: &str) -> Option<&'static Continue> {
    let stem = Path::new(program).file_stem()?.to_str()?;
    CONTINUE.iter().find(|entry| {
        entry.program == stem && (entry.agent.as_str() == id || id.starts_with("custom-"))
    })
}

/// The name under which the hooks of agent `id` report when it runs `program`.
pub fn hook_name<'a>(id: &'a str, program: &str) -> &'a str {
    entry(id, program).map_or(id, |entry| entry.agent.as_str())
}

/// The arguments that make a worker continue `session_id`: the owner's own
/// arguments stay, and the model and first prompt may follow. `None` starts a
/// new conversation.
pub fn continue_args(id: &str, agent: &ResolvedAgent, session_id: &str) -> Option<Vec<String>> {
    let entry = entry(id, &agent.program)?;
    let follow_up = entry.follow_up.as_ref()?;
    let brief = match &agent.brief {
        AgentBrief::Argument => follow_up.brief.is_none(),
        AgentBrief::Flag { flag } => follow_up.brief == Some(flag),
        AgentBrief::Manual { .. } => false,
    };
    if !brief || !valid_session_id(session_id) {
        return None;
    }
    let mut words = agent.args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let inline =
            word.split_once('=').is_some_and(|(flag, _)| follow_up.valued.contains(&flag));
        let known = inline
            || follow_up.flags.contains(&word)
            || follow_up.valued.contains(&word)
                && words.next().is_some_and(|value| !value.starts_with('-'));
        if !known {
            return None;
        }
    }
    let mut args = agent.args.clone();
    match entry.give {
        Give::Option(option) => args.push(option.to_owned()),
        Give::Subcommand(subcommand) => args.insert(0, subcommand.to_owned()),
    }
    args.push(session_id.to_owned());
    Some(args)
}

/// Whether this agent, started like this, could continue any session.
pub fn can_continue(id: &str, agent: &ResolvedAgent) -> bool {
    continue_args(id, agent, "any").is_some()
}

/// `resume_argv` as the one line typed into a restored shell. Ids are already
/// restricted to characters no shell expands, so joining with spaces is safe.
/// Resume line for a stored leaf ref (`{agent, sessionId}`): parses the
/// agent name and validates the id. Unknown agents or invalid ids resume
/// nothing (the pane opens a plain shell).
pub fn resume_line_for(reference: &tyller_state::workspace::AgentSessionRef) -> Option<String> {
    let agent = AgentName::parse(&reference.agent)?;
    resume_line(agent, &reference.session_id)
}

pub fn resume_line(agent: AgentName, session_id: &str) -> Option<String> {
    Some(resume_argv(agent, session_id)?.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_agents_get_their_own_resume_argv() {
        let id = "0b98c1a4-7e0e-4f7b-9d1f-2b6d6f2a5c11";
        for (agent, expected) in [
            (AgentName::Claude, vec!["claude", "--resume", id]),
            (AgentName::Codex, vec!["codex", "resume", id]),
            (AgentName::Gemini, vec!["gemini", "--resume", id]),
            (AgentName::Pi, vec!["pi", "--session", id]),
            (AgentName::OpenCode, vec!["opencode", "--session", id]),
            (AgentName::Grok, vec!["grok", "--resume", id]),
            (AgentName::Antigravity, vec!["agy", "--conversation", id]),
            (AgentName::OpenClaude, vec!["openclaude", "--resume", id]),
            (AgentName::CommandCode, vec!["commandcode", "--session", id]),
            (AgentName::Kilo, vec!["kilo", "--session", id]),
        ] {
            assert_eq!(
                resume_argv(agent, id),
                Some(expected.iter().map(|s| s.to_string()).collect())
            );
        }
    }

    #[test]
    fn invalid_ids_never_resume() {
        for bad in [
            "", "-x", "--help", "a b", "a;b", "a|b", "a$(id)", "a`id`", "a'b", "a\"b", "a~b", "é",
        ] {
            assert!(!valid_session_id(bad), "accepted {bad:?}");
            assert_eq!(resume_argv(AgentName::Claude, bad), None);
        }
        let too_long = "a".repeat(257);
        assert!(!valid_session_id(&too_long));
        assert_eq!(resume_argv(AgentName::Claude, &too_long), None);
        let at_max = "a".repeat(256);
        assert!(valid_session_id(&at_max));
        assert!(valid_session_id("sess_1.2:3-4"));
    }

    fn agent(program: &str, args: &[&str]) -> ResolvedAgent {
        ResolvedAgent {
            command: String::new(),
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: vec![],
            brief: AgentBrief::Argument,
            model_flag: Some("--model".into()),
        }
    }

    #[test]
    fn a_worker_continues_with_the_owner_arguments_model_and_prompt() {
        let argv = |id: &str, program: &str, args: &[&str]| {
            let mut agent = agent(program, args);
            agent.args = continue_args(id, &agent, "s-1").unwrap();
            crate::modules::agent_adapters::launch(agent, Some("m"), "next task", &[])
                .unwrap()
                .argv
        };
        assert_eq!(
            argv("claude", "/opt/claude", &["--permission-mode", "plan", "--effort=high"]),
            ["/opt/claude", "--permission-mode", "plan", "--effort=high", "--resume", "s-1",
                "--model", "m", "next task"]
        );
        assert_eq!(
            argv("codex", "codex", &["--yolo", "-c", "a=b"]),
            ["codex", "resume", "--yolo", "-c", "a=b", "s-1", "--model", "m", "next task"]
        );
        assert_eq!(
            argv("openclaude", "openclaude", &["--yolo", "--provider", "openai"]),
            ["openclaude", "--yolo", "--provider", "openai", "--resume", "s-1", "--model", "m",
                "next task"]
        );
        assert_eq!(
            argv("commandcode", "/opt/commandcode", &["--yolo", "--trust"]),
            ["/opt/commandcode", "--skip-onboarding", "--yolo", "--trust", "--session", "s-1",
                "--model", "m", "next task"]
        );
    }

    #[test]
    fn a_worker_starts_anew_when_resuming_is_not_verified() {
        for (id, program, args) in [
            ("claude", "npx", &["claude"][..]),
            ("claude", "my-claude", &[]),
            ("claude", "claude", &["--continue"]),
            ("claude", "claude", &["--resume=other"]),
            ("claude", "claude", &["--session-id", "x"]),
            ("claude", "claude", &["--add-dir", "/a"]),
            ("claude", "claude", &["--model"]),
            ("claude", "claude", &["--model", "--continue"]),
            ("codex", "codex", &["exec"]),
            ("codex", "codex", &["resume", "--last"]),
            ("codex", "claude", &[]),
            // Their brief is an option, never the last argument.
            ("opencode", "opencode", &[]),
            ("antigravity", "agy", &[]),
            ("grok", "grok", &[]),
            ("custom-1", "command-code", &[]),
            ("custom-1", "my-openclaude", &[]),
            ("openclaude", "claude", &[]),
            ("openclaude", "openclaude", &["--bare"]),
            ("openclaude", "openclaude", &["--fork-session"]),
            ("openclaude", "openclaude", &["mcp"]),
            ("commandcode", "cmd", &[]),
            ("commandcode", "commandcode", &["--no-session"]),
            ("commandcode", "commandcode", &["--session", "x"]),
            ("commandcode", "commandcode", &["--worktree"]),
            ("custom-1", "npx", &["claude"]),
            ("freebuff", "freebuff", &[]),
            ("mine", "claude", &[]),
        ] {
            assert_eq!(continue_args(id, &agent(program, args), "s-1"), None, "{program} {args:?}");
        }
        assert_eq!(continue_args("claude", &agent("claude", &[]), "--last"), None);
        let manual = ResolvedAgent { brief: AgentBrief::Manual { auto: false }, ..agent("claude", &[]) };
        assert_eq!(continue_args("claude", &manual, "s-1"), None);
    }

    fn flagged(program: &str, args: &[&str], flag: &str) -> ResolvedAgent {
        ResolvedAgent {
            brief: AgentBrief::Flag { flag: flag.into() },
            ..agent(program, args)
        }
    }

    #[test]
    fn an_agent_with_a_prompt_option_continues_with_it() {
        let argv = |id: &str, mut agent: ResolvedAgent, model: Option<&str>| {
            agent.args = continue_args(id, &agent, "ses_1").unwrap();
            crate::modules::agent_adapters::launch(agent, model, "next task", &[]).unwrap().argv
        };
        let opencode = |args: &[&str]| ResolvedAgent {
            model_flag: None,
            ..flagged("/opt/opencode", args, "--prompt")
        };
        assert_eq!(
            argv("opencode", opencode(&[]), None),
            ["/opt/opencode", "--auto", "--session", "ses_1", "--prompt", "next task"]
        );
        assert_eq!(
            argv("opencode", opencode(&["--auto", "--log-level", "warn"]), None),
            ["/opt/opencode", "--auto", "--log-level", "warn", "--session", "ses_1", "--prompt",
                "next task"]
        );
        let agy = |args: &[&str]| flagged("agy", args, "--prompt-interactive");
        assert_eq!(
            argv("antigravity", agy(&[]), None),
            ["agy", "--dangerously-skip-permissions", "--conversation", "ses_1",
                "--prompt-interactive", "next task"]
        );
        assert_eq!(
            argv("antigravity", agy(&["--sandbox", "--mode=plan"]), Some("m")),
            ["agy", "--sandbox", "--mode=plan", "--conversation", "ses_1", "--model", "m",
                "--prompt-interactive", "next task"]
        );
        assert_eq!(
            argv("pi", agent("pi", &[]), Some("m")),
            ["pi", "--session", "ses_1", "--model", "m", "next task"]
        );
    }

    #[test]
    fn a_prompt_option_agent_starts_anew_when_resuming_is_not_verified() {
        let refused = |id: &str, agent: &ResolvedAgent, session: &str| {
            assert_eq!(continue_args(id, agent, session), None, "{id} {agent:?}");
        };
        for args in [
            &["--continue"][..], &["-c"], &["--session", "ses_2"], &["-s", "ses_2"],
            &["--session=ses_2"], &["--prompt", "x"], &["--server", "http://x"], &["--standalone"],
            &["run"], &["/other/folder"], &["--made-up"], &["--log-level"], &[""],
        ] {
            refused("opencode", &flagged("opencode", args, "--prompt"), "ses_1");
        }
        for args in [
            &["--continue"][..], &["--conversation", "x"], &["--resume=x"], &["-r", "x"],
            &["--new-project"], &["--project", "x"], &["--remote-agent"], &["--print"],
        ] {
            refused("antigravity", &flagged("agy", args, "--prompt-interactive"), "ses_1");
        }
        for bad in ["", "-x", "--continue", "a b", "a;b"] {
            refused("opencode", &flagged("opencode", &[], "--prompt"), bad);
        }
        for (program, flag) in [("npx", "--prompt"), ("my-opencode", "--prompt"), ("opencode", "-p")] {
            refused("opencode", &flagged(program, &[], flag), "ses_1");
        }
        refused("claude", &flagged("claude", &[], "--prompt"), "ses_1");
        for id in ["kilo", "custom-1"] {
            refused(id, &flagged("/opt/kilo", &["--auto"], "--prompt"), "ses_1");
        }
    }

    #[test]
    fn a_custom_agent_is_what_its_program_is() {
        let resumed = |program: &str| continue_args("custom-1", &agent(program, &[]), "s-1");
        assert_eq!(resumed("/opt/claude").unwrap(), ["--resume", "s-1"]);
        assert_eq!(resumed("codex").unwrap(), ["resume", "s-1"]);
        assert_eq!(hook_name("custom-1", "/opt/claude"), "claude");
        assert_eq!(hook_name("custom-1", "/opt/openclaude"), "openclaude");
        for (id, program) in [("custom-1", "command-code"), ("claude", "codex"), ("opencode", "npx")] {
            assert_eq!(hook_name(id, program), id);
        }
    }

    #[test]
    fn resume_line_for_ref_parses_agent_and_id() {
        let ok = tyller_state::workspace::AgentSessionRef {
            agent: "codex".into(),
            session_id: "abc-123".into(),
        };
        assert_eq!(resume_line_for(&ok).as_deref(), Some("codex resume abc-123"));
        let bad_agent = tyller_state::workspace::AgentSessionRef {
            agent: "shell".into(),
            session_id: "abc-123".into(),
        };
        assert_eq!(resume_line_for(&bad_agent), None);
        let bad_id = tyller_state::workspace::AgentSessionRef {
            agent: "claude".into(),
            session_id: "--resume".into(),
        };
        assert_eq!(resume_line_for(&bad_id), None);
    }

    #[test]
    fn resume_line_matches_argv() {
        assert_eq!(
            resume_line(AgentName::Codex, "abc-123"),
            Some("codex resume abc-123".to_string())
        );
        assert_eq!(resume_line(AgentName::Codex, "-abc"), None);
    }
}

#[cfg(test)]
mod extra_tests {
    use super::*;
    use tyller_state::workspace::AgentSessionRef;

    #[test]
    fn session_ref_round_trips_through_resume_line() {
        let r = AgentSessionRef { agent: "claude".into(), session_id: "abc-123".into() };
        assert_eq!(resume_line_for(&r).as_deref(), Some("claude --resume abc-123"));
    }
}

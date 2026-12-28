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
                "--allow-dangerously-skip-permissions",
                "--chrome",
                "--dangerously-skip-permissions",
                "--disable-slash-commands",
                "--ide",
                "--no-chrome",
                "--strict-mcp-config",
                "--verbose",
            ],
            valued: &[
                "--agent",
                "--append-system-prompt",
                "--effort",
                "--fallback-model",
                "--model",
                "--permission-mode",
                "--plugin-dir",
                "--setting-sources",
                "--settings",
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
                "--approve-for-me",
                "--dangerously-bypass-approvals-and-sandbox",
                "--no-alt-screen",
                "--oss",
                "--search",
                "--strict-config",
                "--yolo",
            ],
            valued: &[
                "-a",
                "--ask-for-approval",
                "-c",
                "--config",
                "--disable",
                "--enable",
                "-m",
                "--model",
                "-p",
                "--profile",
                "-s",
                "--sandbox",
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
        follow_up: Some(FollowUp {
            flags: &[],
            valued: &["--model"],
            brief: None,
        }),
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
                "--allow-dangerously-skip-permissions",
                "--chrome",
                "--dangerously-skip-permissions",
                "--disable-slash-commands",
                "--ide",
                "--no-chrome",
                "--strict-mcp-config",
                "--verbose",
                "--yolo",
            ],
            valued: &[
                "--agent",
                "--append-system-prompt",
                "--effort",
                "--fallback-model",
                "--model",
                "--permission-mode",
                "--plugin-dir",
                "--provider",
                "--setting-sources",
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
                "--accept-edits",
                "--dangerously-skip-permissions",
                "--local-only",
                "--no-auto-update",
                "--plan",
                "--skip-onboarding",
                "-t",
                "--trust",
                "--yolo",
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
    valid_session_id(session_id).then(|| {
        [entry.program, word, session_id]
            .map(str::to_owned)
            .to_vec()
    })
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
        let inline = word
            .split_once('=')
            .is_some_and(|(flag, _)| follow_up.valued.contains(&flag));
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
pub fn resume_line_for(
    reference: &tyller_state::workspace::AgentSessionRef,
    settings: &tyller_state::settings::Settings,
    scope: &str,
) -> Option<String> {
    resume_line_for_role(reference, settings, scope, false)
}

pub fn resume_line_for_role(
    reference: &tyller_state::workspace::AgentSessionRef,
    settings: &tyller_state::settings::Settings,
    scope: &str,
    worker: bool,
) -> Option<String> {
    use tyller_state::settings::{starts_freebuff, AgentPermission};
    let name = AgentName::parse(&reference.agent)?;
    let argv = resume_argv(name, &reference.session_id)?;
    let id = name.as_str();
    let Some(launch) = settings.agent_launch(id, scope) else {
        return (name == AgentName::Gemini).then(|| argv.join(" "));
    };
    if starts_freebuff(id, &launch.command) {
        return None;
    }
    let (mode, extra) = settings.agent_preferences(id, worker);
    let (line, _, _) = super::agent_command::agent_launch_preview(
        id.into(),
        launch.command,
        extra.into(),
        scope.into(),
        mode,
        AgentPermission::Ask,
    )
    .ok()?;
    let (_, words) =
        tyller_state::settings::split_command(&line, cfg!(windows) && scope == "local")?;
    if entry(id, &words[0]).is_none() || words.iter().skip(1).any(|a| a == &argv[1]) {
        return None;
    }
    Some(format!("{line} {} {}", argv[1], argv[2]))
}

#[cfg(test)]
pub fn resume_line(agent: AgentName, session_id: &str) -> Option<String> {
    Some(resume_argv(agent, session_id)?.join(" "))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod extra_tests;

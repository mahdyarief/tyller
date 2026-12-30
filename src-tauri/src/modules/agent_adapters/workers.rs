//! What sets one agent apart when it runs as a worker or as a Coordinator in a
//! terminal. Each agent declares it here once; the shared code asks the entry
//! and names no agent. Commands, brief and model flag stay with the settings,
//! and how a conversation goes on stays with `agent_resume`.

use super::{reach, trust};

pub(crate) struct Worker {
    /// Its id in the settings.
    pub id: &'static str,
    /// The name of its program. What starts behind a shell, a runner or
    /// another name is not this agent.
    pub program: &'static str,
    /// What makes it run without its own permission questions, which nobody
    /// sees in a worker's tab: (option, what counts as the person's own
    /// choice, so that the option is not added).
    pub full_access: &'static [(&'static str, &'static [&'static str])],
    /// The same when it may decide alone what is safe.
    pub auto: &'static [&'static str],
    /// Whether these arguments decide it in another way than by an option.
    pub decided: Option<fn(&[String]) -> bool>,
    /// How it is given Tyller's MCP server. None: it uses the CLI.
    pub tools: Option<Tools>,
    /// Tyller marks the folder of the Space as trusted. None: it does not ask.
    pub trust: Option<trust::Trust>,
    /// The person drives it: these commands of the settings start the first
    /// one directly. No account picker, wrapper, option or typed text.
    pub by_hand: Option<&'static [&'static str]>,
    /// It gets the memory of the Space when it starts, as it cannot ask for it.
    pub snapshot: bool,
    /// The Coordinator's saved model is meant for it.
    pub model: bool,
    /// Its Coordinator conversation can go on after it ended.
    pub resume: bool,
    /// A start makes it the Coordinator's saved agent.
    pub saved: bool,
    /// The tab of a past conversation opened again. None: it cannot be opened.
    pub past_title: Option<&'static str>,
}

pub(crate) struct Tools {
    /// Its launch arguments for the CLI at this quoted path.
    pub args: fn(&str) -> Vec<String>,
    /// With one of these options it runs elsewhere and cannot reach Tyller.
    pub unless: &'static [&'static str],
}

/// Any other agent, also one the person added.
const PLAIN: Worker = Worker {
    id: "",
    program: "",
    full_access: &[],
    auto: &[],
    decided: None,
    tools: None,
    trust: None,
    by_hand: None,
    snapshot: false,
    model: true,
    resume: true,
    saved: true,
    past_title: None,
};

pub(super) const SKIP: &str = "--dangerously-skip-permissions";

static WORKERS: &[Worker] = &[
    Worker {
        id: "claude",
        program: "claude",
        full_access: &[(
            SKIP,
            &[
                "--permission-mode",
                "--allow-dangerously-skip-permissions",
                "--permission-prompts",
                "--permission-prompt-tool",
            ],
        )],
        auto: &["--permission-mode", "auto"],
        tools: Some(Tools {
            args: reach::option_args,
            unless: &[],
        }),
        trust: Some(trust::PROJECTS),
        past_title: Some("Claude Code"),
        ..PLAIN
    },
    Worker {
        id: "openclaude",
        program: "openclaude",
        full_access: &[(
            SKIP,
            &[
                "--yolo",
                "--permission-mode",
                "--allow-dangerously-skip-permissions",
            ],
        )],
        auto: &["--permission-mode", "auto"],
        tools: Some(Tools {
            args: reach::option_args,
            unless: &[],
        }),
        ..PLAIN
    },
    Worker {
        id: "codex",
        program: "codex",
        full_access: &[(
            "--dangerously-bypass-approvals-and-sandbox",
            &[
                "--yolo",
                "--approve-for-me",
                "--not-so-yolo",
                "--full-auto",
                "-a",
                "--ask-for-approval",
                "-s",
                "--sandbox",
            ],
        )],
        auto: &["--approve-for-me"],
        decided: Some(sets_approval),
        tools: Some(Tools {
            args: reach::config_args,
            unless: &["--remote", "--cloud"],
        }),
        past_title: Some("Codex"),
        ..PLAIN
    },
    Worker {
        id: "antigravity",
        program: "agy",
        full_access: &[(
            SKIP,
            &[
                "--sandbox",
                "-sandbox",
                "--mode",
                "-mode",
                "-dangerously-skip-permissions",
            ],
        )],
        auto: &["--mode", "auto"],
        trust: Some(trust::WORKSPACES),
        ..PLAIN
    },
    Worker {
        id: "commandcode",
        program: "commandcode",
        full_access: &[
            ("--trust", &["-t"]),
            (
                "--yolo",
                &[SKIP, "--permission-mode", "--plan", "--accept-edits"],
            ),
            ("--skip-onboarding", &[]),
        ],
        ..PLAIN
    },
    Worker {
        id: "grok",
        program: "grok",
        full_access: &[(
            "--permission-mode bypassPermissions",
            &["--always-approve", "--yolo", SKIP],
        )],
        ..PLAIN
    },
    Worker {
        id: "opencode",
        program: "opencode",
        full_access: &[("--auto", &[])],
        ..PLAIN
    },
    Worker {
        id: "kilo",
        program: "kilo",
        full_access: &[("--auto", &[])],
        ..PLAIN
    },
    Worker {
        id: "freebuff",
        program: "freebuff",
        by_hand: Some(&["freebuff", "freebuff-auth run auto"]),
        snapshot: true,
        model: false,
        resume: false,
        saved: false,
        ..PLAIN
    },
    #[cfg(test)]
    fixture::WORKER,
];

pub(crate) fn worker(id: &str) -> &'static Worker {
    static OTHER: Worker = PLAIN;
    WORKERS.iter().find(|w| w.id == id).unwrap_or(&OTHER)
}

pub(super) fn of_program(name: &str) -> Option<&'static Worker> {
    WORKERS.iter().find(|w| w.program == name)
}

fn sets_approval(args: &[String]) -> bool {
    args.iter().any(|word| {
        let value = word
            .strip_prefix("--config=")
            .or_else(|| word.strip_prefix("-c"))
            .unwrap_or(word);
        matches!(
            value.trim_start_matches('=').split('=').next(),
            Some("approval_policy" | "sandbox_mode" | "approvals_reviewer" | "permissions.default")
        )
    })
}

#[cfg(test)]
mod fixture;

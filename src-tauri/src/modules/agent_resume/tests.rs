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
        permission: tyller_state::settings::AgentPermission::Full,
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
        argv(
            "claude",
            "/opt/claude",
            &["--permission-mode", "plan", "--effort=high"]
        ),
        [
            "/opt/claude",
            "--permission-mode",
            "plan",
            "--effort=high",
            "--resume",
            "s-1",
            "--model",
            "m",
            "next task"
        ]
    );
    assert_eq!(
        argv("codex", "codex", &["--yolo", "-c", "a=b"]),
        [
            "codex",
            "resume",
            "--yolo",
            "-c",
            "a=b",
            "s-1",
            "--model",
            "m",
            "next task"
        ]
    );
    assert_eq!(
        argv(
            "openclaude",
            "openclaude",
            &["--yolo", "--provider", "openai"]
        ),
        [
            "openclaude",
            "--yolo",
            "--provider",
            "openai",
            "--resume",
            "s-1",
            "--model",
            "m",
            "next task"
        ]
    );
    assert_eq!(
        argv("commandcode", "/opt/commandcode", &["--yolo", "--trust"]),
        [
            "/opt/commandcode",
            "--skip-onboarding",
            "--yolo",
            "--trust",
            "--session",
            "s-1",
            "--model",
            "m",
            "next task"
        ]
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
        assert_eq!(
            continue_args(id, &agent(program, args), "s-1"),
            None,
            "{program} {args:?}"
        );
    }
    assert_eq!(
        continue_args("claude", &agent("claude", &[]), "--last"),
        None
    );
    let manual = ResolvedAgent {
        brief: AgentBrief::Manual { auto: false },
        ..agent("claude", &[])
    };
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
        crate::modules::agent_adapters::launch(agent, model, "next task", &[])
            .unwrap()
            .argv
    };
    let opencode = |args: &[&str]| ResolvedAgent {
        model_flag: None,
        ..flagged("/opt/opencode", args, "--prompt")
    };
    assert_eq!(
        argv("opencode", opencode(&[]), None),
        [
            "/opt/opencode",
            "--auto",
            "--session",
            "ses_1",
            "--prompt",
            "next task"
        ]
    );
    assert_eq!(
        argv(
            "opencode",
            opencode(&["--auto", "--log-level", "warn"]),
            None
        ),
        [
            "/opt/opencode",
            "--auto",
            "--log-level",
            "warn",
            "--session",
            "ses_1",
            "--prompt",
            "next task"
        ]
    );
    let agy = |args: &[&str]| flagged("agy", args, "--prompt-interactive");
    assert_eq!(
        argv("antigravity", agy(&[]), None),
        [
            "agy",
            "--dangerously-skip-permissions",
            "--conversation",
            "ses_1",
            "--prompt-interactive",
            "next task"
        ]
    );
    assert_eq!(
        argv("antigravity", agy(&["--sandbox", "--mode=plan"]), Some("m")),
        [
            "agy",
            "--sandbox",
            "--mode=plan",
            "--conversation",
            "ses_1",
            "--model",
            "m",
            "--prompt-interactive",
            "next task"
        ]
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
        &["--continue"][..],
        &["-c"],
        &["--session", "ses_2"],
        &["-s", "ses_2"],
        &["--session=ses_2"],
        &["--prompt", "x"],
        &["--server", "http://x"],
        &["--standalone"],
        &["run"],
        &["/other/folder"],
        &["--made-up"],
        &["--log-level"],
        &[""],
    ] {
        refused("opencode", &flagged("opencode", args, "--prompt"), "ses_1");
    }
    for args in [
        &["--continue"][..],
        &["--conversation", "x"],
        &["--resume=x"],
        &["-r", "x"],
        &["--new-project"],
        &["--project", "x"],
        &["--remote-agent"],
        &["--print"],
    ] {
        refused(
            "antigravity",
            &flagged("agy", args, "--prompt-interactive"),
            "ses_1",
        );
    }
    for bad in ["", "-x", "--continue", "a b", "a;b"] {
        refused("opencode", &flagged("opencode", &[], "--prompt"), bad);
    }
    for (program, flag) in [
        ("npx", "--prompt"),
        ("my-opencode", "--prompt"),
        ("opencode", "-p"),
    ] {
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
    for (id, program) in [
        ("custom-1", "command-code"),
        ("claude", "codex"),
        ("opencode", "npx"),
    ] {
        assert_eq!(hook_name(id, program), id);
    }
}

#[test]
fn resume_line_for_ref_parses_agent_and_id() {
    let resume_line_for = |r| super::resume_line_for(r, &Default::default(), "local");
    let ok = tyller_state::workspace::AgentSessionRef {
        agent: "codex".into(),
        session_id: "abc-123".into(),
    };
    assert_eq!(
        resume_line_for(&ok).as_deref(),
        Some("codex --dangerously-bypass-approvals-and-sandbox resume abc-123")
    );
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

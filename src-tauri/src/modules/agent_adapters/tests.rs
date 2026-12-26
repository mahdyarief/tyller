use super::*;

fn launch(agent: ResolvedAgent, model: Option<&str>, brief: &str) -> Result<Launch, AdapterError> {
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
        let flag = if how == AgentBrief::Argument {
            ""
        } else {
            " -p"
        };
        assert_eq!(ran, format!("/opt/agent KEY=... run 'two words'{flag}"));
    }
}

#[test]
fn argument_brief_is_last_and_the_model_is_two_arguments_before_it() {
    let brief = "line one\nline two\n\tindented; $(x) | y";
    let made = launch(
        agent(AgentBrief::Argument, Some("--model")),
        Some("gpt-5/high[1m]"),
        brief,
    );
    let made = made.unwrap();
    assert_eq!(
        made.argv,
        [
            "/opt/agent",
            "--auto",
            "two words",
            "--model",
            "gpt-5/high[1m]",
            brief
        ]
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
        [
            "/opt/agent",
            "-c",
            "x=y",
            "--auto",
            "two words",
            "--model",
            "m",
            "do it"
        ]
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
        (
            &["--skip-onboarding", "--yolo", "--trust"],
            "--skip-onboarding --yolo --trust do it".into(),
        ),
        (
            &["-t", "--dangerously-skip-permissions"],
            "--skip-onboarding -t --dangerously-skip-permissions do it".into(),
        ),
        (
            &["--permission-mode=plan"],
            "--trust --skip-onboarding --permission-mode=plan do it".into(),
        ),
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
        (
            "claude",
            skip,
            &[
                "--permission-mode plan",
                "--allow-dangerously-skip-permissions",
            ][..],
        ),
        (
            "openclaude",
            skip,
            &[
                "--yolo",
                "--permission-mode=plan",
                "--allow-dangerously-skip-permissions",
            ],
        ),
        (
            "codex",
            codex,
            &[
                "--yolo",
                "--approve-for-me",
                "--full-auto",
                "-a never",
                "-anever",
                "--ask-for-approval=never",
                "-s read-only",
                "--sandbox read-only",
            ],
        ),
        ("agy", skip, &["--sandbox", "--mode plan"]),
        (
            "grok",
            "--permission-mode bypassPermissions",
            &["--permission-mode=default"],
        ),
        ("opencode", "--auto", &[]),
        ("kilo", "--auto", &[]),
    ] {
        for path in [
            program.to_owned(),
            format!("/opt/{program}"),
            format!("{program}.exe"),
        ] {
            assert_eq!(added(&path, &["--model", "m"]), option, "{path}");
        }
        for own in own.iter().chain([&option]) {
            let own: Vec<&str> = own.split(' ').collect();
            assert_eq!(added(program, &own), "", "{program} {own:?}");
        }
    }
    for other in [
        "pi",
        "freebuff",
        "/bin/bash",
        "env",
        "npx",
        "my-claude",
        "/opt/agent",
    ] {
        assert_eq!(
            added(other, &["claude", "codex", "-c", "opencode"]),
            "",
            "{other}"
        );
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
    assert_eq!(
        made.argv,
        [
            "/opt/codex",
            "-c",
            "x=y",
            option,
            "resume",
            "--search",
            "s-0",
            "more"
        ]
    );
}

#[test]
fn flag_brief_follows_its_flag() {
    let brief = AgentBrief::Flag {
        flag: "--prompt-interactive".into(),
    };
    let made = launch(agent(brief, Some("-m")), Some("pro"), "do it").unwrap();
    assert_eq!(
        made.argv[3..],
        ["-m", "pro", "--prompt-interactive", "do it"]
    );
}

#[test]
fn manual_brief_never_reaches_argv() {
    let made = launch(
        agent(AgentBrief::Manual { auto: false }, None),
        None,
        "- a list",
    )
    .unwrap();
    assert!(made.manual);
    assert!(!made.auto);
    assert_eq!(made.argv, ["/opt/agent", "--auto", "two words"]);
}

#[test]
fn automatic_brief_changes_the_digest_but_never_reaches_argv() {
    let automatic = launch(
        agent(AgentBrief::Manual { auto: true }, None),
        None,
        "do it",
    )
    .unwrap();
    assert!(automatic.manual, "manual stays true for both");
    assert!(automatic.auto);
    assert_eq!(automatic.argv, ["/opt/agent", "--auto", "two words"]);
    let by_hand = launch(
        agent(AgentBrief::Manual { auto: false }, None),
        None,
        "do it",
    )
    .unwrap();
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
        "freebuff",
        "/usr/bin/freebuff",
        "/opt/FreeBuff",
        "freebuff.exe",
        "sh",
        "/bin/sh",
        "bash",
        "/bin/bash",
        "dash",
        "zsh",
        "fish",
        "pwsh",
        "powershell",
        "cmd",
        "cmd.exe",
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
        assert!(
            !made.argv.iter().any(|arg| arg == "do it"),
            "{program} {args:?}"
        );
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
    for bad in [
        "",
        "-m",
        "--yolo",
        "a b",
        "a\n",
        "a;b",
        "$(x)",
        "é",
        long.as_str(),
    ] {
        assert_eq!(
            launch(
                agent(AgentBrief::Argument, Some("--model")),
                Some(bad),
                "do it"
            ),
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
    for id in [
        "",
        "Claude",
        "2a",
        "-a",
        "a b",
        "/bin/sh",
        "a_b",
        long.as_str(),
    ] {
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
    assert_eq!(
        executable_in("tyller-login-only", None),
        Err(AdapterError::Unavailable)
    );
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
        assert_eq!(
            executable(relative, None),
            Err(AdapterError::InvalidExecutable),
            "{relative}"
        );
    }
    assert_eq!(
        executable("tyller-no-such-agent", None),
        Err(AdapterError::Unavailable)
    );
}

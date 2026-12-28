use super::*;
use serde_json::{json, Value};

#[test]
fn terminals_know_the_agents_in_settings() {
    use tyller_pty_core::agent_detect::command_agent;
    let found = |stored: Value, line: &str| command_agent(line, &known_agents(&settings(stored)));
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
        ("my-agy", "antigravity"),
        ("agy-box", "antigravity"),
        ("agy", "antigravity"),
        ("grok", "grok"),
        ("aider --y", "custom-1"),
        ("freebuff-auth run auto", "freebuff"),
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
    let publish = follow_settings(move |_, _| {
        seen.fetch_add(1, Ordering::Relaxed);
    });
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
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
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
    assert_eq!(
        agent.brief,
        AgentBrief::Flag {
            flag: "--prompt-interactive".into()
        }
    );
    assert_eq!(agent.model_flag.as_deref(), Some("--model"));
    let agent = resolve(&Settings::default(), "freebuff", "local").unwrap();
    assert_eq!(
        (agent.brief, agent.model_flag),
        (AgentBrief::Manual { auto: false }, None)
    );
}

#[test]
fn a_stored_brief_never_reaches_the_arguments_of_freebuff() {
    use crate::modules::agent_adapters::{check_model, launch, reach};
    for brief in [
        json!({"kind": "argument"}),
        json!({"kind": "flag", "flag": "--prompt"}),
    ] {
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
            assert!(
                check_model(&agent, Some("m")).is_err(),
                "{id} takes no model"
            );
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
            .args([
                "--ignored",
                "--exact",
                "modules::agent_command::tests::service_child",
            ])
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .env("EXPECTED", bin.join(FREEBUFF_AUTH));
        if !shell.is_empty() {
            child.env("SHELL", shell);
        }
        let out = child.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{shell}: {text}"
        );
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
    assert_eq!(
        resolve(&settings, "claude", "ssh:box").unwrap().program,
        "/opt/claude"
    );
    assert_eq!(
        resolve(&settings, "claude", "ssh:other").unwrap().args,
        ["--a"]
    );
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
    let agent =
        claude(r#"A=1 B="two words" ccr code 'it is' "say \"hi\"" x=y '' '$HOME|' a\ b"#).unwrap();
    assert_eq!(
        agent.env,
        [("A".into(), "1".into()), ("B".into(), "two words".into())]
    );
    assert_eq!(agent.program, "ccr");
    assert_eq!(
        agent.args,
        ["code", "it is", "say \"hi\"", "x=y", "", "$HOME|", "a b"]
    );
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
        "claude | tee log",
        "claude && ls",
        "claude || ls",
        "claude; ls",
        "claude &",
        "claude > out",
        "claude < in",
        "$AGENT",
        "claude $HOME",
        "claude \"$HOME\"",
        "claude ${A}",
        "$(which claude)",
        "claude `id`",
        "claude \"`id`\"",
        "(claude)",
        "{ claude; }",
        "claude *.md",
        "claude a?",
        "claude [ab]",
        "~/bin/claude",
        "A=~/x claude",
        "claude # note",
        "! claude",
        "claude 'open",
        "claude \"open",
        "claude \\",
        "A=1",
        "''",
        "exec claude",
        "command claude",
        "source x",
        ". x",
        "eval claude",
        "alias a",
        "cd x",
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

#[test]
fn permissions_follow_host_defaults_overrides_and_workspace_on_resume() {
    assert_eq!(
        Settings::default().agent_preferences("codex", false).0,
        AgentPermission::Full
    );
    use crate::modules::agent_resume::resume_line_for;
    use tyller_state::workspace::AgentSessionRef;
    let stored = json!({"interactive":"full","workers":"ask","overrides":{
        "codex":{"interactive":"auto","arguments":"--model 'two words'",
                 "workspaceCommands":{"ssh:box":"codex --sandbox=read-only","wsl:dev":"/opt/codex"}}
    }});
    let s = settings(stored);
    let reference = AgentSessionRef {
        agent: "codex".into(),
        session_id: "sid".into(),
    };
    for (scope, expected) in [
        (
            "local",
            "codex --approve-for-me --model 'two words' resume sid",
        ),
        (
            "wsl:dev",
            "/opt/codex --approve-for-me --model 'two words' resume sid",
        ),
        (
            "ssh:box",
            "codex --sandbox=read-only --model 'two words' resume sid",
        ),
    ] {
        assert_eq!(
            resume_line_for(&reference, &s, scope).as_deref(),
            Some(expected)
        );
        let agent = resolve(&s, "codex", scope).unwrap();
        assert_eq!(agent.permission, AgentPermission::Ask);
        assert_eq!(agent.args.last().unwrap(), "two words");
    }
    assert_eq!(s.agent_preferences("kilo", false).0, AgentPermission::Full);
    assert_eq!(
        Settings::default().agent_preferences("kilo", true).0,
        AgentPermission::Full
    );
}

#[test]
fn permission_conflicts_and_quoted_arguments_are_literal() {
    use AgentPermission::*;
    let preview = |id: &str, command: &str, extra: &str| {
        agent_launch_preview(
            id.into(),
            command.into(),
            extra.into(),
            "ssh:box".into(),
            Auto,
            Full,
        )
    };
    for arg in [
        "-anever",
        "--sandbox=read-only",
        "--approve-for-me",
        "-c approval_policy=never",
        "--config=sandbox_mode=read-only",
    ] {
        let (tab, worker, own) = preview("codex", "codex", arg).unwrap();
        assert!(own);
        assert_eq!(tab, worker);
        assert_eq!(tab, format!("codex {arg}"));
    }
    assert!(preview("codex", "codex", "'unfinished").is_err());
    assert!(preview("codex", "codex", "; exit").is_err());
    let (line, worker, _) = preview("custom-one", "mine", r#"'$(echo hi)' "O'Reilly" ''"#).unwrap();
    assert_eq!(line, worker);
    assert_eq!(
        split_command(&line, false).unwrap().1,
        ["mine", "$(echo hi)", "O'Reilly", ""]
    );
    assert_eq!(
        preview("freebuff", "freebuff", "--bad").unwrap().0,
        "freebuff"
    );
    assert_eq!(
        preview("codex", "freebuff-auth run auto", "--bad")
            .unwrap()
            .1,
        "freebuff-auth run auto"
    );
    assert_eq!(effective_mode("claude", Full, "ssh:root@box"), Ask);
}

#[test]
fn auto_is_only_added_by_supported_programs() {
    use super::super::agent_adapters::permission_args;
    use AgentPermission::*;
    for (program, auto) in [
        ("codex", "--approve-for-me"),
        ("claude", "--permission-mode auto"),
        ("openclaude", "--permission-mode auto"),
        ("agy", "--mode auto"),
        ("grok", ""),
        ("pi", ""),
        ("commandcode", ""),
        ("freebuff", ""),
        ("kilo", ""),
        ("opencode", ""),
    ] {
        assert!(permission_args(program, &[], Ask).is_empty());
        let added = permission_args(program, &[], Auto);
        assert_eq!(added.join(" "), auto);
        assert!(permission_args(program, &added, Auto).is_empty());
    }
}

#[test]
fn stored_worker_settings_and_preview_agree_without_changing_engine_commands() {
    use super::super::agent_adapters::launch;
    let disk = json!({"cliAgents": {"stored": {
        "interactive":"full","workers":"ask",
        "overrides":{"codex":{"command":"codex --search","arguments":"--model 'my model'","workers":"auto"}},
        "custom":[{"id":"mine","label":"Mine","command":"codex","arguments":"--search"}]
    }}});
    let settings = Settings::from_store(disk.as_object().unwrap().clone());
    let base = settings.agent_launch("codex", "local").unwrap();
    assert_eq!(base.command, "codex --search");
    let agent = resolve(&settings, "codex", "local").unwrap();
    let (mode, extra) = settings.agent_preferences("codex", true);
    let (_, worker, own) = agent_launch_preview(
        "codex".into(),
        base.command,
        extra.into(),
        "local".into(),
        AgentPermission::Full,
        mode,
    )
    .unwrap();
    assert!(!own);
    let made = launch(agent, None, "task", &[]).unwrap();
    assert_eq!(
        made.argv,
        [
            "codex",
            "--approve-for-me",
            "--search",
            "--model",
            "my model",
            "task"
        ]
    );
    assert_eq!(split_command(&worker, false).unwrap().1, made.argv[..5]);
    let custom = resolve(&settings, "mine", "local").unwrap();
    assert_eq!(custom.args, ["--search"]);
    assert_eq!(custom.permission, AgentPermission::Ask);
    let (interactive, args) = settings.agent_preferences("mine", false);
    let (tab, worker, own) = agent_launch_preview(
        "mine".into(),
        custom.program,
        args.into(),
        "local".into(),
        interactive,
        custom.permission,
    )
    .unwrap();
    assert!(!own);
    assert_eq!(
        tab,
        "codex --dangerously-bypass-approvals-and-sandbox --search"
    );
    assert_eq!(worker, "codex --search");
}

#[test]
fn custom_agents_inherit_by_program_unless_the_owner_chose() {
    use AgentPermission::*;
    let preview = |command: &str, args: &str| {
        agent_launch_preview(
            "custom-abcd".into(),
            command.into(),
            args.into(),
            "local".into(),
            Ask,
            Full,
        )
        .unwrap()
    };
    let (tab, worker, own) = preview("/opt/opencode", "--print-logs");
    assert_eq!(tab, "/opt/opencode --print-logs");
    assert_eq!(worker, "/opt/opencode --auto --print-logs");
    assert!(!own);
    for (command, args) in [
        ("codex --sandbox read-only", ""),
        ("codex", "--sandbox read-only"),
    ] {
        let (tab, worker, own) = preview(command, args);
        assert!(own);
        assert_eq!(worker, "codex --sandbox read-only");
        assert_eq!(tab, worker);
    }
}

use super::*;

/// The brief of a worker in the Space "Shop" without a task number.
fn whole(name: &str, text: &str, reach: Reach<'_>) -> String {
    let brief = WorkerBrief {
        space: "Shop".into(),
        name: name.into(),
        title: text.into(),
        reports: reach::reports(reach, false),
        text: text.into(),
        ..Default::default()
    };
    brief.render()
}

#[test]
fn title_defaults_to_the_first_line_and_enforces_limits() {
    assert_eq!(
        resolve_title(None, "\n  first line  \nsecond").unwrap(),
        "first line"
    );
    let long = "x".repeat(100);
    let cut = resolve_title(None, &long).unwrap();
    assert_eq!(cut.chars().count(), MAX_TITLE_CHARS);
    assert!(cut.chars().all(|c| c == 'x'));
    assert!(resolve_title(Some(&"t".repeat(81)), "b").is_err());
    assert_eq!(
        resolve_title(Some(&"t".repeat(80)), "b").unwrap(),
        "t".repeat(80)
    );
    for bad in ["", "   ", "two\nlines", "tab\there"] {
        assert!(resolve_title(Some(bad), "b").is_err(), "{bad:?}");
    }
}

#[test]
fn the_report_line_is_in_the_review_and_the_argv_once_and_absent_without_a_bound_coordinator() {
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let task = Member {
        provider: "codex".into(),
        tab_name: "review".into(),
        brief: "do the work".into(),
        ..Member::default()
    };
    let look = |coordinator: Option<Owner>, team: &Team| {
        let scope = ReviewScope {
            space: "Shop",
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator,
            cli: None,
        };
        review(
            &scope,
            team,
            &settings("--safe"),
            std::slice::from_ref(&task),
            &[],
        )
        .unwrap()
    };
    let line = reach::reports(Reach::Cli(None), false);
    let bound = look(Some(Owner::Terminal(7)), &team);
    assert_eq!(bound.members[0].brief.matches(&line).count(), 1);
    let argv = bound.launches[0].argv.join("\0");
    assert_eq!(argv.matches(&line).count(), 1);
    let absent = look(None, &team);
    assert!(!absent.members[0].brief.contains(&line));
    assert!(!absent.launches[0].argv.join("\0").contains(&line));
    let mcp_off = look(
        Some(Owner::Terminal(7)),
        &Team {
            mcp: false,
            ..Team::default()
        },
    );
    assert!(!mcp_off.members[0].brief.contains(&line));
    assert_ne!(bound.digest, absent.digest);
    // The size limit counts the line.
    let huge = Member {
        brief: "x".repeat(16 * 1024 - 10),
        ..task.clone()
    };
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator: Some(Owner::Terminal(7)),
        cli: None,
    };
    let error = review(&scope, &team, &settings("--safe"), &[huge], &[])
        .err()
        .unwrap();
    assert_eq!(error, "prompt_too_large");
}

#[test]
fn the_title_is_part_of_the_reviewed_content() {
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator: None,
        cli: None,
    };
    let member = Member {
        provider: "codex".into(),
        tab_name: "a".into(),
        brief: "first\nsecond".into(),
        ..Member::default()
    };
    let digest = |m: &Member| {
        review(
            &scope,
            &team,
            &settings("--safe"),
            std::slice::from_ref(m),
            &[],
        )
        .unwrap()
        .digest
    };
    let base = digest(&member);
    let titled = Member {
        title: Some("another".into()),
        ..member.clone()
    };
    assert_ne!(base, digest(&titled));
    let explicit = Member {
        title: Some("first".into()),
        ..member.clone()
    };
    assert_eq!(
        base,
        digest(&explicit),
        "an explicit default is the same reviewed content"
    );
    let invalid = Member {
        title: Some("t".repeat(81)),
        ..member.clone()
    };
    let scope2 = scope;
    let fails = review(&scope2, &team, &settings("--safe"), &[invalid], &[]).err();
    assert_eq!(fails.as_deref(), Some("invalid_params"));
}

#[test]
fn independent_workers_can_share_a_provider_but_not_an_alias() {
    let member = |name: &str| Member {
        provider: "codex".into(),
        brief: "run checks".into(),
        tab_name: name.into(),
        ..Member::default()
    };
    assert!(check_batch(&[]).is_err());
    assert!(check_batch(&[member("one")]).is_ok());
    let team = ["one", "two", "three", "four", "five"].map(member);
    assert!(check_batch(&team[..4]).is_ok());
    assert!(check_batch(&team).is_err());
    assert!(check_batch(&[member("one"), member("ONE")]).is_err());
}

/// Settings whose codex command is this test binary, so it always exists.
pub(in super::super) fn settings(args: &str) -> Settings {
    let own = std::env::current_exe().unwrap();
    let mut settings = Settings::default();
    let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": {
        "codex": {"command": format!("'{}' {args}", own.display())}
    }}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    settings
}

pub(in super::super) fn copy_program(dir: &std::path::Path, name: &str) -> String {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let path = dir.join(file);
    std::fs::write(&path, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::canonicalize(&path)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

pub(in super::super) fn named_settings(
    dir: &std::path::Path,
    provider: &str,
    args: &str,
) -> (Settings, String, String) {
    let program = copy_program(dir, provider);
    let command = if args.is_empty() {
        format!("'{program}'")
    } else {
        format!("'{program}' {args}")
    };
    let mut overrides = serde_json::Map::new();
    overrides.insert(provider.to_owned(), serde_json::json!({"command": command}));
    let mut settings = Settings::default();
    let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    (settings, program, command)
}

#[test]
fn approval_binds_scope_content_and_resolved_command() {
    let scope = |root, session, epoch, coordinator| ReviewScope {
        space: "Shop",
        root,
        session,
        epoch,
        coordinator,
        cli: None,
    };
    let base = scope("/root", "doc", 1, Some(Owner::Terminal(7)));
    let team = Team::default();
    let task = Member {
        provider: "codex".into(),
        tab_name: "review".into(),
        brief: "one\ntwo".into(),
        ..Member::default()
    };
    let digest = |s: &ReviewScope, team: &Team, args: &str, task: &Member| {
        review(s, team, &settings(args), std::slice::from_ref(task), &[])
            .unwrap()
            .digest
    };
    let shown = digest(&base, &team, "--safe", &task);
    let bot = scope(
        "/root",
        "doc",
        1,
        Some(Owner::Bot(
            super::super::coordinator_bot::SpaceKey {
                id: "space".into(),
                root: "/root".into(),
            },
            1,
        )),
    );
    assert_ne!(shown, digest(&bot, &team, "--safe", &task));
    assert_eq!(shown, digest(&base, &team, "--safe", &task));
    for other in [
        scope("/other", "doc", 1, Some(Owner::Terminal(7))),
        scope("/root", "other", 1, Some(Owner::Terminal(7))),
        scope("/root", "doc", 3, Some(Owner::Terminal(7))),
        scope("/root", "doc", 1, None),
    ] {
        assert_ne!(shown, digest(&other, &team, "--safe", &task));
    }
    assert_ne!(shown, digest(&base, &team, "--yolo", &task));
    let edited = Team {
        revision: 1,
        ..Team::default()
    };
    assert_ne!(shown, digest(&base, &edited, "--safe", &task));
    for changed in [
        Member {
            brief: "one".into(),
            ..task.clone()
        },
        Member {
            model: Some("gpt-5".into()),
            ..task.clone()
        },
    ] {
        assert_ne!(shown, digest(&base, &team, "--safe", &changed));
    }
}

#[test]
fn review_refuses_unknown_agents_shell_commands_and_option_models() {
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "doc",
        epoch: 1,
        coordinator: None,
        cli: None,
    };
    let error = |args: &str, provider: &str, model: Option<&str>| {
        let task = Member {
            provider: provider.into(),
            model: model.map(Into::into),
            tab_name: "a".into(),
            brief: "b".into(),
            ..Member::default()
        };
        review(&scope, &Team::default(), &settings(args), &[task], &[])
            .err()
            .unwrap()
    };
    assert!(error("", "missing", None).starts_with("unknown_agent: "));
    assert!(error("| tee log", "codex", None).starts_with("unsupported_command: "));
    assert_eq!(error("", "codex", Some("--yolo")), "invalid_params");
    assert_eq!(error("", "/bin/sh", None), "invalid_provider");
}

#[cfg(unix)]
#[test]
fn the_last_path_in_the_command_decides_the_program() {
    use std::os::unix::fs::PermissionsExt;
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for dir in [&old, &new] {
        let program = dir.path().join("tyller-two-folders");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "doc",
        epoch: 1,
        coordinator: None,
        cli: None,
    };
    let task = Member {
        provider: "codex".into(),
        tab_name: "a".into(),
        brief: "b".into(),
        ..Member::default()
    };
    let launch = |command: &str| {
        let mut settings = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": {
            "codex": {"command": command}
        }}}});
        settings
            .apply_patch(patch.as_object().unwrap().clone())
            .unwrap();
        review(
            &scope,
            &Team::default(),
            &settings,
            std::slice::from_ref(&task),
            &[],
        )
        .map(|mut r| r.launches.remove(0))
    };
    let (old, new) = (old.path().display(), new.path().display());
    let command = format!("PATH={old} PATH={new} tyller-two-folders");
    let made = launch(&command).unwrap();
    let program = format!("{new}/tyller-two-folders");
    assert_eq!(made.argv[0], program);
    assert_eq!(made.command, format!("{command} (starts {program})"));
    // An absolute program already says what starts.
    let command = format!("PATH={old} {program}");
    assert_eq!(launch(&command).unwrap().command, command);
    assert_eq!(
        launch("tyller-two-folders").err().unwrap(),
        "CLI unavailable"
    );
}

/// Read as from tyller-settings.json: only what is under `stored` counts.
#[test]
fn a_stored_command_of_any_built_in_agent_reaches_the_worker() {
    let dir = tempfile::tempdir().unwrap();
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "doc",
        epoch: 1,
        coordinator: None,
        cli: None,
    };
    for (id, args) in [
        ("claude", "--dangerously-skip-permissions --verbose"),
        (
            "codex",
            "--dangerously-bypass-approvals-and-sandbox --search",
        ),
        ("openclaude", "--dangerously-skip-permissions --verbose"),
        ("commandcode", "--trust --yolo --skip-onboarding"),
    ] {
        let program = copy_program(dir.path(), id);
        let command = format!("'{program}' {args}");
        let overrides = serde_json::json!({"overrides": {id: {"command": command}}});
        let read = |agents: serde_json::Value| {
            let file = serde_json::json!({"cliAgents": agents});
            Settings::from_store(file.as_object().unwrap().clone())
        };
        let task = Member {
            provider: id.into(),
            tab_name: "a".into(),
            brief: "b".into(),
            ..Member::default()
        };
        let settings = read(serde_json::json!({"stored": overrides}));
        let made = review(&scope, &Team::default(), &settings, &[task], &[]).unwrap();
        let expected: Vec<&str> = std::iter::once(program.as_str())
            .chain(args.split(' '))
            .chain(["b"])
            .collect();
        assert_eq!(made.launches[0].argv, expected);
        let misplaced = read(overrides).agent_launch(id, "local").unwrap();
        assert_eq!(misplaced.command, id);
    }
}

#[test]
fn rejects_caller_selected_identity_or_program() {
    let mut value = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot","action":{"kind":"list"}});
    assert!(serde_json::from_value::<Request>(value.clone()).is_ok());
    value["sessionId"] = "other".into();
    assert!(serde_json::from_value::<Request>(value).is_err());
    for field in [
        "executable",
        "command",
        "args",
        "env",
        "flag",
        "modelFlag",
        "sessionId",
        "conversation",
    ] {
        let mut member = serde_json::json!({"provider":"codex","tabName":"review","brief":"x"});
        assert!(serde_json::from_value::<Member>(member.clone()).is_ok());
        member[field] = "/other".into();
        assert!(serde_json::from_value::<Member>(member).is_err(), "{field}");
        let mut spawn =
            serde_json::json!({"name":"a","provider":"codex","brief":"x","requestId":"r"});
        assert!(tyller_control_protocol::public::validate("agent_spawn", spawn.clone()).is_ok());
        spawn[field] = "/other".into();
        assert!(
            tyller_control_protocol::public::validate("agent_spawn", spawn).is_err(),
            "{field}"
        );
    }
    let spawn = serde_json::json!({"name":"a","provider":"codex","brief":"x","requestId":"r","origin":"run-1"});
    assert!(tyller_control_protocol::public::validate("agent_spawn", spawn).is_err());
    // What the panel is shown cannot come back as input.
    let echoed = shown(&Member::default(), Some("codex --x"));
    assert_eq!(echoed["command"], "codex --x");
    assert!(serde_json::from_value::<Member>(echoed).is_err());
}
#[test]
fn approval_and_allowance_actions_are_strict_and_unknown_to_agents() {
    let parse = |action: serde_json::Value| {
        serde_json::from_value::<Request>(serde_json::json!({
            "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
        }))
    };
    assert!(parse(serde_json::json!({"kind":"allowSession","ids":["p1"],"commands":["codex"],"atOnce":3,"total":10})).is_ok());
    assert!(parse(serde_json::json!({"kind":"endAllow"})).is_ok());
    assert!(parse(serde_json::json!({"kind":"setApproval","mode":"always"})).is_ok());
    for bad in [
        serde_json::json!({"kind":"allowSession","ids":["p1"],"atOnce":3,"total":10}),
        serde_json::json!({"kind":"allowSession","ids":["p1"],"commands":["x"],"atOnce":3}),
        serde_json::json!({"kind":"setApproval","mode":"always","widen":true}),
    ] {
        assert!(parse(bad.clone()).is_err(), "{bad}");
    }
    for op in ["setApproval", "allowSession", "endAllow"] {
        assert!(
            tyller_control_protocol::public::validate(op, serde_json::json!({}))
                .unwrap_err()
                .starts_with("unsupported")
        );
    }
}

#[test]
fn set_task_status_requires_task_revision_and_status_and_allows_stop_worker() {
    let parse = |action: serde_json::Value| {
        serde_json::from_value::<Request>(serde_json::json!({
            "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
        }))
    };
    let request = parse(
        serde_json::json!({"kind":"setTaskStatus","task":3,"revision":5,"status":"canceled"}),
    )
    .unwrap();
    assert!(matches!(
        request.action,
        Action::SetTaskStatus { task: 3, revision: 5, ref status, stop_worker: false }
            if status == "canceled"
    ));
    let request = parse(serde_json::json!({
        "kind":"setTaskStatus","task":3,"revision":5,"status":"canceled","stopWorker":true
    }))
    .unwrap();
    assert!(matches!(
        request.action,
        Action::SetTaskStatus {
            task: 3,
            revision: 5,
            stop_worker: true,
            ..
        }
    ));
    let request =
        parse(serde_json::json!({"kind":"snoozeTask","task":3,"revision":5,"until":null})).unwrap();
    assert!(matches!(
        request.action,
        Action::SnoozeTask {
            task: 3,
            revision: 5,
            until: None
        }
    ));
    for bad in [
        serde_json::json!({"kind":"setTaskStatus","task":3,"revision":5,"status":"waiting","stopWorker":true,"extra":1}),
        serde_json::json!({"kind":"setTaskStatus","task":3,"revision":5}),
    ] {
        assert!(parse(bad.clone()).is_err(), "{bad}");
    }
    let member: Member = serde_json::from_value(
        serde_json::json!({"provider":"codex","tabName":"a","brief":"b","task":7}),
    )
    .unwrap();
    assert_eq!(member.task, Some(7));
    assert!(serde_json::from_value::<Member>(serde_json::json!({
        "provider":"codex","tabName":"a","brief":"b","task":"seven"
    }))
    .is_err());
}

#[test]
fn stop_run_requires_run_and_revision_only() {
    let value = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot",
        "action":{"kind":"stopRun","runId":"run","revision":2}});
    let request: Request = serde_json::from_value(value).unwrap();
    assert!(
        matches!(request.action, Action::StopRun { run_id, revision } if run_id == "run" && revision == 2)
    );
    let missing = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot",
        "action":{"kind":"stopRun","runId":"run"}});
    assert!(serde_json::from_value::<Request>(missing).is_err());
    let extra = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot",
        "action":{"kind":"stopRun","runId":"run","revision":2,"permissions":true}});
    assert!(serde_json::from_value::<Request>(extra).is_err());
}

#[test]
fn codex_gets_its_server_argument_before_owner_arguments_model_and_brief() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, program, command) = named_settings(dir.path(), "codex", "--yolo -c a=b");
    let cli = "/opt/tyller bin/tyller-cli";
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let member = Member {
        provider: "codex".into(),
        model: Some("m".into()),
        tab_name: "review".into(),
        brief: "do the work".into(),
        ..Default::default()
    };
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator: Some(Owner::Terminal(7)),
        cli: Some(cli),
    };
    let made = review(
        &scope,
        &team,
        &settings,
        std::slice::from_ref(&member),
        &[None],
    )
    .unwrap();
    let quoted = serde_json::to_string(cli).unwrap();
    let config = format!(
        "mcp_servers.tyller_pane={{command={quoted},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
    );
    let brief = whole("review", "do the work", Reach::Tools(cli));
    assert_eq!(
        made.launches[0].argv,
        [
            program.as_str(),
            "-c",
            config.as_str(),
            "--yolo",
            "-c",
            "a=b",
            "--model",
            "m",
            brief.as_str(),
        ]
    );
    assert_eq!(
        made.launches[0].command, command,
        "the preview command is the owner's text"
    );
}

#[test]
fn claude_gets_both_arguments_for_new_model_resume_and_owner_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, program, command) =
        named_settings(dir.path(), "claude", "--verbose --permission-mode plan");
    let cli = "/opt/tyller-cli";
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator: Some(Owner::Terminal(7)),
        cli: Some(cli),
    };
    let quoted = serde_json::to_string(cli).unwrap();
    let config = format!(
        "--mcp-config={{\"mcpServers\":{{\"tyller_pane\":{{\"command\":{quoted},\"args\":[\"mcp\"]}}}}}}"
    );
    let allowed = format!("--allowedTools={}", reach::claude_tools().join(","));
    let brief = whole("review", "do the work", Reach::Tools(cli));
    let look = |session: Option<&str>, model: Option<&str>| {
        let member = Member {
            provider: "claude".into(),
            model: model.map(Into::into),
            tab_name: "review".into(),
            brief: "do the work".into(),
            ..Default::default()
        };
        let resumes = [session.map(str::to_owned)];
        let made = review(&scope, &team, &settings, &[member], &resumes).unwrap();
        assert_eq!(made.launches[0].command, command);
        made.launches[0].argv.clone()
    };
    assert_eq!(
        look(None, None),
        [
            program.as_str(),
            config.as_str(),
            allowed.as_str(),
            "--verbose",
            "--permission-mode",
            "plan",
            brief.as_str(),
        ]
    );
    assert_eq!(
        look(None, Some("m")),
        [
            program.as_str(),
            config.as_str(),
            allowed.as_str(),
            "--verbose",
            "--permission-mode",
            "plan",
            "--model",
            "m",
            brief.as_str(),
        ]
    );
    assert_eq!(
        look(Some("s-1"), Some("m")),
        [
            program.as_str(),
            config.as_str(),
            allowed.as_str(),
            "--verbose",
            "--permission-mode",
            "plan",
            "--resume",
            "s-1",
            "--model",
            "m",
            brief.as_str(),
        ]
    );
}

#[test]
fn codex_resume_keeps_its_root_argument_and_the_owner_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, program, _) = named_settings(dir.path(), "codex", "--yolo -c a=b");
    let cli = "/opt/tyller-cli";
    let quoted = serde_json::to_string(cli).unwrap();
    let config = format!(
        "mcp_servers.tyller_pane={{command={quoted},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
    );
    let brief = whole("review", "do the work", Reach::Tools(cli));
    let member = Member {
        provider: "codex".into(),
        model: Some("m".into()),
        tab_name: "review".into(),
        brief: "do the work".into(),
        ..Default::default()
    };
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator: Some(Owner::Terminal(7)),
        cli: Some(cli),
    };
    let made = review(
        &scope,
        &Team {
            mcp: true,
            ..Team::default()
        },
        &settings,
        &[member],
        &[Some("s-1".into())],
    )
    .unwrap();
    assert!(made.continues[0]);
    assert_eq!(
        made.launches[0].argv,
        [
            program.as_str(),
            "-c",
            config.as_str(),
            "resume",
            "--yolo",
            "-c",
            "a=b",
            "s-1",
            "--model",
            "m",
            brief.as_str(),
        ]
    );
}

#[test]
fn wrapper_remote_agy_custom_and_freebuff_get_no_arguments_and_the_cli_text() {
    let cli = "/opt/tyller-cli";
    let brief = whole("review", "do", Reach::Cli(Some(cli)));
    let scope = ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator: Some(Owner::Terminal(7)),
        cli: Some(cli),
    };
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let member = |provider: &str| Member {
        provider: provider.into(),
        tab_name: "review".into(),
        brief: "do".into(),
        ..Default::default()
    };
    let look = |settings: &Settings, provider: &str| {
        review(&scope, &team, settings, &[member(provider)], &[None]).unwrap()
    };

    let dir = tempfile::tempdir().unwrap();
    let npx = copy_program(dir.path(), "npx");
    let mut overrides = serde_json::Map::new();
    overrides.insert(
        "codex".into(),
        serde_json::json!({"command": format!("'{npx}' codex")}),
    );
    let mut wrapper = Settings::default();
    let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
    wrapper
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let made = look(&wrapper, "codex");
    assert_eq!(
        made.launches[0].argv,
        [npx.as_str(), "codex", brief.as_str()]
    );
    assert_eq!(made.members[0].brief, brief);

    let dir = tempfile::tempdir().unwrap();
    let (remote, remote_program, _) = named_settings(dir.path(), "codex", "--remote");
    let made = look(&remote, "codex");
    assert_eq!(
        made.launches[0].argv,
        [
            remote_program.as_str(),
            "--dangerously-bypass-approvals-and-sandbox",
            "--remote",
            brief.as_str()
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let agy = copy_program(dir.path(), "agy");
    let mut overrides = serde_json::Map::new();
    overrides.insert(
        "antigravity".into(),
        serde_json::json!({"command": format!("'{agy}'")}),
    );
    let mut agy_settings = Settings::default();
    let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
    agy_settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let made = look(&agy_settings, "antigravity");
    assert_eq!(
        made.launches[0].argv,
        [
            agy.as_str(),
            "--dangerously-skip-permissions",
            "--prompt-interactive",
            brief.as_str()
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let codex_named = copy_program(dir.path(), "codex");
    let mut custom = Settings::default();
    let patch = serde_json::json!({"cliAgents": {"stored": {"custom": [{
        "id": "mine", "label": "Mine", "command": format!("'{codex_named}'"),
        "brief": {"kind": "argument"}
    }]}}});
    custom
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let made = look(&custom, "mine");
    assert_eq!(
        made.launches[0].argv,
        [
            codex_named.as_str(),
            "--dangerously-bypass-approvals-and-sandbox",
            brief.as_str()
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let (freebuff, freebuff_program, _) = named_settings(dir.path(), "freebuff", "");
    let made = look(&freebuff, "freebuff");
    assert_eq!(made.launches[0].argv, [freebuff_program.as_str()]);
    let started = &made.launches[0];
    assert!(started.manual && started.auto, "Tyller types it in");
    assert_eq!(made.members[0].brief, brief);
}

#[test]
fn tools_change_the_digest_and_not_the_preview_command() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, program, command) = named_settings(dir.path(), "codex", "--yolo");
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let look = |cli: Option<&str>| {
        let member = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: "do".into(),
            ..Default::default()
        };
        let scope = ReviewScope {
            space: "Shop",
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(Owner::Terminal(7)),
            cli,
        };
        review(&scope, &team, &settings, &[member], &[None]).unwrap()
    };
    let none = look(None);
    let one = look(Some("/opt/tyller-cli"));
    let other = look(Some("/opt/other/tyller-cli"));
    assert_ne!(none.digest, one.digest);
    assert_ne!(one.digest, other.digest);
    for reviewed in [&none, &one, &other] {
        assert_eq!(reviewed.launches[0].command, command);
        assert_eq!(reviewed.launches[0].argv[0], program);
    }
    assert!(!none.launches[0].argv.join("\0").contains("tyller_pane"));
    assert!(one.launches[0]
        .argv
        .join("\0")
        .contains("mcp_servers.tyller_pane="));
    assert_eq!(none.tools, [false]);
    assert_eq!(one.tools, [true]);
    assert_eq!(other.tools, [true]);
}

#[test]
fn review_tools_is_true_only_for_a_launch_that_really_gets_the_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, _, _) = named_settings(dir.path(), "codex", "");
    let cli = "/opt/tyller-cli";
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let member = Member {
        provider: "codex".into(),
        tab_name: "a".into(),
        brief: "do".into(),
        origin: Some("old".into()),
        ..Default::default()
    };
    let scope = |coordinator, cli| ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator,
        cli,
    };
    let fresh = review(
        &scope(Some(Owner::Terminal(7)), Some(cli)),
        &team,
        &settings,
        std::slice::from_ref(&member),
        &[None],
    )
    .unwrap();
    assert_eq!(fresh.tools, [true]);
    let continued = review(
        &scope(Some(Owner::Terminal(7)), Some(cli)),
        &team,
        &settings,
        std::slice::from_ref(&member),
        &[Some("s-1".into())],
    )
    .unwrap();
    assert!(continued.continues[0]);
    assert_eq!(continued.tools, [true]);
    assert!(continued.launches[0]
        .argv
        .join("\0")
        .contains("tyller_pane"));
    let unbound = review(
        &scope(None, Some(cli)),
        &team,
        &settings,
        std::slice::from_ref(&member),
        &[None],
    )
    .unwrap();
    assert_eq!(unbound.tools, [false]);
    let no_cli = review(
        &scope(Some(Owner::Terminal(7)), None),
        &team,
        &settings,
        std::slice::from_ref(&member),
        &[None],
    )
    .unwrap();
    assert_eq!(no_cli.tools, [false]);
    let wrapper_dir = tempfile::tempdir().unwrap();
    let npx = copy_program(wrapper_dir.path(), "npx");
    let mut overrides = serde_json::Map::new();
    overrides.insert(
        "codex".into(),
        serde_json::json!({"command": format!("'{npx}' codex")}),
    );
    let mut wrapper = Settings::default();
    let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
    wrapper
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let wrapped = review(
        &scope(Some(Owner::Terminal(7)), Some(cli)),
        &team,
        &wrapper,
        std::slice::from_ref(&member),
        &[None],
    )
    .unwrap();
    assert_eq!(wrapped.tools, [false]);
}

#[test]
fn the_start_adds_the_task_number_and_the_others_and_keeps_the_digest() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, _, _) = named_settings(dir.path(), "codex", "");
    let member = Member {
        provider: "codex".into(),
        tab_name: "a".into(),
        brief: "do".into(),
        ..Default::default()
    };
    let scope = |coordinator| ReviewScope {
        space: "Shop",
        root: "/root",
        session: "s",
        epoch: 1,
        coordinator,
        cli: Some("/opt/tyller-cli"),
    };
    let team = Team {
        mcp: true,
        ..Team::default()
    };
    let look = |scope: ReviewScope<'_>| {
        let member = std::slice::from_ref(&member);
        review(&scope, &team, &settings, member, &[None]).unwrap()
    };
    let mut made = look(scope(Some(Owner::Terminal(7))));
    let digest = made.digest.clone();
    let start = Start {
        task: Some(12),
        beside: vec!["web (claude, #13 Header)".into()],
        ..Start::default()
    };
    made.complete(0, start.clone());
    let brief = &made.members[0].brief;
    assert!(brief.contains("Your task is: #12 do\n"), "{brief}");
    assert!(brief.contains("own task: web (claude, #13 Header)."));
    assert_eq!(made.launches[0].argv.last(), Some(brief));
    assert_eq!(made.digest, digest);
    // Without a Coordinator the person's own words are the whole brief.
    let mut alone = look(scope(None));
    alone.complete(0, start);
    assert_eq!(alone.members[0].brief, "do");
}

#[test]
fn board_actions_take_no_path_or_status() {
    let parse = |action: serde_json::Value| {
        serde_json::from_value::<Request>(serde_json::json!({
            "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
        }))
    };
    assert!(matches!(
        parse(serde_json::json!({"kind":"board"})).unwrap().action,
        Action::Board
    ));
    assert!(matches!(
        parse(serde_json::json!({"kind":"addTask","requestId":"r","title":"t"})).unwrap().action,
        Action::AddTask { ref note, .. } if note.is_empty()
    ));
    for bad in [
        serde_json::json!({"kind":"addTask","title":"t"}),
        serde_json::json!({"kind":"addTask","requestId":"r"}),
        serde_json::json!({"kind":"addTask","requestId":"r","title":"t","status":"done"}),
        serde_json::json!({"kind":"addTask","requestId":"r","title":"t","path":"/x"}),
        serde_json::json!({"kind":"addTask","requestId":"r","title":"t","setBy":"agent"}),
    ] {
        assert!(parse(bad.clone()).is_err(), "{bad}");
    }
    for (before, read) in [
        (serde_json::Value::Null, None),
        (serde_json::json!(5), Some(5)),
    ] {
        let action = parse(serde_json::json!({"kind":"closedTasks","before":before})).unwrap();
        assert!(matches!(action.action, Action::ClosedTasks { before } if before == read));
    }
    let import = |row: serde_json::Value| {
        parse(serde_json::json!({"kind":"importTasks","rows":[row],"apply":false}))
    };
    assert!(import(serde_json::json!({"title":"A","note":""})).is_ok());
    // A file cannot set anything else, also not by a wrong type.
    for row in [
        serde_json::json!({"title":"A","note":"","status":"done"}),
        serde_json::json!({"title":["A"],"note":""}),
        serde_json::json!("A"),
    ] {
        assert!(import(row).is_err());
    }
    // It removed everything without a preview.
    assert!(parse(serde_json::json!({"kind":"clearTasks"})).is_err());
    // Agents have no way to them.
    for op in [
        "board",
        "closedTasks",
        "exportTasks",
        "importTasks",
        "addTask",
        "previewCleanup",
        "applyCleanup",
        "setCleanup",
    ] {
        assert!(tyller_control_protocol::public::validate(op, serde_json::json!({})).is_err());
    }
}

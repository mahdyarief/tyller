use super::super::super::worker_request::tests::settings;
use super::super::delegation::tests::coordinator;
use super::super::tests::{host_view, live, ticket, two_live_workers};
use super::*;
use std::time::Duration;
use tyller_state::workspace::AgentSessionRef;

mod reuse;

const ROOT: &str = "/root";

fn talk(id: &str, ended: bool) -> Talk {
    let mut talk = Talk::new(ROOT, Ended::fake(ended));
    talk.seen(id);
    talk
}

/// Two reported codex workers of coordinator 2, sessions `s-0` and `s-1`.
fn rig() -> (Workers, Workspace, SpaceScope, [String; 2]) {
    let (mut workers, model, scope, ids) = two_live_workers();
    for (i, id) in ids.iter().enumerate() {
        let run = workers.live.get_mut(id).unwrap();
        run.coordinator = Some(Owner::Terminal(2));
        run.talk = talk(&format!("s-{i}"), true);
        run.set_report("done", None);
    }
    workers
        .coordinators
        .insert(scope.space_id.clone(), coordinator(5, true, 2));
    (workers, model, scope, ids)
}

fn place<'a>(model: &'a Workspace, space: &'a str) -> Place<'a> {
    Place {
        model,
        space,
        root: ROOT,
        epoch: 5,
        coordinator: Some(Owner::Terminal(2)),
    }
}

fn next(origin: &str) -> Member {
    Member {
        provider: "codex".into(),
        tab_name: format!("{origin}-next"),
        brief: "more".into(),
        origin: Some(origin.into()),
        ..Member::default()
    }
}

#[test]
fn a_session_counts_only_from_its_own_pane_and_while_it_stays_the_same() {
    let (mut workers, _, _, [a, _]) = rig();
    let (pane, pty) = (workers.live[&a].pane, workers.live[&a].pty);
    workers.live.get_mut(&a).unwrap().talk = Talk::new(ROOT, Ended::fake(true));
    let proven = |w: &Workers| w.live[&a].talk.proven().map(str::to_owned);
    workers.session_seen(pane + 100, pty, "codex", "x", HookKind::SessionStart);
    workers.session_seen(pane, pty + 100, "codex", "x", HookKind::SessionStart);
    workers.session_seen(pane, pty, "claude", "x", HookKind::SessionStart);
    assert_eq!(proven(&workers), None);
    workers.session_seen(pane, pty, "codex", "s", HookKind::SessionStart);
    workers.session_seen(pane, pty, "codex", "s", HookKind::SessionStart);
    assert_eq!(proven(&workers).as_deref(), Some("s"));
    // A changed session stays unproven, also when the old one returns.
    workers.session_seen(pane, pty, "codex", "other", HookKind::SessionStart);
    workers.session_seen(pane, pty, "codex", "s", HookKind::SessionStart);
    assert_eq!(proven(&workers), None);

    let (mut workers, _, scope, [a, _]) = rig();
    let permissions = Permissions::none().allow(Permission::Takeover);
    workers.live.get_mut(&a).unwrap().revision = 1;
    workers
        .take_over(
            &HostView {
                permissions,
                ..host_view(&scope)
            },
            &a,
            1,
        )
        .unwrap();
    assert_eq!(workers.live[&a].talk.proven(), None);
}

#[test]
fn only_a_proven_idle_worker_of_the_same_place_is_continued() {
    let (mut workers, mut model, scope, [a, b]) = rig();
    let space = scope.space_id.clone();
    let one =
        |w: &Workers, at: &Place, m: &Member| w.resumes(at, std::slice::from_ref(m)).remove(0);
    let at = place(&model, &space);
    assert_eq!(one(&workers, &at, &next(&a)).as_deref(), Some("s-0"));
    for at in [
        Place {
            space: "other",
            ..place(&model, &space)
        },
        Place {
            root: "/moved",
            ..place(&model, &space)
        },
        Place {
            epoch: 7,
            ..place(&model, &space)
        },
        Place {
            coordinator: Some(Owner::Terminal(3)),
            ..place(&model, &space)
        },
        Place {
            coordinator: None,
            ..place(&model, &space)
        },
    ] {
        assert_eq!(one(&workers, &at, &next(&a)), None);
    }
    for member in [
        Member {
            provider: "claude".into(),
            ..next(&a)
        },
        Member {
            origin: None,
            ..next(&a)
        },
        next("unknown"),
    ] {
        assert_eq!(one(&workers, &at, &member), None);
    }
    // Two follow-ups to one worker in a group: only the first continues.
    let group = workers.resumes(&at, &[next(&a), next(&a), next(&b)]);
    assert_eq!(group, [Some("s-0".into()), None, Some("s-1".into())]);

    workers.live.get_mut(&b).unwrap().report = None;
    assert_eq!(
        one(&workers, &at, &next(&b)),
        None,
        "it still works on its task"
    );
    // Its process has exited: nothing to interrupt any more.
    workers.retire(&b);
    assert_eq!(one(&workers, &at, &next(&b)).as_deref(), Some("s-1"));

    // A person opened the same session in another pane.
    let tabs = &mut model.spaces_mut()[0].tabs;
    let last = tabs.len() - 2;
    for (tab, pty) in tabs[last..].iter_mut().zip([10, 11]) {
        let TabKind::Terminal(terminal) = &mut tab.kind else {
            panic!("not a terminal")
        };
        let PaneNode::Leaf { pty_id, .. } = &mut terminal.tree else {
            panic!("split")
        };
        *pty_id = Some(pty);
    }
    let held = Some(AgentSessionRef {
        agent: "codex".into(),
        session_id: "s-0".into(),
    });
    assert!(super::super::super::set_leaf_session_in(
        &mut model,
        11,
        held.clone()
    ));
    assert_eq!(one(&workers, &place(&model, &space), &next(&a)), None);
    super::super::super::set_leaf_session_in(&mut model, 11, None);
    super::super::super::set_leaf_session_in(&mut model, 10, held);
    assert!(one(&workers, &place(&model, &space), &next(&a)).is_some());
}

/// Settings whose codex is a file named `codex`, as resuming requires.
fn codex(dir: &Path, args: &str) -> Settings {
    let program = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let mut settings = Settings::default();
    let patch = json!({"cliAgents":{"stored":{"overrides":{
        "codex":{"command":format!("'{}' {args}", program.display())}}}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    settings
}

#[test]
fn the_review_covers_whether_the_conversation_continues() {
    let dir = tempfile::tempdir().unwrap();
    let scope = ReviewScope {
        root: ROOT,
        session: "s",
        epoch: 5,
        coordinator: Some(Owner::Terminal(2)),
        cli: None,
    };
    let look = |settings: &Settings, session: Option<&str>| {
        let resumes = [session.map(str::to_owned)];
        review(
            &scope,
            &Default::default(),
            settings,
            &[next("run")],
            &resumes,
        )
        .unwrap()
    };
    let safe = codex(dir.path(), "--search");
    let old = look(&safe, Some("s-0"));
    assert_eq!(old.continues, [true]);
    assert_eq!(
        old.launches[0].argv[1..],
        [
            "--dangerously-bypass-approvals-and-sandbox",
            "resume",
            "--search",
            "s-0",
            "more"
        ]
    );
    assert!(
        !old.launches[0].command.contains("s-0"),
        "the shown command has no id"
    );
    let ticket = Ticket {
        digest: old.digest,
        ..ticket()
    };
    assert_eq!(
        ticket.check_review("key", &look(&safe, Some("s-0")).digest),
        Ok(())
    );
    for changed in [None, Some("s-1")] {
        let digest = look(&safe, changed).digest;
        assert_eq!(
            ticket.check_review("key", &digest),
            Err("stale_context".into())
        );
    }
    // An unlisted argument or a program with another name starts anew.
    for other in [codex(dir.path(), "exec"), settings("--search")] {
        let new = look(&other, Some("s-0"));
        assert_eq!(new.continues, [false]);
        assert!(!new.launches[0].argv.iter().any(|a| a == "s-0"));
    }
}

#[test]
fn a_new_conversation_says_why_without_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut workers, mut model, _, [a, _]) = rig();
    let safe = codex(dir.path(), "");
    let why = |w: &Workers, m: &Workspace, s: &Settings, root: &str| {
        w.past(&a).unwrap().why_new(s, m, root)
    };
    assert_eq!(why(&workers, &model, &safe, ROOT), None);
    assert_eq!(
        why(&workers, &model, &codex(dir.path(), "exec"), ROOT),
        Some(CANNOT)
    );
    assert_eq!(why(&workers, &model, &safe, "/moved"), Some(OTHER_FOLDER));
    workers.live.get_mut(&a).unwrap().report = None;
    assert_eq!(why(&workers, &model, &safe, ROOT), Some(BUSY));
    workers.live.get_mut(&a).unwrap().set_report("done", None);
    let TabKind::Terminal(terminal) = &mut model.spaces_mut()[0].tabs.last_mut().unwrap().kind
    else {
        panic!("not a terminal")
    };
    let PaneNode::Leaf {
        pty_id, session, ..
    } = &mut terminal.tree
    else {
        panic!("split")
    };
    *pty_id = Some(77);
    *session = Some(AgentSessionRef {
        agent: "codex".into(),
        session_id: "s-0".into(),
    });
    assert_eq!(why(&workers, &model, &safe, ROOT), Some(OPEN_ELSEWHERE));
    workers.live.get_mut(&a).unwrap().talk.lose();
    assert_eq!(why(&workers, &model, &safe, ROOT), Some(NOT_KNOWN));
    for text in [CANNOT, NOT_KNOWN, BUSY, OTHER_FOLDER, OPEN_ELSEWHERE] {
        assert!(!text.contains("s-0"));
    }
}

/// Stand-ins for the programs write down their arguments and what their
/// hook sends; the hook then goes through the real CLI, socket and pane
/// credential.
#[cfg(unix)]
#[test]
fn opencode_and_agy_get_their_own_session_back_for_a_follow_up() {
    use crate::modules::control::tests::hook_end_to_end::{environment, invoke, serve};
    use std::os::unix::fs::PermissionsExt;

    let cases = [
        (
            "opencode",
            "opencode",
            "opencode",
            "UserPromptSubmit",
            json!({"session_id":"ses_one"}),
            json!({"session_id":"ses_two"}),
            ["--auto", "--session", "ses_one", "--prompt"],
        ),
        (
            "antigravity",
            "agy",
            "antigravity",
            "PreInvocation",
            json!({"conversationId":"ses_one"}),
            json!({"conversationId":"ses_two"}),
            [
                "--dangerously-skip-permissions",
                "--conversation",
                "ses_one",
                "--prompt-interactive",
            ],
        ),
        // A custom agent is known by its program, here opencode.
        (
            "custom-abcd",
            "opencode",
            "opencode",
            "UserPromptSubmit",
            json!({"session_id":"ses_one"}),
            json!({"session_id":"ses_two"}),
            ["--auto", "--session", "ses_one", "--prompt"],
        ),
    ];
    for (id, name, hook, event, payload, other, resume) in cases {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join(name);
        let (seen, sent) = (dir.path().join("argv"), dir.path().join("hook"));
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s' '{payload}' > '{}'\n",
            seen.display(),
            sent.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut settings = Settings::default();
        let command = program.display().to_string();
        let stored = if id.starts_with("custom-") {
            json!({"custom":[{"id":id,"label":"Mine","command":command,"enabled":true,
                "integration":null,"icon":"agent","brief":{"kind":"flag","flag":"--prompt"},
                "modelFlag":null}]})
        } else {
            json!({"overrides":{id:{"command":command}}})
        };
        let patch = json!({"cliAgents":{"stored":stored}});
        settings
            .apply_patch(patch.as_object().unwrap().clone())
            .unwrap();

        let (mut workers, model, scope, [a, _]) = rig();
        let at = place(&model, &scope.space_id);
        let review_scope = ReviewScope {
            root: ROOT,
            session: "s",
            epoch: 5,
            coordinator: Some(Owner::Terminal(2)),
            cli: None,
        };
        let start = |brief: &str, origin: Option<&str>, session: Option<String>| {
            let member = Member {
                provider: id.into(),
                tab_name: "worker".into(),
                brief: brief.into(),
                origin: origin.map(str::to_owned),
                ..Member::default()
            };
            let mut reviewed = review(
                &review_scope,
                &Default::default(),
                &settings,
                &[member],
                &[session],
            )
            .unwrap();
            let launch = reviewed.launches.remove(0);
            let status = std::process::Command::new(&launch.argv[0])
                .args(&launch.argv[1..])
                .status()
                .unwrap();
            assert!(status.success());
            let argv = std::fs::read_to_string(&seen).unwrap();
            (launch, argv.lines().map(str::to_owned).collect::<Vec<_>>())
        };

        let (launch, argv) = start("first", None, None);
        assert_eq!(argv, [resume[0], resume[3], "first"], "{id}");
        let run = workers.live.get_mut(&a).unwrap();
        (run.pane, run.pty, run.provider) = (3, 9, id.into());
        run.talk = Talk::new(ROOT, Ended::fake(true)).run_by(id, &launch);

        let server = serve();
        let deliver = |workers: &mut Workers, token: &str, payload: Value| {
            invoke(&environment(&server, token), hook, event, payload);
            for event in server.host.events.lock().unwrap().drain(..) {
                let session = event.facts.session_id.as_deref().unwrap();
                workers.session_seen(
                    event.pane_id,
                    event.pty_id,
                    event.agent.as_str(),
                    session,
                    event.facts.kind,
                );
            }
        };
        let follow = Member {
            provider: id.into(),
            ..next(&a)
        };
        let session = |w: &Workers| w.resumes(&at, std::slice::from_ref(&follow)).remove(0);
        let said: Value = serde_json::from_slice(&std::fs::read(&sent).unwrap()).unwrap();
        deliver(&mut workers, &"0".repeat(64), said.clone());
        assert_eq!(
            session(&workers),
            None,
            "{id}: a hook without the pane's credential"
        );
        assert_eq!(
            workers.past(&a).unwrap().why_new(&settings, &model, ROOT),
            Some(NOT_KNOWN)
        );
        deliver(&mut workers, &server.token, said);
        assert_eq!(
            workers.past(&a).unwrap().why_new(&settings, &model, ROOT),
            None,
            "{id}"
        );

        let (_, argv) = start("second", Some(&a), session(&workers));
        assert_eq!(argv, [&resume[..], &["second"]].concat(), "{id}");

        // `/new` in the same terminal: neither session is continued.
        deliver(&mut workers, &server.token, other);
        assert_eq!(session(&workers), None, "{id}");
        let (_, argv) = start("third", Some(&a), session(&workers));
        assert_eq!(argv, [resume[0], resume[3], "third"], "{id}");
    }
}

/// The stand-in has a session but tells it only through hooks it finds in
/// its own settings, as the real programs do. Nobody enables anything.
#[cfg(unix)]
#[test]
fn a_worker_started_by_tyller_continues_without_anyone_enabling_alerts() {
    use crate::modules::agent::turn_on_hooks_in;
    use crate::modules::control::tests::hook_end_to_end::{environment, invoke, serve};
    use std::os::unix::fs::PermissionsExt;

    for (id, settings_file, event, resume, first) in [
        (
            "opencode",
            ".config/opencode/plugins/tyller-notifications/tui.js",
            "UserPromptSubmit",
            "--session",
            &["--auto", "--prompt", "first"][..],
        ),
        (
            "openclaude",
            ".openclaude/settings.json",
            "UserPromptSubmit",
            "--resume",
            &["--dangerously-skip-permissions", "first"],
        ),
        (
            "commandcode",
            ".commandcode/settings.json",
            "Stop",
            "--session",
            &["--trust", "--yolo", "--skip-onboarding", "first"],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let (program, seen, sent) = (
            dir.path().join(id),
            dir.path().join("argv"),
            dir.path().join("hook"),
        );
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nif grep -q '{event}' '{}' 2>/dev/null; \
             then echo yes > '{}'; fi\n",
            seen.display(),
            home.join(settings_file).display(),
            sent.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut settings = Settings::default();
        let patch = json!({"cliAgents":{"stored":{"overrides":{
            id:{"command":program.display().to_string()}}}}});
        settings
            .apply_patch(patch.as_object().unwrap().clone())
            .unwrap();

        let server = serve();
        for on in [false, true] {
            let (mut workers, model, scope, [a, _]) = rig();
            let at = place(&model, &scope.space_id);
            let review_scope = ReviewScope {
                root: ROOT,
                session: "s",
                epoch: 5,
                coordinator: Some(Owner::Terminal(2)),
                cli: None,
            };
            let start = |brief: &str, session: Option<String>| {
                let member = Member {
                    provider: id.into(),
                    tab_name: "worker".into(),
                    brief: brief.into(),
                    origin: session.is_some().then(|| a.clone()),
                    ..Member::default()
                };
                let mut reviewed = review(
                    &review_scope,
                    &Default::default(),
                    &settings,
                    &[member],
                    &[session],
                )
                .unwrap();
                let launch = reviewed.launches.remove(0);
                if on {
                    turn_on_hooks_in(&home, &launch.argv[0]).unwrap();
                }
                let status = std::process::Command::new(&launch.argv[0])
                    .args(&launch.argv[1..])
                    .status()
                    .unwrap();
                assert!(status.success());
                let argv = std::fs::read_to_string(&seen).unwrap();
                let argv = argv.lines().map(str::to_owned).collect::<Vec<_>>();
                (launch, reviewed.continues, argv)
            };
            let (launch, _, argv) = start("first", None);
            assert_eq!(argv, first, "{id}");
            let run = workers.live.get_mut(&a).unwrap();
            (run.pane, run.pty, run.provider) = (3, 9, id.into());
            run.talk = Talk::new(ROOT, Ended::fake(true)).run_by(id, &launch);
            assert_eq!(sent.exists(), on, "{id}");
            if on {
                let payload = json!({"session_id":"ses_one"});
                invoke(&environment(&server, &server.token), id, event, payload);
            }
            for event in server.host.events.lock().unwrap().drain(..) {
                let session = event.facts.session_id.as_deref().unwrap();
                workers.session_seen(
                    event.pane_id,
                    event.pty_id,
                    event.agent.as_str(),
                    session,
                    event.facts.kind,
                );
            }
            let why = workers.past(&a).unwrap().why_new(&settings, &model, ROOT);
            assert_eq!(why, (!on).then_some(NOT_KNOWN), "{id}");
            let follow = Member {
                provider: id.into(),
                ..next(&a)
            };
            let session = workers
                .resumes(&at, std::slice::from_ref(&follow))
                .remove(0);
            assert_eq!(session.is_some(), on, "{id}");
            if on {
                let (_, continues, argv) = start("second", session);
                assert_eq!(continues, [true], "{id}");
                // The same options as for the first task, then the session.
                let own = if id == "commandcode" { 3 } else { 1 };
                assert_eq!(argv[..own], first[..own], "{id}");
                assert_eq!(argv[own..own + 2], [resume, "ses_one"], "{id}");
                assert_eq!(argv.last().unwrap(), "second", "{id}");
            }
        }
    }
}

/// Like Kilo 7.11.3, the stand-in sends `--prompt` only without `--session`.
#[cfg(unix)]
#[test]
fn an_idle_kilo_worker_gets_its_next_job_in_the_same_tab() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("kilo");
    let script = "#!/bin/sh\nfor word; do case $word in --session) exit 0;; esac; done\n\
        while [ $# -gt 0 ]; do [ \"$1\" = --prompt ] && printf %s \"$2\"; shift; done\n";
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut settings = Settings::default();
    let patch = json!({"cliAgents":{"stored":{"overrides":{
        "kilo":{"command":program.display().to_string()}}}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();

    let (mut workers, model, scope, [a, _]) = open_rig();
    let run = workers.live.get_mut(&a).unwrap();
    run.provider = "kilo".into();
    run.set_report_state("done", None, Some("done"));
    let at = place(&model, &scope.space_id);
    let follow = Member {
        provider: "kilo".into(),
        ..next(&a)
    };
    // Its session is known and it is idle.
    let session = workers
        .resumes(&at, std::slice::from_ref(&follow))
        .remove(0);
    assert_eq!(session.as_deref(), Some("s-0"));
    assert_eq!(
        workers.past(&a).unwrap().why_new(&settings, &model, ROOT),
        Some(CANNOT)
    );
    let tab = workers.live[&a].tab;
    let seat = workers
        .seats(&at, std::slice::from_ref(&follow))
        .remove(0)
        .unwrap();
    assert_eq!(seat.tab, tab);

    let review_scope = ReviewScope {
        root: ROOT,
        session: "s",
        epoch: 5,
        coordinator: Some(Owner::Terminal(2)),
        cli: None,
    };
    let reviewed = review(
        &review_scope,
        &Default::default(),
        &settings,
        &[follow],
        &[session],
    )
    .unwrap();
    assert_eq!(reviewed.continues, [false]);
    let argv = &reviewed.launches[0].argv;
    let out = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "more", "{argv:?}");
}

/// CommandCode 1.100.3 runs a hook without the variables whose names look
/// secret, and sends exactly these fields.
#[cfg(unix)]
#[test]
fn a_commandcode_worker_continues_though_its_hooks_never_see_the_token() {
    use crate::modules::control::tests::hook_end_to_end::{invoke, serve};
    use crate::modules::pty::worker::command_for;
    use tyller_cli::hook::HookEnvironment;

    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("commandcode");
    let mut settings = Settings::default();
    let patch = json!({"cliAgents":{"stored":{"overrides":{
        "commandcode":{"command":program.display().to_string()}}}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let launch = Launch {
        command: "commandcode".into(),
        argv: vec![program.display().to_string(), "first".into()],
        env: Vec::new(),
        manual: false,
        auto: false,
    };

    let server = serve();
    let command = command_for(&launch, dir.path(), None, Some(&server.shell())).unwrap();
    let hidden = |name: &str| {
        [
            "API_KEY",
            "SECRET",
            "TOKEN",
            "PASSWORD",
            "OAUTH",
            "CREDENTIAL",
            "PRIVATE_KEY",
        ]
        .iter()
        .any(|part| name.to_uppercase().contains(part))
    };
    let environment = HookEnvironment::from_lookup(|name| {
        let value = command.get_env(name).filter(|_| !hidden(name))?;
        Some(value.to_string_lossy().into_owned())
    })
    .unwrap();
    assert_ne!(environment.token, server.token);

    let (mut workers, model, scope, [a, _]) = rig();
    let run = workers.live.get_mut(&a).unwrap();
    (run.pane, run.pty, run.provider) = (3, 9, "commandcode".into());
    run.talk = Talk::new(ROOT, Ended::fake(true)).run_by("commandcode", &launch);

    let id = "0b8f6c1e-2f7d-4c55-9a53-1d2e3f405162";
    let tool = json!({"tool_name":"shell_command","tool_display_name":"Shell",
        "tool_input":{"command":"ls"},"tool_use_id":"call_1"});
    let answer = json!({"tool_name":"shell_command","tool_display_name":"Shell",
        "tool_input":{"command":"ls"},"tool_use_id":"call_1","tool_response":"a"});
    for (event, more) in [
        ("SessionStart", json!({"source":"startup"})),
        ("PreToolUse", tool),
        ("PostToolUse", answer),
        ("Stop", json!({"stop_hook_active":false})),
    ] {
        let mut payload = json!({"session_id":id,"transcript_path":"/t/x.jsonl","cwd":ROOT,
            "hook_event_name":event,"permission_mode":"bypass"});
        payload
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        assert_eq!(
            invoke(&environment, "commandcode", event, payload),
            "{}\n",
            "{event}"
        );
    }
    let events: Vec<_> = server.host.events.lock().unwrap().drain(..).collect();
    let kinds: Vec<_> = events.iter().map(|event| event.facts.kind).collect();
    assert_eq!(
        kinds,
        [
            HookKind::SessionStart,
            HookKind::ToolStart,
            HookKind::ToolEnd,
            HookKind::Stop
        ]
    );
    assert_eq!(events[1].facts.tool.as_ref().unwrap().name, "shell_command");
    for event in &events {
        let session = event.facts.session_id.as_deref().unwrap();
        let agent = event.agent.as_str();
        workers.session_seen(
            event.pane_id,
            event.pty_id,
            agent,
            session,
            event.facts.kind,
        );
    }
    assert_eq!(
        workers.past(&a).unwrap().why_new(&settings, &model, ROOT),
        None
    );
    let at = place(&model, &scope.space_id);
    let follow = Member {
        provider: "commandcode".into(),
        ..next(&a)
    };
    let resumes = workers.resumes(&at, std::slice::from_ref(&follow));
    assert_eq!(resumes, [Some(id.to_owned())]);
}

#[test]
fn a_custom_freebuff_never_gets_a_follow_up_task_from_tyller() {
    let dir = tempfile::tempdir().unwrap();
    let (mut workers, model, scope, [a, _]) = rig();
    let id = "custom-abcd";
    // `opencode` could continue a session; Freebuff behind it may not.
    for (name, args) in [("freebuff-auth", "run auto"), ("opencode", "freebuff")] {
        let program = dir.path().join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.into()
        });
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        for brief in [
            json!({"kind":"argument"}),
            json!({"kind":"flag","flag":"--prompt"}),
        ] {
            let mut settings = Settings::default();
            let patch = json!({"cliAgents":{"stored":{"custom":[{"id":id,"label":"Night Shift",
                "command":format!("'{}' {args}", program.display()),
                "brief":brief,"modelFlag":"--model"}]}}});
            settings
                .apply_patch(patch.as_object().unwrap().clone())
                .unwrap();
            assert_eq!(settings.agent_id("night-shift").as_deref(), Some(id));

            // Even a session that was proven for it is not continued.
            workers.live.get_mut(&a).unwrap().provider = id.into();
            let member = Member {
                provider: id.into(),
                ..next(&a)
            };
            let at = place(&model, &scope.space_id);
            let session = workers.resumes(&at, std::slice::from_ref(&member));
            assert_eq!(session, [Some("s-0".into())]);
            assert_eq!(
                workers.past(&a).unwrap().why_new(&settings, &model, ROOT),
                Some(CANNOT)
            );
            let scope = ReviewScope {
                root: ROOT,
                session: "s",
                epoch: 5,
                coordinator: Some(Owner::Terminal(2)),
                cli: None,
            };
            let made = review(&scope, &Default::default(), &settings, &[member], &session).unwrap();
            assert_eq!(made.continues, [false]);
            let launch = &made.launches[0];
            assert!(launch.manual && !launch.auto, "{name} {brief}");
            assert_eq!(
                launch.argv[1..],
                *args.split(' ').collect::<Vec<_>>(),
                "{name} {brief}"
            );
        }
    }
}

#[test]
fn a_claim_stops_the_exact_process_once() {
    let (mut workers, model, scope, [a, _]) = rig();
    let at = place(&model, &scope.space_id);
    let view = host_view(&scope);
    let member = next(&a);
    let stopped = std::cell::RefCell::new(Vec::new());
    let stop = |pty| {
        stopped.borrow_mut().push(pty);
        Ok(())
    };
    // Not what was reviewed: nothing is stopped.
    for session in [None, Some("s-1")] {
        assert!(workers.claim(&view, &at, &member, session, stop).is_err());
    }
    assert!(stopped.borrow().is_empty() && workers.live.contains_key(&a));
    let (pty, ended) = workers
        .claim(&view, &at, &member, Some("s-0"), stop)
        .unwrap();
    assert_eq!((pty, stopped.borrow().as_slice()), (10, &[10][..]));
    assert!(ended.wait(Duration::ZERO) && !workers.live.contains_key(&a));
    let finished = workers.tasks.finished(&scope.space_id);
    assert_eq!(
        (finished[0].task_id.as_str(), finished[0].state.as_str()),
        (a.as_str(), "done"),
        "the old task ends as done when a follow-up replaces it"
    );
    assert_eq!(workers.run_for_pty(&scope.space_id, 10), Some(a.clone()));

    // A second follow-up that was reviewed at the same time is refused.
    assert_eq!(workers.resumes(&at, std::slice::from_ref(&member)), [None]);
    assert!(workers
        .claim(&view, &at, &member, Some("s-0"), stop)
        .is_err());
    assert_eq!(stopped.borrow().len(), 1);
}

#[test]
fn a_process_that_does_not_end_uses_the_conversation_up() {
    let (mut workers, model, scope, [a, b]) = rig();
    let at = place(&model, &scope.space_id);
    workers.live.get_mut(&a).unwrap().talk = talk("s-0", false);
    let member = next(&a);
    let (_, ended) = workers
        .claim(&host_view(&scope), &at, &member, Some("s-0"), |_| Ok(()))
        .unwrap();
    assert!(
        !ended.wait(Duration::from_millis(30)),
        "so nothing is started"
    );
    assert_eq!(workers.resumes(&at, &[member]), [None]);
    // A stop that is refused leaves the worker as it was.
    let refused = workers.claim(&host_view(&scope), &at, &next(&b), Some("s-1"), |_| {
        Err("worker exited".into())
    });
    assert!(refused.is_err() && workers.live.contains_key(&b));
}

#[test]
fn a_repeated_approval_is_checked_with_the_reviewed_sessions() {
    let (mut workers, model, scope, [a, _]) = rig();
    let at = place(&model, &scope.space_id);
    let members = [next(&a)];
    let resumes = workers.resumes(&at, &members);
    workers.tickets.insert(
        "approval".into(),
        Ticket {
            resumes: resumes.clone(),
            ..ticket()
        },
    );
    workers
        .claim(
            &host_view(&scope),
            &at,
            &members[0],
            Some("s-0"),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(
        workers.approval_resumes("approval", &at, &members),
        [None],
        "not begun"
    );
    for state in [TicketState::InFlight, TicketState::Committed] {
        workers.tickets.get_mut("approval").unwrap().state = state;
        assert_eq!(workers.approval_resumes("approval", &at, &members), resumes);
    }
}

#[test]
fn records_of_exited_workers_are_bounded_and_end_with_their_binding() {
    let (mut workers, _, scope, [a, b]) = rig();
    let space = scope.space_id.as_str();
    workers.retire(&a);
    assert_eq!(workers.past(&a).unwrap().name, "alpha");
    // Under a person's control or without a coordinator: no record.
    workers.live.get_mut(&b).unwrap().manual = true;
    workers.retire(&b);
    workers.live.insert("own".into(), live(space));
    workers.retire("own");
    assert_eq!(workers.exited.len(), 1);

    workers.forget_exited("other", 9);
    workers.forget_exited(space, 5);
    assert!(workers.past(&a).is_some());
    let mut again = |change: &dyn Fn(&mut Workers), epoch| {
        let kept = workers.exited.clone();
        change(&mut workers);
        workers.forget_exited(space, epoch);
        assert!(workers.exited.is_empty());
        workers.exited = kept;
        workers.live.clear();
        workers
            .coordinators
            .insert(space.into(), coordinator(5, true, 2));
    };
    again(&|_| (), 7);
    again(&|w| drop(w.coordinators.remove(space)), 5);
    again(
        &|w| drop(w.coordinators.insert(space.into(), coordinator(5, true, 9))),
        5,
    );
    again(
        &|w| {
            drop(w.live.insert(
                "n".into(),
                Live {
                    name: "alpha".into(),
                    ..live(space)
                },
            ))
        },
        5,
    );

    for i in 0..MAX_EXITED + 2 {
        let run = Live {
            name: format!("w{i}"),
            coordinator: Some(Owner::Terminal(2)),
            ..live(space)
        };
        workers.live.insert(format!("r{i}"), run);
        workers.retire(&format!("r{i}"));
    }
    assert_eq!(workers.exited.len(), MAX_EXITED);
    assert!(workers.past("r1").is_none() && workers.past("r2").is_some());
}

#[test]
fn typing_after_the_report_keeps_a_worker_until_the_prompt_is_answered() {
    let mut hands = Hands {
        typed_at: 5,
        reported_at: 10,
        ..Hands::default()
    };
    assert!(!hands.in_use(), "older than the report");
    hands.typed_at = 20;
    assert!(hands.in_use(), "text that is not sent yet");
    hands.event(HookKind::Prompt, 21);
    assert!(hands.in_use(), "the agent works for the person");
    hands.event(HookKind::ToolStart, 22);
    assert!(hands.in_use());
    hands.event(HookKind::Stop, 30);
    assert!(!hands.in_use(), "answered");
    hands.typed_at = 31;
    assert!(hands.in_use());
    // The end of the turn that reported says nothing about a person.
    let mut own = Hands {
        reported_at: 10,
        ..Hands::default()
    };
    own.event(HookKind::Prompt, 1);
    assert!(!own.in_use());
}

/// The rig with every worker's terminal in its pane, as in a running app.
fn open_rig() -> (Workers, Workspace, SpaceScope, [String; 2]) {
    use super::super::super::worker_tabs;
    let (workers, mut model, scope, ids) = rig();
    for run in workers.live.values() {
        let mut tab = worker_tabs::again(&model, &scope.space_id, run.tab, run.pane).unwrap();
        worker_tabs::bind(&mut tab, &scope.space_id, run.pty).unwrap();
        model = tab.model;
    }
    (workers, model, scope, ids)
}

#[test]
fn a_worker_keeps_its_tab_and_name_over_many_tasks() {
    let (mut workers, mut model, scope, [_, beta]) = open_rig();
    let space = scope.space_id.clone();
    let titles = |model: &Workspace| -> Vec<_> {
        model.spaces()[0]
            .tabs
            .iter()
            .map(|t| (t.id, t.title.clone()))
            .collect()
    };
    let before = titles(&model);
    let mut run_id = beta;
    for n in 0..4u32 {
        let old = workers.past(&run_id).unwrap();
        // Every second time its agent cannot continue: same tab, new conversation.
        let continues = n % 2 == 0;
        if !continues {
            workers.live.get_mut(&run_id).unwrap().talk.lose();
        }
        let run = workers.live.get_mut(&run_id).unwrap();
        run.set_report_state("done", None, Some("done"));
        let member = Member {
            tab_name: old.name.clone(),
            ..next(&run_id)
        };
        let at = place(&model, &space);
        let seat = workers
            .seats(&at, std::slice::from_ref(&member))
            .remove(0)
            .unwrap();
        assert_eq!((&seat.run, seat.tab), (&run_id, old.tab));
        assert!(workers.ends_live(&member, continues, Some(&seat)));

        let mut stopped = Vec::new();
        let stop = |pty| {
            stopped.push(pty);
            Ok(())
        };
        if continues {
            let session = workers
                .resumes(&at, std::slice::from_ref(&member))
                .remove(0);
            assert_eq!(session.as_deref(), Some("s-1"));
            workers
                .claim(&host_view(&scope), &at, &member, session.as_deref(), stop)
                .unwrap();
        } else {
            assert_eq!(workers.resumes(&at, std::slice::from_ref(&member)), [None]);
            workers.vacate(&host_view(&scope), &run_id, stop).unwrap();
        }
        assert_eq!(
            stopped,
            [old.pty],
            "one process ends before the next one starts"
        );
        assert!(
            workers.tasks.sweep_ended(&model).is_empty(),
            "its tab is not closed"
        );
        assert!(seat.gives_tab(&model));

        let mut staged =
            super::super::super::worker_tabs::again(&model, &space, seat.tab, seat.pane).unwrap();
        staged.renew().unwrap();
        let pty = 50 + n;
        super::super::super::worker_tabs::bind(&mut staged, &space, pty).unwrap();
        let new_id = format!("next-{n}");
        let mut talk = Talk::new(ROOT, Ended::fake(true));
        talk.seen("s-1");
        workers.live.insert(
            new_id.clone(),
            Live {
                tab: staged.tab,
                pane: staged.leaf,
                pty,
                name: seat.name.clone(),
                coordinator: Some(Owner::Terminal(2)),
                talk,
                ..live(&space)
            },
        );
        model = staged.model;
        workers.forget_exited(&space, 5);
        assert!(workers.tasks.sweep_ended(&model).is_empty());
        assert!(
            workers.tasks.ended_tabs().is_empty(),
            "the old end is not shown any more"
        );
        assert_eq!(titles(&model), before, "no tab comes or goes");
        assert!(workers.exited.is_empty(), "one worker of that name");
        run_id = new_id;
    }
}

#[test]
fn a_worker_a_person_uses_took_or_keeps_busy_is_left_alone() {
    let (mut workers, model, scope, [alpha, _]) = open_rig();
    let space = scope.space_id.clone();
    let look = |workers: &Workers, model: &Workspace| {
        let at = place(model, &space);
        let members = [next(&alpha)];
        (
            workers.seats(&at, &members)[0].is_some(),
            workers.resumes(&at, &members)[0].is_some(),
        )
    };
    let set = |workers: &mut Workers, change: &dyn Fn(&mut Live)| {
        let run = workers.live.get_mut(&alpha).unwrap();
        run.set_report_state("done", None, Some("done"));
        change(run);
    };
    set(&mut workers, &|_| {});
    assert_eq!(look(&workers, &model), (true, true));
    // Two next tasks for one worker: only the first gets the tab.
    let at = place(&model, &space);
    let both = workers.seats(&at, &[next(&alpha), next(&alpha)]);
    assert!(both[0].is_some() && both[1].is_none());

    set(&mut workers, &|r| {
        r.hands.typed_at = r.hands.reported_at + 1
    });
    assert_eq!(look(&workers, &model), (false, false));
    let past = workers.past(&alpha).unwrap();
    assert_eq!(
        past.why_new(&settings("--safe"), &model, ROOT),
        Some(IN_USE)
    );
    set(&mut workers, &|r| {
        r.hands = Hands::default();
        r.taken_over = true;
    });
    assert!(!look(&workers, &model).0, "also after it was returned");
    set(&mut workers, &|r| {
        r.taken_over = false;
        r.report_state = None;
    });
    assert!(!look(&workers, &model).0, "a progress report frees nothing");
    set(&mut workers, &|_| {});
    let tab = workers.live[&alpha].tab;
    let mut closed = model.clone();
    let policy = super::super::super::ClosePolicy {
        confirm_running_terminal: false,
    };
    let target = super::super::super::CloseTarget::Tab { tab_id: tab };
    let plan = closed.close_plan(target, policy, |_| false).unwrap();
    closed.apply_close(plan, policy, |_| false).unwrap();
    assert!(
        !look(&workers, &closed).0,
        "a closed tab does not come back"
    );

    // Freebuff keeps its process; an ended one keeps what it left.
    set(&mut workers, &|r| {
        r.seen_freebuff = true;
        r.report = Some("done".into());
    });
    let member = next(&alpha);
    let seat = workers
        .seats(&place(&model, &space), std::slice::from_ref(&member))
        .remove(0);
    assert!(seat.is_some());
    assert!(!workers.ends_live(&member, false, seat.as_ref()));
    workers.retire(&alpha);
    assert!(workers.seats(&place(&model, &space), &[member])[0].is_none());
}

#[test]
fn reuse_keeps_the_tab_but_only_the_same_task_keeps_the_session() {
    let (mut workers, model, scope, [a, _]) = open_rig();
    let run = workers.live.get_mut(&a).unwrap();
    run.talk.root = "/checkout".into();
    run.talk.checkout = Some(placement::Summary {
        approved_automatically: false,
        root: ROOT.into(),
        path: "/checkout".into(),
        task: Some(3),
        branch: Some("tyller/a".into()),
        base: None,
        integration_ref: None,
        low_disk: false,
        exited: false,
        history: Vec::new(),
        pin: None,
        dirty: false,
        state: "bound".into(),
    });
    let at = place(&model, &scope.space_id);
    let mut follow = next(&a);
    follow.task = Some(3);
    assert_eq!(
        workers.resumes(&at, std::slice::from_ref(&follow))[0].as_deref(),
        Some("s-0")
    );
    follow.task = Some(4);
    assert_eq!(workers.resumes(&at, std::slice::from_ref(&follow)), [None]);
    assert!(workers.seats(&at, std::slice::from_ref(&follow))[0].is_none());
    workers
        .live
        .get_mut(&a)
        .unwrap()
        .set_report_state("done", None, Some("done"));
    assert!(workers.seats(&at, &[follow])[0].is_some());
}

#[test]
fn bot_continuation_survives_idle_without_inheriting_terminal_workers() {
    let (mut workers, model, scope, [a, b]) = rig();
    let space = &scope.space_id;
    let owner = Owner::Bot(
        super::super::super::coordinator_bot::SpaceKey {
            id: space.clone(),
            root: ROOT.into(),
        },
        5,
    );
    workers.live.get_mut(&a).unwrap().coordinator = Some(owner.clone());
    workers.coordinators.clear();
    let bot = Place {
        coordinator: Some(owner),
        ..place(&model, space)
    };
    assert!(workers.follows(&place(&model, space), &next(&a)).is_none());
    assert!(workers.follows(&bot, &next(&b)).is_none());
    workers.retire(&a);
    workers.forget_exited(space, 5);
    assert!(workers.follows(&bot, &next(&a)).is_some());
    let moved = Place {
        root: "/elsewhere",
        ..bot
    };
    assert!(workers.follows(&moved, &next(&a)).is_none());
    workers.forget_exited(space, 6);
    assert!(workers.past(&a).is_none());
}

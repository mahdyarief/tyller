use super::*;

fn spec(agent: &str) -> &'static AgentSpec {
    find(agent).unwrap()
}

fn path() -> PathBuf {
    PathBuf::from("/home/me/.agent/config.json")
}

fn install(agent: &str, existing: Option<&str>, windows: bool) -> String {
    json_after(spec(agent), existing, Action::Install, windows, &path())
        .unwrap()
        .unwrap()
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn commands(root: &Value, event: &str) -> Vec<String> {
    root["hooks"][event]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .flat_map(|group| group["hooks"].as_array().cloned().unwrap_or_default())
                .filter_map(|hook| hook["command"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn commands_resolve_the_cli_through_the_environment_for_every_shell() {
    assert_eq!(
        hook_command(Dialect::Posix, "codex", "Stop"),
        r#"[ -n "$TYLLER_CLI" ] && "$TYLLER_CLI" hook codex Stop || printf '{}'"#
    );
    assert_eq!(
        hook_command(Dialect::Cmd, "gemini", "AfterAgent"),
        r#"if defined TYLLER_CLI ("%TYLLER_CLI%" hook gemini AfterAgent) else (echo {})"#
    );
    assert_eq!(
        hook_command(Dialect::PowerShell, "claude", "Stop"),
        r#"if ($env:TYLLER_CLI) { & $env:TYLLER_CLI hook claude Stop } else { '{}' }"#
    );
}

#[test]
fn no_command_embeds_a_path_or_interpolated_input() {
    for agent in AGENTS {
        for windows in [false, true] {
            for event in agent.events {
                let group = hook_group(agent, event, windows);
                let hook = if agent.style == Style::Antigravity {
                    &group
                } else {
                    &group["hooks"][0]
                };
                let command = hook["command"].as_str().unwrap();
                assert!(command.contains("TYLLER_CLI"), "{command}");
                assert!(
                    command
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || " \"$%{}()[]&|'-=_:\\".contains(c)),
                    "{command}"
                );
                assert!(group_is_ours(&group));
            }
        }
    }
}

fn wanted(agent: &str) -> Vec<&'static str> {
    spec(agent)
        .events
        .iter()
        .filter(|event| event.wanted)
        .map(|event| event.event)
        .collect()
}

#[test]
fn claude_installs_only_the_lifecycle_events_with_platform_shells() {
    assert_eq!(
        wanted("claude"),
        [
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Notification",
            "Stop",
            "SessionEnd"
        ]
    );
    let unix = parsed(&install("claude", None, false));
    let mut keys: Vec<_> = unix["hooks"].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    let mut expected = wanted("claude");
    expected.sort();
    assert_eq!(keys, expected);
    for event in wanted("claude") {
        assert_eq!(commands(&unix, event).len(), 1, "{event}");
    }
    let hook = &unix["hooks"]["PermissionRequest"][0]["hooks"][0];
    assert_eq!(hook["timeout"], DECISION_HOOK_TIMEOUT);
    assert!(hook.get("async").is_none());
    assert!(hook.get("shell").is_none());
    assert_eq!(unix["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 5);
    assert!(commands(&unix, "Stop")[0].starts_with("[ -n \"$TYLLER_CLI\" ]"));

    let windows = parsed(&install("claude", None, true));
    let hook = &windows["hooks"]["Stop"][0]["hooks"][0];
    assert_eq!(hook["shell"], "powershell");
    assert!(hook["command"]
        .as_str()
        .unwrap()
        .starts_with("if ($env:TYLLER_CLI)"));
}

#[test]
fn codex_installs_the_lifecycle_events_with_a_windows_override() {
    assert_eq!(
        wanted("codex"),
        [
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Stop"
        ]
    );
    let unix = parsed(&install("codex", None, false));
    assert_eq!(unix["hooks"].as_object().unwrap().len(), 4);
    for event in wanted("codex") {
        assert_eq!(commands(&unix, event).len(), 1, "{event}");
    }
    assert!(unix["hooks"]["Stop"][0]["hooks"][0]
        .get("commandWindows")
        .is_none());
    for event in wanted("codex") {
        assert!(unix["hooks"][event][0]["hooks"][0].get("async").is_none());
    }
    let windows = parsed(&install("codex", None, true));
    let hook = &windows["hooks"]["Stop"][0]["hooks"][0];
    assert_eq!(hook["commandWindows"], hook["command"]);
    assert!(hook["command"]
        .as_str()
        .unwrap()
        .starts_with("if defined TYLLER_CLI"));
}

#[test]
fn background_events_are_marked_async_for_the_agents_that_support_it() {
    let tool = background("PreToolUse");
    assert_eq!(
        hook_group(spec("claude"), &tool, false)["hooks"][0]["async"],
        true
    );
    assert_eq!(
        hook_group(spec("codex"), &tool, false)["hooks"][0]["async"],
        true
    );
    assert!(hook_group(spec("gemini"), &tool, false)["hooks"][0]
        .get("async")
        .is_none());
}

#[test]
fn gemini_uses_matchers_names_and_cmd_on_windows() {
    assert_eq!(
        wanted("gemini"),
        [
            "SessionStart",
            "BeforeAgent",
            "Notification",
            "AfterAgent",
            "SessionEnd"
        ]
    );
    let unix = parsed(&install("gemini", None, false));
    assert_eq!(unix["hooks"].as_object().unwrap().len(), 5);
    assert_eq!(unix["hooks"]["BeforeAgent"][0]["matcher"], "*");
    assert_eq!(unix["hooks"]["AfterAgent"][0]["hooks"][0]["name"], "tyller");
    assert!(commands(&unix, "AfterAgent")[0].contains("hook gemini AfterAgent"));
    let windows = parsed(&install("gemini", None, true));
    assert!(commands(&windows, "Notification")[0].starts_with("if defined TYLLER_CLI"));
}

/// The others report a sent prompt, so nothing would use a process per tool call.
#[test]
fn only_commandcode_gets_a_hook_per_tool_call() {
    const TOOL_LEVEL: [&str; 5] = [
        "PreToolUse",
        "PostToolUse",
        "PostToolUseFailure",
        "BeforeTool",
        "AfterTool",
    ];
    for agent in AGENTS.iter().filter(|agent| agent.agent != "commandcode") {
        for event in agent.events {
            if TOOL_LEVEL.contains(&event.event) {
                assert!(!event.wanted, "{} {}", agent.agent, event.event);
            }
        }
        for windows in [false, true] {
            let text = install(agent.agent, None, windows);
            for event in TOOL_LEVEL {
                assert!(!text.contains(event), "{} {event}", agent.agent);
            }
        }
    }
    let extension = pi_extension();
    assert!(!extension.contains("tool_execution"));
    assert!(!extension.contains("PreToolUse"));
    assert!(!extension.contains("PostToolUse"));
}

fn with_every_event_installed(agent: &str, windows: bool, base: &str) -> String {
    let spec = spec(agent);
    let mut text = base.to_string();
    for event in spec.events {
        let group = hook_group(spec, event, windows);
        text = agent_json::upsert(&text, &["hooks", event.event], &group, &group_is_ours).unwrap();
    }
    text
}

#[test]
fn install_reconciles_away_stale_groups_it_no_longer_wants() {
    for agent in ["claude", "codex", "gemini", "openclaude", "commandcode"] {
        for windows in [false, true] {
            let user = "{\n  \"hooks\": {\n    \"PreToolUse\": [\n      { \"hooks\": [ { \"type\": \"command\", \"command\": \"audit\" } ] }\n    ],\n    \"BeforeTool\": [\n      { \"hooks\": [ { \"type\": \"command\", \"command\": \"audit\" } ] }\n    ]\n  }\n}\n";
            let bloated = with_every_event_installed(agent, windows, user);
            let reconciled = install(agent, Some(&bloated), windows);
            let value = parsed(&reconciled);
            let hooks = value["hooks"].as_object().unwrap();
            for event in spec(agent).events {
                let ours = commands(&value, event.event)
                    .iter()
                    .filter(|command| command.contains("TYLLER_CLI") || command.contains("hook "))
                    .count();
                assert_eq!(ours, usize::from(event.wanted), "{agent} {}", event.event);
                if !event.wanted && !["PreToolUse", "BeforeTool"].contains(&event.event) {
                    assert!(!hooks.contains_key(event.event), "{agent} {}", event.event);
                }
            }
            for key in ["PreToolUse", "BeforeTool"] {
                if let Some(event) = spec(agent).events.iter().find(|event| event.event == key) {
                    let found = commands(&value, key);
                    assert_eq!(found[0], "audit", "{agent} {key}");
                    assert_eq!(found.len(), 1 + usize::from(event.wanted), "{agent} {key}");
                }
            }
            assert_eq!(install(agent, Some(&reconciled), windows), reconciled);
            let fresh = install(agent, Some(user), windows);
            assert_eq!(
                parsed(&reconciled),
                parsed(&fresh),
                "{agent} windows={windows}"
            );
            assert!(
                !plan_at(
                    agent,
                    Action::Install,
                    &path(),
                    Some(reconciled.clone()),
                    windows
                )
                .unwrap()
                .changed
            );
        }
    }
}

#[test]
fn installed_hook_definitions_are_byte_stable_across_versions() {
    let group = |agent: &str, event: &str, windows: bool| {
        let spec = spec(agent);
        let event = spec.events.iter().find(|e| e.event == event).unwrap();
        hook_group(spec, event, windows)
    };
    let posix = |agent: &str, event: &str| {
        format!(r#"[ -n "$TYLLER_CLI" ] && "$TYLLER_CLI" hook {agent} {event} || printf '{{}}'"#)
    };
    let cmd = |agent: &str, event: &str| {
        format!(r#"if defined TYLLER_CLI ("%TYLLER_CLI%" hook {agent} {event}) else (echo {{}})"#)
    };

    assert_eq!(
        group("codex", "Stop", false),
        json!({ "hooks": [{ "type": "command", "command": posix("codex", "Stop") }] })
    );
    assert_eq!(
        group("codex", "PermissionRequest", false),
        json!({ "hooks": [{
            "type": "command",
            "command": posix("codex", "PermissionRequest"),
            "timeout": 960
        }] })
    );
    for event in ["SessionStart", "UserPromptSubmit"] {
        assert_eq!(
            group("codex", event, false),
            json!({ "hooks": [{ "type": "command", "command": posix("codex", event) }] }),
            "{event}"
        );
    }
    assert_eq!(
        group("codex", "Stop", true),
        json!({ "hooks": [{
            "type": "command",
            "command": cmd("codex", "Stop"),
            "commandWindows": cmd("codex", "Stop")
        }] })
    );
    assert_eq!(
        group("claude", "PermissionRequest", false),
        json!({ "hooks": [{
            "type": "command",
            "command": posix("claude", "PermissionRequest"),
            "timeout": 960
        }] })
    );
    assert_eq!(
        group("claude", "Stop", true),
        json!({ "hooks": [{
            "type": "command",
            "command": r#"if ($env:TYLLER_CLI) { & $env:TYLLER_CLI hook claude Stop } else { '{}' }"#,
            "shell": "powershell"
        }] })
    );
    assert_eq!(
        group("gemini", "AfterAgent", false),
        json!({
            "matcher": "*",
            "hooks": [{ "type": "command", "name": "tyller", "command": posix("gemini", "AfterAgent") }]
        })
    );
}

#[test]
fn install_is_idempotent_per_agent_and_platform() {
    for agent in ["claude", "codex", "gemini", "openclaude", "commandcode"] {
        for windows in [false, true] {
            let once = install(agent, None, windows);
            let twice = install(agent, Some(&once), windows);
            assert_eq!(once, twice, "{agent} windows={windows}");
            assert!(once.ends_with("}\n"));
        }
    }
}

#[test]
fn user_configuration_is_preserved_byte_for_byte() {
    let original = "{\n    // my tweaks\n    \"permissions\": { \"allow\": [\"Bash(ls)\"] },\n    \"hooks\": {\n        \"Notification\": [\n            { \"hooks\": [ { \"type\": \"command\", \"command\": \"say hi\" } ] }\n        ]\n    },\n    \"model\": \"opus\"\n}\n";
    let out = install("claude", Some(original), false);
    assert!(out.contains("    // my tweaks\n    \"permissions\": { \"allow\": [\"Bash(ls)\"] },\n"));
    assert!(out.contains("{ \"hooks\": [ { \"type\": \"command\", \"command\": \"say hi\" } ] }"));
    assert!(out.contains("\"model\": \"opus\"\n}\n"));
    let value = parsed(&agent_json_strip(&out));
    let notification = commands(&value, "Notification");
    assert_eq!(notification[0], "say hi");
    assert_eq!(notification.len(), 2);

    let removed = json_after(
        spec("claude"),
        Some(&out),
        Action::Uninstall,
        false,
        &path(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(removed, original);
}

fn agent_json_strip(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn legacy_hooks_are_migrated_not_duplicated() {
    let legacy = json!({
        "hooks": {
            "Notification": [
                { "hooks": [ { "type": "command", "command": "[ -n \"$TERAX_TERMINAL\" ] && printf '{\"terminalSequence\":\"\\u001b]777;notify;Terax;attention\\u0007\"}' || true" } ] }
            ],
            "Stop": [
                { "hooks": [ { "type": "command", "command": "\"C:\\\\Terax\\\\terax.exe\" __terax_notify claude finished" } ] },
                { "hooks": [ { "type": "command", "command": "mine" } ] }
            ]
        }
    });
    let out = parsed(&install("claude", Some(&legacy.to_string()), false));
    assert_eq!(commands(&out, "Notification").len(), 1);
    assert!(commands(&out, "Notification")[0].contains("TYLLER_CLI"));
    let stop = commands(&out, "Stop");
    assert_eq!(stop.len(), 2);
    assert!(stop.contains(&"mine".to_string()));
    assert!(stop
        .iter()
        .all(|command| !command.contains("__terax_notify")));
}

#[test]
fn a_group_shared_with_user_commands_is_left_alone() {
    let mixed = json!({ "hooks": [
        { "type": "command", "command": "mine" },
        { "type": "command", "command": hook_command(Dialect::Posix, "claude", "Stop") }
    ] });
    assert!(!group_is_ours(&mixed));
    assert!(!group_is_ours(&json!({ "hooks": [] })));
    assert!(!group_is_ours(&json!({})));
}

#[test]
fn invalid_or_unexpected_configs_are_refused() {
    let error = json_after(
        spec("claude"),
        Some("{ not json,"),
        Action::Install,
        false,
        &path(),
    )
    .unwrap_err();
    assert!(error.contains("refusing to edit"));
    for bad in [
        "[]",
        "\"x\"",
        "{\"hooks\": []}",
        "{\"hooks\": {\"Stop\": 1}}",
    ] {
        assert!(
            json_after(spec("claude"), Some(bad), Action::Install, false, &path()).is_err(),
            "{bad}"
        );
    }
    let blank = install("claude", Some("  \n"), false);
    assert!(parsed(&blank)["hooks"]["Stop"].is_array());
}

#[test]
fn uninstall_removes_everything_it_installed_and_nothing_else() {
    for agent in ["claude", "codex", "gemini", "openclaude", "commandcode"] {
        let installed = install(agent, Some("{\n  \"keep\": true\n}\n"), false);
        let removed = json_after(
            spec(agent),
            Some(&installed),
            Action::Uninstall,
            false,
            &path(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(parsed(&removed), json!({ "keep": true }), "{agent}");
    }
    assert_eq!(
        json_after(spec("claude"), None, Action::Uninstall, false, &path()).unwrap(),
        None
    );
}

#[test]
fn plans_describe_the_before_and_after_for_a_diff() {
    let path = PathBuf::from("/nowhere/settings.json");
    let fresh = plan_at("claude", Action::Install, &path, None, false).unwrap();
    assert!(fresh.changed);
    assert_eq!(fresh.before, None);
    assert!(fresh.after.as_deref().unwrap().contains("TYLLER_CLI"));

    let again = plan_at("claude", Action::Install, &path, fresh.after.clone(), false).unwrap();
    assert!(!again.changed);

    let remove = plan_at(
        "claude",
        Action::Uninstall,
        &path,
        fresh.after.clone(),
        false,
    )
    .unwrap();
    assert!(remove.changed);
    assert_eq!(parsed(remove.after.as_deref().unwrap()), json!({}));

    let value = serde_json::to_value(&fresh).unwrap();
    assert_eq!(value["action"], "install");
    assert!(value["changed"].as_bool().unwrap());
}

#[test]
fn applying_a_plan_writes_atomically_and_detects_concurrent_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".agent").join("settings.json");
    let first = plan_at("claude", Action::Install, &path, None, false).unwrap();
    apply_plan(&first).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        first.after.clone().unwrap()
    );

    // Second apply of the stale plan: the file is no longer absent.
    assert!(apply_plan(&first)
        .unwrap_err()
        .contains("changed since the preview"));

    let noop = plan_at(
        "claude",
        Action::Install,
        &path,
        read_existing(&path).unwrap(),
        false,
    )
    .unwrap();
    assert!(!noop.changed);
    apply_plan(&noop).unwrap();

    std::fs::write(&path, "{}").unwrap();
    let stale = plan_at("claude", Action::Install, &path, Some("{ }".into()), false).unwrap();
    assert!(apply_plan(&stale).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
}

#[cfg(unix)]
#[test]
fn temp_files_are_private_unique_and_never_leak_a_wider_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (first, first_path) = create_temp(dir.path(), "settings.json").unwrap();
    let (_second, second_path) = create_temp(dir.path(), "settings.json").unwrap();
    assert_ne!(first_path, second_path);
    let mode = first.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let target = dir.path().join("config.json");
    std::fs::write(&target, "{}\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    write_atomic(&target, "{\"a\":1}\n").unwrap();
    let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
    let fresh = dir.path().join("fresh.json");
    write_atomic(&fresh, "{}\n").unwrap();
    assert_eq!(
        std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let leftovers = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains("tyller-tmp"))
        .count();
    assert_eq!(leftovers, 2, "only the two files created directly above");
}

#[test]
fn reconcile_leaves_empty_arrays_the_user_wrote_alone() {
    let user = "{\n  \"hooks\": {\n    \"PreToolUse\": [],\n    \"BeforeTool\": []\n  }\n}\n";
    for agent in ["claude", "codex", "gemini", "openclaude", "commandcode"] {
        let out = install(agent, Some(user), false);
        let value = parsed(&out);
        for event in ["PreToolUse", "BeforeTool"] {
            if spec(agent)
                .events
                .iter()
                .any(|e| e.event == event && !e.wanted)
            {
                assert_eq!(value["hooks"][event], json!([]), "{agent} {event}");
            }
        }
        let removed = json_after(spec(agent), Some(&out), Action::Uninstall, false, &path())
            .unwrap()
            .unwrap();
        // A list Tyller wrote to goes when it ends up empty.
        let kept = if agent == "commandcode" {
            user.replace("    \"PreToolUse\": [],\n", "")
        } else {
            user.to_owned()
        };
        assert_eq!(removed, kept, "{agent}");
    }
}

#[cfg(unix)]
#[test]
fn symlinked_and_private_configs_keep_their_identity() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let managed = dir.path().join("managed.json");
    std::fs::write(&managed, "{}\n").unwrap();
    std::fs::set_permissions(&managed, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("settings.json");
    symlink(&managed, &link).unwrap();

    let plan = plan_at(
        "claude",
        Action::Install,
        &link,
        read_existing(&link).unwrap(),
        false,
    )
    .unwrap();
    apply_plan(&plan).unwrap();

    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(std::fs::read_to_string(&managed)
        .unwrap()
        .contains("TYLLER_CLI"));
    let mode = std::fs::metadata(&managed).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn the_pi_extension_calls_the_cli_and_stays_inert_elsewhere() {
    let extension = pi_extension();
    assert!(extension.contains("process.env.TYLLER_CLI"));
    assert!(extension.contains("process.env.TYLLER_PANE_ID"));
    assert!(extension.contains(r#"["hook", "pi", event]"#));
    assert!(extension.starts_with("// tyller-pi-notifications-v2"));
    assert!(extension.contains("windowsHide: true"));
    assert!(!extension.contains("777"));
    for event in ["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"] {
        assert!(extension.contains(&format!("\"{event}\"")), "{event}");
    }
    assert_eq!(
        extension.matches("pi.on(\"").count(),
        1 + PI_HOOKS.iter().filter(|hook| hook.wanted).count()
    );
}

#[test]
fn pi_install_replaces_only_tyller_owned_files() {
    let p = Path::new("/x/tyller-notifications.ts");
    assert_eq!(
        pi_after(None, Action::Install, p).unwrap().as_deref(),
        Some(pi_extension().as_str())
    );
    let v1 = "// tyller-pi-notifications-v1\nexport default () => {}\n";
    assert_eq!(
        pi_after(Some(v1), Action::Install, p).unwrap().as_deref(),
        Some(pi_extension().as_str())
    );
    assert!(pi_after(Some("export const mine = true;"), Action::Install, p).is_err());
    assert_eq!(
        pi_after(Some("  \n"), Action::Install, p)
            .unwrap()
            .as_deref(),
        Some(pi_extension().as_str())
    );

    assert_eq!(
        pi_after(Some(pi_extension().as_str()), Action::Uninstall, p).unwrap(),
        None
    );
    assert_eq!(pi_after(None, Action::Uninstall, p).unwrap(), None);
    assert_eq!(
        pi_after(Some("export const mine = true;"), Action::Uninstall, p)
            .unwrap()
            .as_deref(),
        Some("export const mine = true;")
    );
}

#[test]
fn pi_plan_install_and_uninstall_round_trip_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ext").join(PI_EXTENSION_FILE);
    let install = plan_at("pi", Action::Install, &path, None, false).unwrap();
    apply_plan(&install).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), pi_extension());
    let existing = read_existing(&path).unwrap();
    assert!(
        !plan_at("pi", Action::Install, &path, existing.clone(), false)
            .unwrap()
            .changed
    );
    apply_plan(&plan_at("pi", Action::Uninstall, &path, existing, false).unwrap()).unwrap();
    assert!(!path.exists());
}

#[test]
fn the_opencode_plugin_installs_both_parts_and_leaves_foreign_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("tyller-notifications")
        .join(OPENCODE_TUI_FILE);
    let server = path.with_file_name(OPENCODE_SERVER_FILE);
    let plan = |action| {
        plan_at(
            "opencode",
            action,
            &path,
            read_existing(&path).unwrap(),
            false,
        )
    };
    apply_plan(&plan(Action::Install).unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), OPENCODE_TUI);
    assert_eq!(std::fs::read_to_string(&server).unwrap(), OPENCODE_SERVER);
    assert!(OPENCODE_TUI.contains(OPENCODE_FAMILY) && OPENCODE_SERVER.contains(OPENCODE_FAMILY));
    assert!(!plan(Action::Install).unwrap().changed);
    // A missing server part alone is repaired.
    std::fs::remove_file(&server).unwrap();
    apply_plan(&plan(Action::Install).unwrap()).unwrap();
    assert!(server.exists());
    apply_plan(&plan(Action::Uninstall).unwrap()).unwrap();
    assert!(!path.exists() && !server.exists());
    std::fs::write(&server, "export default mine;").unwrap();
    assert!(plan(Action::Install).is_err());
    assert!(!plan(Action::Uninstall).unwrap().changed);
}

#[test]
fn the_kilo_plugin_is_listed_in_its_own_file_beside_the_persons_settings() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let path = config_path(home, "kilo").unwrap();
    let list = home.join(".config/kilo").join(KILO_LIST_FILE);
    let read = || std::fs::read_to_string(&list).unwrap();
    let plan = |action| plan_in(home, "kilo", action);
    let run = |action| apply_plan(&plan(action).unwrap()).unwrap();
    run(Action::Install);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), KILO_TUI);
    assert!(KILO_TUI.contains(KILO_FAMILY));
    assert_eq!(parsed(&read())["plugin"], json!([KILO_LIST_ENTRY]));
    // The entry is relative to the list and names the file that was written.
    assert_eq!(
        list.with_file_name("tyller-notifications").join("tui.js"),
        path
    );
    assert!(!plan(Action::Install).unwrap().changed);
    run(Action::Uninstall);
    assert!(!path.exists() && !list.exists());

    let mine = "{\n  // mine\n  \"theme\": \"nord\",\n  \"plugin\": [\"other\"]\n}\n";
    std::fs::write(&list, mine).unwrap();
    run(Action::Install);
    let both = read();
    assert!(
        both.contains("// mine") && both.contains("\"nord\""),
        "{both}"
    );
    assert!(
        both.contains("\"other\"") && both.contains(KILO_LIST_ENTRY),
        "{both}"
    );
    run(Action::Uninstall);
    assert!(
        !read().contains("tyller") && read().contains("// mine") && read().contains("\"other\"")
    );

    // A list it cannot read is left alone, and nothing else is written.
    std::fs::write(&list, "{ mine").unwrap();
    assert!(plan(Action::Install).is_err());
    assert!(!path.exists());
}

#[test]
fn antigravity_hooks_are_a_named_set_beside_the_owners_own() {
    let spec = find("antigravity").unwrap();
    let path = Path::new("/x/hooks.json");
    let mine = r#"{"mine":{"Stop":[{"command":"./mine.sh"}]}}"#;
    let after = json_after(spec, Some(mine), Action::Install, false, path)
        .unwrap()
        .unwrap();
    let value: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(value["mine"]["Stop"][0]["command"], "./mine.sh");
    for event in ["SessionStart", "PreInvocation", "Stop"] {
        let command = value["tyller"][event][0]["command"].as_str().unwrap();
        assert!(
            command.contains(&format!("hook antigravity {event}")),
            "{command}"
        );
    }
    let again = json_after(spec, Some(&after), Action::Install, false, path)
        .unwrap()
        .unwrap();
    assert_eq!(again, after);
    let removed = json_after(spec, Some(&after), Action::Uninstall, false, path)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&removed).unwrap(),
        serde_json::from_str::<Value>(mine).unwrap()
    );
}

#[test]
fn unknown_agents_and_actions_are_rejected() {
    assert!(find("nobody").is_err());
    assert!(Action::parse("explode").is_err());
    assert!(!hooks_status("nobody"));
}

#[test]
fn conout_marker_matches_detector_format() {
    assert_eq!(
        conout_marker("gemini", "attention"),
        "\u{1b}]777;notify;Terax;gemini;attention\u{7}"
    );
}

#[test]
fn openclaude_and_commandcode_install_only_the_events_they_have() {
    assert_eq!(
        wanted("openclaude"),
        [
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Stop",
            "SessionEnd"
        ]
    );
    let commandcode = ["SessionStart", "PreToolUse", "PostToolUse", "Stop"];
    assert_eq!(wanted("commandcode"), commandcode);
    for windows in [false, true] {
        let value = parsed(&install("commandcode", None, windows));
        for event in commandcode {
            let group = &value["hooks"][event][0];
            // With a matcher the other two events never fire.
            let matcher = event.ends_with("ToolUse").then(|| json!(".*"));
            assert_eq!(group.get("matcher"), matcher.as_ref(), "{event}");
            let hook = group["hooks"][0].as_object().unwrap();
            assert_eq!(hook.len(), 2, "only type and command: {hook:?}");
            assert_eq!(hook["type"], "command");
            assert!(commands(&value, event)[0].contains(&format!("hook commandcode {event}")));
        }
    }
}

#[test]
fn a_start_by_tyller_does_what_the_enable_button_does_for_four_agents() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let status = |agent: &str| !plan_in(home, agent, Action::Install).unwrap().changed;
    for program in [
        "/opt/claude",
        "codex",
        "agy",
        "pi",
        "gemini",
        "freebuff",
        "my-opencode",
        "sh",
    ] {
        turn_on_hooks_in(home, program).unwrap();
    }
    assert_eq!(std::fs::read_dir(home).unwrap().count(), 0);

    for (agent, program) in [
        ("opencode", "/opt/opencode"),
        ("openclaude", "openclaude"),
        ("commandcode", "/x/commandcode"),
        ("kilo", "/opt/kilo"),
    ] {
        let path = config_path(home, agent).unwrap();
        let button = plan_in(home, agent, Action::Install).unwrap().after;
        assert!(!status(agent));
        turn_on_hooks_in(home, program).unwrap();
        assert!(status(agent), "{agent}");
        assert_eq!(read_existing(&path).unwrap(), button, "{agent}");
        turn_on_hooks_in(home, program).unwrap();
        assert_eq!(read_existing(&path).unwrap(), button, "{agent}");
        apply_plan(&plan_in(home, agent, Action::Uninstall).unwrap()).unwrap();
        assert!(!status(agent), "{agent}");
    }

    // A file it cannot read as settings is left as it is.
    let path = config_path(home, "openclaude").unwrap();
    std::fs::write(&path, "{ mine").unwrap();
    assert!(turn_on_hooks_in(home, "openclaude").is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ mine");
}

/// Orca writes its hooks into the same files, on the same events.
#[test]
fn foreign_hooks_and_keys_stay_byte_for_byte_through_install_and_removal() {
    let entry = |event: &str, extra: &str| {
        format!(
            "{{ {extra}\"hooks\" :[ {{\"type\":\"command\",   \"command\": \"if [ -x '/o/orca hook.sh' ]; then '/o/orca hook.sh' {event}; fi\", \"timeout\": 130}} ] }}"
        )
    };
    let events = [
        ("SessionStart", ""),
        ("UserPromptSubmit", ""),
        ("Stop", ""),
        ("StopFailure", ""),
        ("PermissionRequest", "\"matcher\": \"*\", "),
        ("PreToolUse", "\"matcher\": \".*\", "),
        ("PostToolUse", "\"matcher\": \".*\", "),
    ];
    let groups: Vec<String> = events
        .iter()
        .map(|(event, extra)| format!("\t\"{event}\": [\n\t  {}\n\t]", entry(event, extra)))
        .collect();
    let user = format!(
        "{{\n  \"model\" : \"m\\u00e9\",\n  \"n\": 1.50,\n  \"hooks\": {{\n{}\n  }},\n  \"permissions\": {{\"allow\":[ ]}}\n}}\n\n",
        groups.join(",\n")
    );
    let apply = |agent: &str, text: &str, action| {
        json_after(spec(agent), Some(text), action, false, &path())
            .unwrap()
            .unwrap()
    };
    for agent in ["openclaude", "commandcode"] {
        let installed = apply(agent, &user, Action::Install);
        for (event, extra) in events {
            assert!(installed.contains(&entry(event, extra)), "{agent} {event}");
            let ours = usize::from(wanted(agent).contains(&event));
            assert_eq!(
                commands(&parsed(&installed), event).len(),
                1 + ours,
                "{agent} {event}"
            );
        }
        for kept in [
            "\"model\" : \"m\\u00e9\"",
            "\"n\": 1.50",
            "\"permissions\": {\"allow\":[ ]}\n}\n\n",
        ] {
            assert!(installed.contains(kept), "{agent} {kept}");
        }
        assert_eq!(
            apply(agent, &installed, Action::Install),
            installed,
            "{agent}"
        );
        assert_eq!(apply(agent, &installed, Action::Uninstall), user, "{agent}");
    }
}

/// What the version before the rename wrote: the same text under the old name.
fn as_terax(text: &str) -> String {
    text.replace("tyller", "terax")
        .replace("TYLLER", "TERAX")
        .replace("Tyller", "Terax")
}

#[test]
fn the_next_start_moves_every_agents_hooks_to_the_new_name_and_no_agent_keeps_both() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let put = |path: &Path, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let fresh = |agent: &str| plan_in(home, agent, Action::Install).unwrap();
    // Hooks in the agents' own JSON, beside a person's own hook.
    let mine = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}]}}"#;
    for agent in ["claude", "antigravity"] {
        let path = config_path(home, agent).unwrap();
        let installed = json_after(spec(agent), Some(mine), Action::Install, false, &path)
            .unwrap()
            .unwrap();
        put(&path, &as_terax(&installed));
    }
    // Files that were ours as a whole, under the old names.
    for agent in ["pi", "opencode", "kilo"] {
        let new = PathBuf::from(fresh(agent).path);
        put(
            &PathBuf::from(as_terax(&new.to_string_lossy())),
            &as_terax(&fresh(agent).after.unwrap()),
        );
    }
    let old_opencode = home.join(".config/opencode/plugins/terax-notifications");
    put(&old_opencode.join("index.js"), &as_terax(OPENCODE_SERVER));
    put(&old_opencode.join("notes.txt"), "a person's own file");
    put(
        &home.join(".config/kilo/tui.jsonc"),
        "{ \"plugin\": [\"./terax-notifications/tui.js\", \"./mine.js\"] }\n",
    );
    // An agent that never had our hooks.
    let codex = config_path(home, "codex").unwrap();
    put(&codex, mine);

    move_to_new_name_in(home);

    for agent in ["claude", "antigravity", "pi", "opencode", "kilo"] {
        assert!(
            !fresh(agent).changed,
            "{agent} has the hooks of this version"
        );
    }
    let mut left = Vec::new();
    let mut dirs = vec![home.to_path_buf()];
    while let Some(next) = dirs.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.to_string_lossy().contains("terax")
                || std::fs::read_to_string(&path)
                    .unwrap()
                    .to_lowercase()
                    .contains("terax")
            {
                left.push(path);
            }
        }
    }
    assert_eq!(
        left,
        [old_opencode.join("notes.txt")],
        "only the person's own file keeps the old folder"
    );
    let claude = std::fs::read_to_string(config_path(home, "claude").unwrap()).unwrap();
    assert!(claude.contains("say done") && claude.matches("TYLLER_CLI").count() > 0);
    assert!(!home.join(".config/kilo/terax-notifications").exists());
    assert!(std::fs::read_to_string(home.join(".config/kilo/tui.jsonc"))
        .unwrap()
        .contains("./mine.js"));
    assert_eq!(
        std::fs::read_to_string(&codex).unwrap(),
        mine,
        "an agent without our hooks is not touched"
    );

    // A second start changes nothing.
    let before = std::fs::read_to_string(config_path(home, "claude").unwrap()).unwrap();
    move_to_new_name_in(home);
    assert_eq!(
        std::fs::read_to_string(config_path(home, "claude").unwrap()).unwrap(),
        before
    );
}

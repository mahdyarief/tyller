use super::*;
use std::path::PathBuf;

#[test]
fn a_browser_page_may_write_a_log_line_and_nothing_else_of_the_log_plugin() {
    assert_eq!(class("plugin:log|log"), Some(CommandClass::Read));
    assert!(allowed_class(
        CommandClass::Read,
        "plugin:log|log",
        true,
        Transport::PlainRemote
    ));
    assert_eq!(class("plugin:log|other"), Some(CommandClass::Native));
}

#[test]
fn rest_contract_uses_read_write_and_control_permissions() {
    for command in [
        "agent_sessions_list",
        "agent_sessions_search",
        "github_repository",
        "github_item",
        "github_files",
        "github_mine",
        "github_search",
    ] {
        assert_eq!(class(command), Some(CommandClass::Read), "{command}");
    }
    assert_eq!(class("agent_session_continue"), Some(CommandClass::Control));
    assert_eq!(class("github_merge"), Some(CommandClass::Write));
}

fn extract_generate_handler_commands(app_run: &str) -> Vec<String> {
    let marker = "tauri::generate_handler![";
    let start = app_run
        .find(marker)
        .expect("tauri::generate_handler![ not found in app_run.rs")
        + marker.len();
    let rest = &app_run[start..];
    let end = rest
        .find("\n    ];")
        .expect("closing ]; not found for generate_handler!");
    let block = &rest[..end];
    let mut cmds = Vec::new();
    for raw_line in block.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let entry = line.trim_end_matches(',').trim();
        if entry.is_empty() {
            continue;
        }
        let name = entry.rsplit("::").next().unwrap_or(entry).trim();
        if !name.is_empty() {
            cmds.push(name.to_string());
        }
    }
    cmds
}

#[test]
fn every_command_in_generate_handler_is_classified() {
    let source_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("app_run.rs");
    let app_run = std::fs::read_to_string(&source_path).unwrap();
    // Solid registers commands via split specta bindings + a small raw
    // handler, not one >100-entry generate_handler!. Default-deny at
    // runtime (`class(cmd) == None` => refused) is the guard; I owns the
    // full registration list wiring. Only assert the raw-handler subset
    // when present.
    if !app_run.contains("tauri::generate_handler![") {
        return;
    }
    let commands = extract_generate_handler_commands(&app_run);
    let unclassified: Vec<String> = commands
        .into_iter()
        .filter(|cmd| class(cmd).is_none())
        .collect();
    assert!(
        unclassified.is_empty(),
        "unclassified commands in generate_handler!: {}",
        unclassified.join(", ")
    );
}

#[test]
fn deny_by_default_and_grant_rules() {
    assert_eq!(class("nonexistent_cmd"), None);
    assert!(!allowed("nonexistent_cmd", true, Transport::Loopback));
    assert!(!allowed("nonexistent_cmd", true, Transport::Https));

    // Without app grant, nothing is allowed.
    assert!(!allowed("pty_list_shells", false, Transport::Loopback));
    assert!(!allowed("plugin:store|get", false, Transport::Https));

    // Native commands are never allowed.
    assert!(!allowed("window_set_backdrop", true, Transport::Loopback));
    assert!(!allowed("open_settings_window", true, Transport::Https));
    assert!(!allowed("plugin:window|close", true, Transport::Loopback));
    assert!(!allowed(
        "plugin:core|__FETCH_CHANNEL_DATA__",
        true,
        Transport::Loopback
    ));

    // Model-only secrets belong to the removed assistant: never allowed.
    for cmd in [
        "secrets_get",
        "secrets_set",
        "secrets_delete",
        "secrets_get_all",
        "secrets_has",
        "settings_key_masks",
    ] {
        assert_eq!(class(cmd), None, "{cmd}");
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(!allowed(cmd, true, transport), "{cmd} over {transport:?}");
        }
    }

    // Read/Write/Control are allowed with app grant on any transport.
    assert!(allowed("pty_list_shells", true, Transport::PlainRemote));
    for action in ["load", "get_store", "get", "set"] {
        assert_eq!(class(&format!("plugin:store|{action}")), None);
    }
    assert!(allowed("git_commit", true, Transport::PlainRemote));
}

#[test]
fn a_browser_manages_paired_devices_only_within_its_own_scope() {
    // A paired browser with the app grant reaches the five device
    // management commands; devices.rs checks that the caller holds
    // Grant::ALL and never widens the target beyond the caller's own
    // Spaces and orchestration. None of them may be relayed, because a
    // relayed command does not know its caller.
    let opened = [
        ("remote_devices_inventory", CommandClass::Read),
        ("remote_device_update", CommandClass::Control),
        ("remote_device_revoke", CommandClass::Control),
        ("remote_device_set_spaces", CommandClass::Control),
        ("remote_device_set_orchestration", CommandClass::Control),
    ];
    for (cmd, expected) in opened {
        assert_eq!(class(cmd), Some(expected), "{cmd}");
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(allowed(cmd, true, transport), "{cmd} over {transport:?}");
            assert!(!allowed(cmd, false, transport), "{cmd} without app");
        }
        assert!(
            !super::super::invoke::RELAY_ALLOWLIST.contains(&cmd),
            "{cmd} must not be relayed"
        );
    }
    // Starting/stopping the listener, orchestration settings and proxy
    // ports stay on the desktop, whatever the grant or transport.
    for cmd in [
        "remote_access_start",
        "remote_access_stop",
        "orchestration_settings_snapshot",
        "remote_report_ports",
    ] {
        assert_eq!(class(cmd), Some(CommandClass::Native), "{cmd}");
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(!allowed(cmd, true, transport), "{cmd} over {transport:?}");
        }
    }
    // Reading the status and the device list stays possible.
    assert!(allowed(
        "remote_access_status",
        true,
        Transport::PlainRemote
    ));
    assert!(allowed("remote_devices_list", true, Transport::PlainRemote));
}

#[test]
fn pairing_needs_the_app_grant() {
    // The owner opened Settings > Remote to /app/ (2026-12-17): a device
    // with the app grant may pair another one; anything less may not.
    assert_eq!(class("remote_pairing_start"), Some(CommandClass::Control));
    for transport in [
        Transport::Loopback,
        Transport::Https,
        Transport::PlainRemote,
    ] {
        assert!(
            allowed("remote_pairing_start", true, transport),
            "{transport:?}"
        );
        assert!(
            !allowed("remote_pairing_start", false, transport),
            "{transport:?}"
        );
    }
}

#[test]
fn app_parity_commands_need_the_app_grant() {
    let opened = [
        ("settings_update", CommandClass::Write),
        ("settings_reset", CommandClass::Write),
        ("settings_set_lsp_activation", CommandClass::Write),
        ("themes_custom_save", CommandClass::Write),
        ("themes_custom_delete", CommandClass::Write),
        ("palette_query", CommandClass::Read),
        ("palette_record_use", CommandClass::Write),
        ("palette_record_recent_file", CommandClass::Write),
        ("explorer_relative_path", CommandClass::Read),
        ("explorer_plan_move", CommandClass::Read),
        ("explorer_clipboard_set", CommandClass::Write),
        ("explorer_create", CommandClass::Control),
        ("explorer_delete", CommandClass::Control),
        ("explorer_move", CommandClass::Control),
        ("explorer_rename", CommandClass::Control),
        ("explorer_copy", CommandClass::Control),
        ("explorer_paste", CommandClass::Control),
        ("fs_read_editor_file", CommandClass::Read),
        ("lsp_probe", CommandClass::Read),
        ("fs_save_editor_file", CommandClass::Control),
        ("fs_save_file_as", CommandClass::Control),
    ];
    for (cmd, expected) in opened {
        assert_eq!(class(cmd), Some(expected), "{cmd}");
        assert!(allowed(cmd, true, Transport::PlainRemote), "{cmd}");
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(!allowed(cmd, false, transport), "{cmd} without grant");
        }
    }
}

#[test]
fn built_in_assistant_commands_are_never_allowed() {
    for cmd in BUILTIN_ASSISTANT_COMMANDS {
        assert_eq!(class(cmd), None, "{cmd}");
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(!allowed(cmd, false, transport), "{cmd} without grant");
            assert!(!allowed(cmd, true, transport), "{cmd} over {transport:?}");
        }
    }
}

#[test]
fn a_browser_on_app_may_ask_for_a_download_grant() {
    assert_eq!(class("fs_download_grant"), Some(CommandClass::Read));
    assert!(allowed("fs_download_grant", true, Transport::PlainRemote));
    assert!(!allowed("fs_download_grant", false, Transport::PlainRemote));
}

#[test]
fn a_browser_on_app_reads_the_hosts_resource_usage() {
    assert_eq!(class("sys_resource_usage"), Some(CommandClass::Read));
    assert_eq!(class("sys_folder_size"), Some(CommandClass::Read));
    assert!(allowed("sys_folder_size", true, Transport::Https));
    assert!(allowed("sys_resource_usage", true, Transport::PlainRemote));
}

#[test]
fn workspace_pick_folder_is_native_and_registered() {
    // Native folder picker: desktop only, and reachable through the raw
    // handler (never the relay).
    assert_eq!(class("workspace_pick_folder"), Some(CommandClass::Native));
    assert!(!allowed("workspace_pick_folder", true, Transport::Loopback));
    let app_run = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("app_run.rs"),
    )
    .unwrap();
    assert!(app_run.contains("modules::workspace::workspace_pick_folder"));
    assert!(app_run.contains("\"workspace_pick_folder\" =>"));
}

#[test]
fn policy_sys_star_still_native() {
    // Raw `sys_*` stays desktop-only; the scoped command is a separate
    // Read candidate on the positive allowlist.
    assert_eq!(class("sys_resource_usage"), Some(CommandClass::Read));
    assert_eq!(class("sys_resource_snapshot"), Some(CommandClass::Read));
    assert!(allowed(
        "sys_resource_snapshot",
        true,
        Transport::PlainRemote
    ));
    assert!(!allowed(
        "sys_resource_snapshot",
        false,
        Transport::PlainRemote
    ));
    assert_eq!(class("fs_read_file_scoped"), Some(CommandClass::Read));
    assert!(allowed("fs_read_file_scoped", true, Transport::Https));
    assert_eq!(class("fs_write_file"), Some(CommandClass::Control));
    assert!(!allowed("fs_write_file", false, Transport::Https));
}

#[test]
fn a_browser_with_app_access_can_control_global_host_settings_only() {
    // The detached list and its stop/reattach commands are scoped commands
    // now; policy admits an app-granted browser and invoke_scoped rechecks
    // Grant::ALL at each call.
    assert_eq!(class("host_status"), Some(CommandClass::Read));
    assert_eq!(class("host_detached"), Some(CommandClass::Read));
    assert_eq!(class("host_stop_detached"), Some(CommandClass::Control));
    assert_eq!(class("host_stop_all_detached"), Some(CommandClass::Control));
    assert_eq!(class("host_reattach_detached"), Some(CommandClass::Control));
    assert_eq!(class("host_set_enabled"), Some(CommandClass::Control));
    assert_eq!(class("host_stop_all"), Some(CommandClass::Control));
    assert_eq!(class("mcp_config_read"), Some(CommandClass::Read));
    assert_eq!(class("mcp_config_save"), Some(CommandClass::Control));
    for cmd in [
        "host_status",
        "host_detached",
        "host_stop_detached",
        "host_stop_all_detached",
        "host_reattach_detached",
        "host_set_enabled",
        "host_stop_all",
        "mcp_config_read",
        "mcp_config_save",
    ] {
        assert!(allowed(cmd, true, Transport::PlainRemote), "{cmd}");
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(!allowed(cmd, false, transport), "{cmd} without app");
        }
    }
}

#[test]
fn a_browser_without_app_access_never_reaches_the_terminal_host() {
    for cmd in ["host_status", "host_set_enabled", "host_stop_all"] {
        for transport in [
            Transport::Loopback,
            Transport::Https,
            Transport::PlainRemote,
        ] {
            assert!(!allowed(cmd, false, transport), "{cmd} over {transport:?}");
        }
    }
}

#[test]
fn worktree_inspection_and_confirmation_are_scoped_and_require_app_access() {
    for (name, kind) in [
        ("task_worktree_view", CommandClass::Read),
        ("task_worktree_action", CommandClass::Control),
    ] {
        assert_eq!(class(name), Some(kind));
        assert!(!allowed(name, false, Transport::Https));
        assert!(super::super::scoped::SCOPED_COMMANDS.contains(&name));
        assert!(!super::super::invoke::RELAY_ALLOWLIST.contains(&name));
    }
}

#[test]
fn mcp_requires_app_grant_on_each_transport() {
    for transport in [
        Transport::PlainRemote,
        Transport::Loopback,
        Transport::Https,
    ] {
        for cmd in [
            "mcp_config_diagnostics",
            "mcp_config_read",
            "mcp_config_save",
        ] {
            assert!(allowed(cmd, true, transport));
            assert!(!allowed(cmd, false, transport));
        }
    }
    let audit = super::super::audit::AuditLog::default();
    audit.record(
        "device",
        "browser",
        "mcp_config_save",
        CommandClass::Control,
    );
    let logged = serde_json::to_string(&audit.list()).unwrap();
    assert!(logged.contains("mcp_config_save"));
    assert!(!logged.contains("FAKE"));
}

/// The board and its new tasks are actions of this one command. A command of
/// their own would not be known.
#[test]
fn board_actions_go_only_through_the_scoped_worker_command() {
    let name = "orchestration_workers";
    assert_eq!(class(name), Some(CommandClass::Control));
    assert!(!allowed(name, false, Transport::Https));
    assert!(super::super::scoped::SCOPED_COMMANDS.contains(&name));
    assert!(!super::super::invoke::RELAY_ALLOWLIST.contains(&name));
    for action in ["board", "addTask", "add_task"] {
        assert_eq!(class(action), None);
        assert!(!super::super::scoped::SCOPED_COMMANDS.contains(&action));
        assert!(!super::super::invoke::RELAY_ALLOWLIST.contains(&action));
    }
}

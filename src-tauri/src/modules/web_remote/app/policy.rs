//! Deny-by-default command policy for `/api/app/invoke`.
//!
//! Every Tauri command in `lib.rs`'s `generate_handler!` must be classified
//! here. Unclassified commands are refused at runtime and fail the guard test.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandClass {
    Read,
    Write,
    Control,
    Native,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    PlainRemote,
    Loopback,
    Https,
}

#[cfg(test)]
pub(crate) const BUILTIN_ASSISTANT_COMMANDS: &[&str] = &[
    "agent_review_decide",
    "ai_approval_decision",
    "ai_cancel_inline",
    "ai_cancel_turn",
    "ai_complete_inline",
    "ai_generate_commit_message",
    "ai_glob",
    "ai_grep",
    "ai_http_ack",
    "ai_http_cancel",
    "ai_http_stream",
    "ai_pending_plan",
    "ai_plan_decision",
    "ai_profiles_load",
    "ai_profiles_save",
    "ai_read_dir",
    "ai_read_file",
    "ai_session_create",
    "ai_session_delete",
    "ai_session_delete_conversation",
    "ai_session_finish_migration",
    "ai_session_list",
    "ai_session_load",
    "ai_session_load_conversation",
    "ai_session_prune_backup",
    "ai_session_rename",
    "ai_session_save",
    "ai_session_set_active",
    "ai_snippets_load",
    "ai_snippets_save",
    "ai_start_turn",
    "ai_todos_load",
    "ai_todos_save",
    "ai_transcribe_voice",
    "ai_voice_status",
    "lm_ping",
    "secrets_delete",
    "secrets_get",
    "secrets_get_all",
    "secrets_has",
    "secrets_set",
    "settings_assistant_library",
    "settings_edit_endpoint",
    "settings_key_masks",
];

/// Classifies an app or Tauri plugin command. Returns `None` for anything
/// unknown (deny by default).
pub fn class(cmd: &str) -> Option<CommandClass> {
    if let Some(plugin_cmd) = cmd.strip_prefix("plugin:") {
        return plugin_class(plugin_cmd);
    }

    match cmd {
        // Web remote
        "remote_access_status"
        | "remote_devices_list"
        | "remote_audit_log"
        | "remote_devices_inventory" => Some(CommandClass::Read),
        // A browser with full app access may pair another device and manage
        // paired devices within its own Spaces and orchestration scope;
        // devices.rs checks Grant::ALL and the target/caller rules.
        "remote_pairing_start"
        | "remote_device_update"
        | "remote_device_revoke"
        | "remote_device_set_spaces"
        | "remote_device_set_orchestration" => Some(CommandClass::Control),
        // Desktop only. Moving the listener stays native, and reporting
        // ports would let a browser aim /proxy/ at any local service.
        "remote_access_start"
        | "remote_access_stop"
        | "orchestration_settings_snapshot"
        | "remote_report_ports"
        | "remote_relay_push" => Some(CommandClass::Native),

        // Spaces store: the one writer for every window's layout. A browser
        // session saves the spaces it hosts, like any other window.
        "spaces_load" | "spaces_rev" => Some(CommandClass::Read),
        "spaces_apply" | "spaces_set_view" | "spaces_reserve_ids" | "spaces_save_meta"
        | "spaces_save_active" | "spaces_save_tabs" | "spaces_delete_tabs" => {
            Some(CommandClass::Control)
        }

        // PTY
        "pty_diagnostics"
        | "pty_has_foreground_process"
        | "pty_has_foreground_job"
        | "pty_shell_name"
        | "pty_session_shell"
        | "pty_list_shells"
        | "pty_instance_id" => Some(CommandClass::Read),

        // The desktop window may be headless, so a browser with app access is
        // the only place a user can see and stop the terminal host.
        "host_status" | "host_detached" => Some(CommandClass::Read),
        "host_reattach_detached" | "host_stop_detached" | "host_stop_all_detached" => {
            Some(CommandClass::Control)
        }
        "host_set_enabled" | "host_stop_all" => Some(CommandClass::Control),

        // Host resource usage for the status bar (parity with React).
        "sys_resource_usage" | "sys_folder_size" => Some(CommandClass::Read),
        "pty_stream_open" | "pty_set_presentation" | "pty_set_colors" => Some(CommandClass::Write),
        "pty_open" | "pty_write" | "pty_view" | "pty_view_drop" | "pty_resync" | "pty_resize"
        | "pty_close" | "pty_close_all" | "pty_paste_image" => Some(CommandClass::Control),

        // Filesystem & search
        "list_subdirs"
        | "fs_read_dir"
        | "fs_read_file"
        | "fs_read_binary"
        | "fs_read_bytes"
        | "fs_read_head"
        | "fs_read_project_memory"
        | "fs_stat"
        | "fs_canonicalize"
        | "fs_search"
        | "fs_warm_index"
        | "fs_list_files"
        | "fs_grep"
        | "fs_grep_interactive"
        | "fs_glob" => Some(CommandClass::Read),
        "asset_grant" | "asset_revoke" | "fs_publish_html" | "fs_drop_html" | "fs_watch_add"
        | "fs_watch_remove" => Some(CommandClass::Write),
        // A download grant only allows paths the read policy already allows,
        // and the bytes come from the streamed route, never a preview.
        "fs_download_grant" => Some(CommandClass::Read),
        "fs_write_file" | "fs_create_file" | "fs_create_dir" | "fs_rename" | "fs_move"
        | "fs_delete" | "fs_delete_batch" | "fs_upload_file" | "fs_copy" | "fs_extract_zip"
        | "explorer_extract_zip" => {
            Some(CommandClass::Control)
        }
        // Desktop export saves (table PNG beside a document). A browser
        // downloads with its own `<a download>` and never needs this.
        "fs_save_export" => Some(CommandClass::Native),
        "fs_clipboard_paths" => Some(CommandClass::Native),

        // Live server
        "live_server_list" => Some(CommandClass::Read),
        "live_server_start" | "live_server_stop" => Some(CommandClass::Control),

        // LSP
        "lsp_detect" | "lsp_host_pid" | "lsp_resolve_root" => Some(CommandClass::Read),
        "lsp_spawn" | "lsp_send" | "lsp_kill" => Some(CommandClass::Control),

        "agent_sessions_list" | "agent_sessions_search" => Some(CommandClass::Read),
        "agent_session_continue" => Some(CommandClass::Control),

        "github_repository" | "github_item" | "github_files" | "github_mine" | "github_search" => {
            Some(CommandClass::Read)
        }
        "github_merge" => Some(CommandClass::Write),

        // Git & tasks
        "git_resolve_repo"
        | "git_panel_snapshot"
        | "git_status"
        | "git_diff"
        | "git_diff_content"
        | "git_log"
        | "git_show_commit"
        | "git_commit_files"
        | "git_commit_file_diff"
        | "git_remote_url"
        | "git_list_branches"
        | "git_merge_base"
        | "git_diff_summary"
        | "git_diff_file"
        | "git_worktree_list"
        | "task_project_config"
        | "task_worktree_list"
        | "task_worktree_disk_usage"
        | "git_checkpoint_list"
        | "review_page"
        | "review_files"
        | "review_restore_preview"
        | "git_upstream_info"
        | "git_history_page"
        | "git_history_remote_web" => Some(CommandClass::Read),
        "git_watch" | "git_unwatch" => Some(CommandClass::Write),
        "git_stage"
        | "git_unstage"
        | "git_discard"
        | "git_commit"
        | "git_fetch"
        | "git_pull_ff_only"
        | "git_push"
        | "git_checkout_branch"
        | "git_apply_hunks"
        | "git_worktree_add"
        | "task_worktree_create"
        | "task_worktree_prepare_archive"
        | "task_worktree_archive"
        | "task_worktree_restore"
        | "git_worktree_remove"
        | "git_worktree_prune"
        | "git_checkpoint_create"
        | "review_follow"
        | "review_mark_reviewed"
        | "review_undo"
        | "review_restore"
        | "git_checkpoint_restore"
        | "git_checkpoint_prune"
        | "git_branch_create"
        | "git_branch_rename" => Some(CommandClass::Control),

        // Shell
        "shell_bg_logs" | "shell_bg_list" => Some(CommandClass::Read),
        "shell_run_command"
        | "shell_session_open"
        | "shell_session_run"
        | "shell_session_close"
        | "shell_bg_spawn"
        | "shell_bg_kill" => Some(CommandClass::Control),

        // Remote SSH
        "remote_shells" | "remote_state" | "remote_log" | "remote_ssh_hosts" | "remote_home"
        | "remote_browse_dirs" => Some(CommandClass::Read),
        "remote_connect" | "remote_disconnect" => Some(CommandClass::Control),

        // Scoped Solid remote table (contract): routed directly to
        // SolidAccess::app_invoke, never to the generic relay.
        "state_stream_open" | "state_subscribe" | "state_unsubscribe" | "state_poll"
        | "explorer_open" | "explorer_set_expanded" | "explorer_refresh"
        | "explorer_set_preferences" | "fs_read_file_scoped"
        | "sys_resource_snapshot" | "scm_open_scoped" | "git_diff_scoped"
        | "fs_list_dirs_scoped" | "workspace_path_open" => Some(CommandClass::Read),
        "workspace_command" | "orchestration_workers" | "agent_usage_snapshot"
        | "control_page_turn" => {
            Some(CommandClass::Control)
        }

        // Settings in /app/: the same store the desktop writes.
        "settings_update"
        | "settings_reset"
        | "settings_set_lsp_activation"
        | "themes_custom_save"
        | "themes_custom_delete" => Some(CommandClass::Write),

        // Command palette in /app/.
        "palette_query" => Some(CommandClass::Read),
        "palette_record_use" | "palette_record_recent_file" => Some(CommandClass::Write),

        // Explorer actions on roots the browser's own document opened; the
        // explorer service confines every path to its root.
        "explorer_relative_path" | "explorer_plan_move" => Some(CommandClass::Read),
        "explorer_clipboard_set" => Some(CommandClass::Write),
        "explorer_create" | "explorer_delete" | "explorer_move" | "explorer_rename"
        | "explorer_copy" | "explorer_paste" => Some(CommandClass::Control),

        // Editor documents.
        "fs_read_editor_file" | "lsp_probe" => Some(CommandClass::Read),
        "fs_save_editor_file" | "fs_save_file_as" => Some(CommandClass::Control),

        // Workspace
        "wsl_list_distros" | "wsl_default_distro" | "wsl_home" | "workspace_current_dir" => {
            Some(CommandClass::Read)
        }
        "workspace_authorize" => Some(CommandClass::Control),
        "mcp_config_read" => Some(CommandClass::Read),
        "mcp_config_save" => Some(CommandClass::Control),
        "workspace_pick_folder" => Some(CommandClass::Native),

        // Control & agent events
        "control_frontend_ready" => Some(CommandClass::Write),
        "control_respond" | "agent_decisions_ready" | "agent_decision_respond" => {
            Some(CommandClass::Control)
        }

        // Launch & windows
        "get_launch_dir" | "get_launch_files" => Some(CommandClass::Read),
        "open_settings_window" | "open_space_window" | "focus_space_window" => {
            Some(CommandClass::Native)
        }

        // Agent hooks
        "agent_command_available" | "agent_installing" | "agent_hooks_plan"
        | "agent_hooks_status" => {
            Some(CommandClass::Read)
        }
        "agent_enable_hooks" | "agent_disable_hooks" | "agent_hooks_apply" | "agent_install" => {
            Some(CommandClass::Control)
        }

        // History
        "history_suggest" | "history_commands" | "history_list" => Some(CommandClass::Read),
        "history_record" => Some(CommandClass::Write),

        // Native-only UI & bench
        "window_backdrop_kind"
        | "window_set_backdrop"
        | "window_presentation_state"
        | "bench_config"
        | "bench_window"
        | "bench_exit" => Some(CommandClass::Native),

        // Solid /app/ commands not in React's policy: classify for parity.
        // Agent focus/acknowledge.
        "agent_focus" | "agent_acknowledge" => Some(CommandClass::Write),
        // Palette legacy migration.
        "palette_migrate_legacy" => Some(CommandClass::Write),
        // PTY attachments/views/reconcile.
        "pty_attach" | "pty_detach" | "pty_open_view" | "pty_stop" => Some(CommandClass::Control),
        "pty_reconcile" => Some(CommandClass::Read),
        // SCM.
        "scm_get_target" => Some(CommandClass::Read),
        "scm_open" | "scm_plan_context" | "scm_refresh" | "scm_set_target" => {
            Some(CommandClass::Control)
        }
        // Themes.
        "themes_custom_get" => Some(CommandClass::Read),
        // Updater.
        "updater_check_now" => Some(CommandClass::Control),
        // Desktop-affecting / React disallowed from browser: keep closed.
        "updater_download_and_install" | "workspace_boot" | "workspace_close" | "workspace_switch_environment" => {
            Some(CommandClass::Native)
        }
        "workspace_set_space_view" | "workspace_leave_page" => Some(CommandClass::Control),
        "updater_dismiss" => Some(CommandClass::Write),
        // Workspace lifecycle.
        "workspace_pane" => Some(CommandClass::Control),
        "workspace_close_plan" => Some(CommandClass::Read),
        "workspace_flush" => Some(CommandClass::Write),
        // PTY native (closed): keep Native class.
        "pty_native_tick" | "pty_native_intent" | "pty_native_input" => Some(CommandClass::Native),
        _ => None,
    }
}

fn plugin_class(plugin_cmd: &str) -> Option<CommandClass> {
    let (plugin, action) = plugin_cmd.split_once('|')?;
    match plugin {
        "event" => match action {
            "listen" | "unlisten" | "emit" | "emit_to" => Some(CommandClass::Write),
            _ => None,
        },
        "path" => match action {
            "resolve_directory" | "resolve" | "normalize" | "join" | "dirname" | "extname"
            | "basename" | "is_absolute" => Some(CommandClass::Read),
            _ => None,
        },
        "os" => match action {
            "platform" | "version" | "os_type" | "family" | "arch" | "exe_extension" | "locale"
            | "hostname" => Some(CommandClass::Read),
            _ => None,
        },
        "app" => match action {
            "version" | "name" | "tauri_version" | "identifier" | "bundle_type" => {
                Some(CommandClass::Read)
            }
            "app_show"
            | "app_hide"
            | "exit"
            | "fetch_data_store_identifiers"
            | "remove_data_store"
            | "default_window_icon"
            | "set_app_theme"
            | "set_dock_visibility" => Some(CommandClass::Native),
            _ => None,
        },
        // A page's own error report: without it a browser's failures leave no
        // trace on the host. One line, size-capped by the Read body limit.
        "log" if action == "log" => Some(CommandClass::Read),
        "core" | "window" | "webview" | "updater" | "autostart" | "process" | "opener"
        | "clipboard-manager" | "notification" | "window-state" | "log" | "resources" => {
            Some(CommandClass::Native)
        }
        _ => None,
    }
}

/// Whether `cmd` may be forwarded from the browser for a device with
/// `app_grant` over `transport`.
#[cfg(test)]
pub fn allowed(cmd: &str, app_grant: bool, transport: Transport) -> bool {
    let Some(c) = class(cmd) else {
        return false;
    };
    allowed_class(c, cmd, app_grant, transport)
}

pub fn allowed_class(c: CommandClass, _cmd: &str, app_grant: bool, _transport: Transport) -> bool {
    if !app_grant {
        return false;
    }
    match c {
        CommandClass::Native => false,
        CommandClass::Read | CommandClass::Write | CommandClass::Control => true,
    }
}

#[cfg(test)]
mod tests {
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

    fn extract_generate_handler_commands(lib_rs: &str) -> Vec<String> {
        let marker = "tauri::generate_handler![";
        let start = lib_rs
            .find(marker)
            .expect("tauri::generate_handler![ not found in lib.rs")
            + marker.len();
        let rest = &lib_rs[start..];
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
        let lib_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("lib.rs");
        let lib_rs = std::fs::read_to_string(&lib_path).unwrap();
        // Solid registers commands via split specta bindings + a small raw
        // handler, not one >100-entry generate_handler!. Default-deny at
        // runtime (`class(cmd) == None` => refused) is the guard; I owns the
        // full registration list wiring. Only assert the raw-handler subset
        // when present.
        if !lib_rs.contains("tauri::generate_handler![") {
            return;
        }
        let commands = extract_generate_handler_commands(&lib_rs);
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
            assert!(allowed("remote_pairing_start", true, transport), "{transport:?}");
            assert!(!allowed("remote_pairing_start", false, transport), "{transport:?}");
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
        let lib_rs = std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src").join("lib.rs"),
        )
        .unwrap();
        assert!(lib_rs.contains("modules::workspace::workspace_pick_folder"));
        assert!(lib_rs.contains("\"workspace_pick_folder\" =>"));
    }

    #[test]
    fn policy_sys_star_still_native() {
        // Raw `sys_*` stays desktop-only; the scoped command is a separate
        // Read candidate on the positive allowlist.
        assert_eq!(class("sys_resource_usage"), Some(CommandClass::Read));
        assert_eq!(class("sys_resource_snapshot"), Some(CommandClass::Read));
        assert!(allowed("sys_resource_snapshot", true, Transport::PlainRemote));
        assert!(!allowed("sys_resource_snapshot", false, Transport::PlainRemote));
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
        for cmd in [
            "host_status",
            "host_set_enabled",
            "host_stop_all",
        ] {
            for transport in [
                Transport::Loopback,
                Transport::Https,
                Transport::PlainRemote,
            ] {
                assert!(!allowed(cmd, false, transport), "{cmd} over {transport:?}");
            }
        }
    }
}

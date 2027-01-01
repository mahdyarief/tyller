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
        | "pty_close" | "pty_close_all" => Some(CommandClass::Control),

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
        "fs_write_file"
        | "fs_create_file"
        | "fs_create_dir"
        | "fs_rename"
        | "fs_move"
        | "fs_delete"
        | "fs_delete_batch"
        | "fs_upload_file"
        | "fs_copy"
        | "fs_extract_zip"
        | "explorer_extract_zip" => Some(CommandClass::Control),
        // Desktop export saves (table PNG beside a document). A browser
        // downloads with its own `<a download>` and never needs this.
        "fs_save_export" => Some(CommandClass::Native),
        "pty_save_image" | "pty_paste_image" | "fs_clipboard_paths" => Some(CommandClass::Native),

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
        | "task_worktree_inventory"
        | "task_worktree_view"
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
        | "task_worktree_action"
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
        "state_stream_open"
        | "state_subscribe"
        | "state_unsubscribe"
        | "state_poll"
        | "explorer_open"
        | "explorer_set_expanded"
        | "explorer_refresh"
        | "explorer_set_preferences"
        | "fs_read_file_scoped"
        | "sys_resource_snapshot"
        | "scm_open_scoped"
        | "git_diff_scoped"
        | "fs_list_dirs_scoped"
        | "workspace_path_open" => Some(CommandClass::Read),
        "workspace_command"
        | "orchestration_workers"
        | "coordinator_chat"
        | "coordinator_add_image"
        | "agent_usage_snapshot"
        | "control_page_turn" => Some(CommandClass::Control),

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
        "mcp_config_diagnostics" => Some(CommandClass::Read),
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
        "agent_command_available"
        | "agent_launch_preview"
        | "agent_installing"
        | "agent_version"
        | "agent_hooks_plan"
        | "agent_hooks_status" => Some(CommandClass::Read),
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
        "updater_download_and_install"
        | "workspace_boot"
        | "workspace_close"
        | "workspace_switch_environment" => Some(CommandClass::Native),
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
mod tests;

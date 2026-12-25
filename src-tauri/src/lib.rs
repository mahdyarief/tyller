pub mod modules;

#[cfg(target_os = "macos")]
use modules::app_menu;
use modules::{
    agent, control, fs, git, history, live_server, lsp, pty, remote, shell,
    sysmon, vibrancy, web_remote, workspace,
};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
#[cfg(target_os = "macos")]
use tauri::{PhysicalPosition, WindowEvent};
use tauri_plugin_window_state::StateFlags;
use tyller_state::settings_store::SettingsStore;

#[derive(Default)]
struct LaunchInbox {
    pending: LaunchTarget,
    owner: LaunchOwner,
}

#[derive(Default, PartialEq, Eq)]
enum LaunchOwner {
    #[default]
    Pending,
    Legacy,
    Native,
}

impl LaunchInbox {
    #[cfg(target_os = "macos")]
    fn opened(&mut self, target: &LaunchTarget) {
        self.pending.dir.clone_from(&target.dir);
        if self.owner == LaunchOwner::Legacy {
            self.pending.files.clone_from(&target.files);
        } else {
            self.pending.files.extend_from_slice(&target.files);
        }
    }
}

#[tauri::command]
#[specta::specta]
fn get_launch_dir(state: State<'_, Mutex<LaunchInbox>>) -> Option<String> {
    let mut inbox = state.lock().unwrap();
    if inbox.owner == LaunchOwner::Native {
        return None;
    }
    inbox.owner = LaunchOwner::Legacy;
    inbox.pending.dir.take()
}

#[tauri::command]
#[specta::specta]
fn get_launch_files(state: State<'_, Mutex<LaunchInbox>>) -> Vec<String> {
    let mut inbox = state.lock().unwrap();
    if inbox.owner == LaunchOwner::Native {
        return Vec::new();
    }
    inbox.owner = LaunchOwner::Legacy;
    std::mem::take(&mut inbox.pending.files)
}

enum LaunchEntry {
    Dir(PathBuf),
    File(PathBuf),
}

#[derive(Default, Debug, PartialEq)]
struct LaunchTarget {
    dir: Option<String>,
    files: Vec<String>,
}

/// First dir arg (else the first file's parent) becomes the workspace; every
/// file arg is opened. Kept free of fs/env access so it stays unit-testable.
fn resolve_launch_target(entries: Vec<LaunchEntry>) -> LaunchTarget {
    let mut dir = None;
    let mut files = Vec::new();
    for entry in entries {
        let (LaunchEntry::Dir(path) | LaunchEntry::File(path)) = &entry;
        if path.to_str().is_none() {
            continue;
        }
        match entry {
            LaunchEntry::Dir(path) => {
                if dir.is_none() {
                    dir = Some(fs::to_canon(&path));
                }
            }
            LaunchEntry::File(path) => {
                if dir.is_none() {
                    dir = path.parent().map(fs::to_canon);
                }
                files.push(fs::to_canon(&path));
            }
        }
    }
    LaunchTarget { dir, files }
}

fn parse_launch_target() -> LaunchTarget {
    resolve_launch_target(launch_entries(std::env::args_os().skip(1)))
}

fn launch_entries(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<LaunchEntry> {
    args.filter(|arg| !arg.as_encoded_bytes().starts_with(b"-"))
        .filter_map(|arg| std::fs::canonicalize(arg).ok())
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            Some(if meta.is_dir() {
                LaunchEntry::Dir(path)
            } else {
                LaunchEntry::File(path)
            })
        })
        .collect()
}

#[tauri::command]
#[specta::specta]
async fn open_settings_window(app: tauri::AppHandle, tab: Option<String>) -> Result<(), String> {
    let url_path = match tab.as_deref() {
        Some(t) if !t.is_empty() => format!("settings.html?tab={}", t),
        _ => "settings.html".to_string(),
    };

    if let Some(window) = app.get_webview_window("settings") {
        #[cfg(windows)]
        if window.is_minimized().map_err(|e| e.to_string())? {
            window.unminimize().map_err(|e| e.to_string())?;
        }
        #[cfg(windows)]
        let _ = modules::settings::window::fit_to_work_area(&window);
        window.show().map_err(|e| e.to_string())?;
        window.set_focus().map_err(|e| e.to_string())?;
        if let Some(t) = tab.as_deref().filter(|s| !s.is_empty()) {
            // emit() serializes via JSON — no string-escape footgun, unlike
            // eval() with format!(). Frontend listens via Tauri event API.
            let _ = window.emit("tyller:settings-tab", t);
        }
        return Ok(());
    }

    let minimum = modules::settings::MIN_WINDOW_SIZE;
    let builder = WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App(url_path.into()))
        .title("Settings")
        .inner_size(900.0, 700.0)
        .min_inner_size(minimum.width, minimum.height)
        .resizable(true)
        .visible(false);

    // The owner keeps Settings above Tyller at the normal window level.
    let builder = if let Some(main) = app.get_webview_window("main") {
        builder.parent(&main).map_err(|e| e.to_string())?
    } else {
        builder
    };

    #[cfg(windows)]
    let builder = builder.prevent_overflow();

    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);

    // On Linux/Windows we render our own titlebar, so drop native chrome
    // and make the window transparent.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let builder = builder.decorations(false).transparent(true);

    let window = builder.build().map_err(|e| e.to_string())?;

    #[cfg(windows)]
    let _ = modules::settings::window::fit_to_work_area(&window);

    // Some Linux compositors (GNOME/Mutter with CSD-by-default) ignore the
    // builder-time decorations flag — re-assert it after realize.
    #[cfg(target_os = "linux")]
    {
        let _ = window.set_decorations(false);
    }

    #[cfg(target_os = "macos")]
    if let Some(main) = app.get_webview_window("main") {
        if let (Ok(main_pos), Ok(main_size), Ok(settings_size)) = (
            main.outer_position(),
            main.outer_size(),
            window.outer_size(),
        ) {
            let x = main_pos.x
                + ((main_size.width as i32).saturating_sub(settings_size.width as i32)) / 2;
            let y = main_pos.y
                + ((main_size.height as i32).saturating_sub(settings_size.height as i32)) / 2;
            let _ = window.set_position(PhysicalPosition::new(x, y));
        } else {
            let _ = window.center();
        }
    }

    Ok(())
}


const SPACE_WINDOW_PREFIX: &str = "space-";

fn space_window_label(space_id: &str) -> String {
    format!("{SPACE_WINDOW_PREFIX}{space_id}")
}

fn space_id_from_label(label: &str) -> Option<String> {
    label.strip_prefix(SPACE_WINDOW_PREFIX).filter(|id| !id.is_empty()).map(str::to_string)
}

fn can_open_space_window(label: &str) -> bool {
    label == "main"
}

#[tauri::command]
#[specta::specta]
async fn focus_space_window(app: tauri::AppHandle, space_id: String) -> Result<(), String> {
    let label = space_window_label(&space_id);
    let window = app
        .get_webview_window(&label)
        .ok_or_else(|| "space window is not open".to_string())?;
    window.set_focus().map_err(|error| error.to_string())
}

/// Opens (or focuses) the window dedicated to one space. Idempotent so a
/// double click can't spawn two windows for the same space.
#[tauri::command]
#[specta::specta]
async fn open_space_window(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    space_id: String,
) -> Result<(), String> {
    if !can_open_space_window(window.label()) {
        return Err("space windows can only be opened from the main window".into());
    }
    let label = space_window_label(&space_id);

    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }

    let url = format!("index.html?windowKind=space&spaceId={space_id}");
    let builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(url.into()))
        .title("Tyller")
        .inner_size(1100.0, 760.0)
        .min_inner_size(720.0, 480.0)
        .resizable(true)
        // The frontend shows the window after the first paint, matching main.
        .visible(false);

    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let builder = builder.decorations(false).transparent(true);

    let window = builder.build().map_err(|e| {
        // The caller may still be rendering the pre-transfer stamp. Release
        // only this label here so a failed build cannot strand the space.
        app.state::<modules::workspace_state::WorkspaceService>().reset_space_views_of(&app, &label);
        e.to_string()
    })?;

    #[cfg(target_os = "linux")]
    {
        let _ = window.set_decorations(false);
    }

    // The page shows itself after its first paint. If its boot stalls (seen on
    // Windows: the space was marked open and no window appeared), show it
    // anyway, so the user gets the window and any error screen, not nothing.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        if !window.is_visible().unwrap_or(true) {
            log::warn!("space window {} did not show itself; showing it", window.label());
            let _ = window.show();
            let _ = window.set_focus();
        }
    });

    Ok(())
}

fn command_bindings() -> tauri_specta::Builder<tauri::Wry> {
    let builder = tauri_specta::Builder::new()
        .typ::<tyller_state::settings_store::SettingsSnapshot<'static>>();
    let tauri_specta::Commands(handle, collect) = tauri_specta::collect_commands![
        pty::pty_open,
        pty::pty_native_tick,
        pty::pty_native_intent,
        pty::pty_native_input,
        pty::pty_stream_open,
        modules::settings::settings_update::<tauri::Wry>,
        modules::mcp_config::mcp_config_read,
        modules::mcp_config::mcp_config_save,
        modules::settings::settings_reset,
        modules::settings::settings_set_lsp_activation,
        modules::settings::themes_custom_save,
        modules::settings::themes_custom_get,
        modules::settings::themes_custom_delete,
        modules::workspace_state::workspace_boot,
        modules::workspace_state::workspace_command,
        modules::workspace_state::workspace_switch_environment,
        modules::workspace_state::workspace_set_space_view,
        modules::workspace_state::workspace_pane,
        modules::workspace_state::workspace_close_plan,
        modules::workspace_state::workspace_close,
        modules::workspace_state::workspace_flush,
        modules::agent_state::agent_focus,
        modules::agent_state::agent_acknowledge,
        modules::agent_sessions::commands::agent_sessions_list,
        modules::agent_sessions::commands::agent_sessions_search,
        modules::agent_sessions::commands::agent_session_continue,
        modules::explorer::explorer_open,
        modules::explorer::explorer_set_expanded,
        modules::explorer::explorer_refresh,
        modules::explorer::explorer_set_preferences,
        modules::explorer::explorer_create,
        modules::explorer::explorer_rename,
        modules::explorer::explorer_plan_move,
        modules::explorer::explorer_relative_path,
        modules::explorer::explorer_move,
        modules::explorer::explorer_delete,
        modules::explorer::explorer_copy,
        modules::explorer::explorer_clipboard_set,
        modules::explorer::explorer_paste,
        modules::explorer::extract::explorer_extract_zip,
        modules::scm::scm_open,
        modules::scm::scm_plan_context,
        modules::scm::scm_refresh,
        modules::scm::scm_get_target,
        modules::scm::scm_set_target,
        modules::palette::palette_query,
        modules::palette::palette_record_use,
        modules::palette::palette_record_recent_file,
        modules::palette::palette_migrate_legacy,
        modules::updater::updater_check_now,
        modules::updater::updater_download_and_install,
        modules::updater::updater_dismiss,
        modules::state_stream::state_subscribe,
        modules::state_stream::state_unsubscribe,
        pty::pty_set_presentation,
        pty::pty_set_colors,
        pty::pty_diagnostics,
        pty::pty_resize,
        pty::pty_attach,
        pty::pty_detach,
        pty::pty_stop,
        pty::pty_open_view,
        pty::pty_reconcile,
        pty::pty_has_foreground_process,
        pty::pty_has_foreground_job,
        pty::pty_shell_name,
        pty::pty_session_shell,
        pty::paste_image::pty_paste_image,
        modules::agent_command::agent_command_available,
        modules::agent_install::agent_install,
        modules::agent_install::agent_installing,
        pty::pty_list_shells,
        pty::hosted_client::host_status,
        pty::hosted_client::host_set_enabled,
        pty::hosted_client::host_stop_all,
        pty::hosted_client::host_detached,
        pty::hosted_client::host_stop_detached,
        pty::hosted_client::host_stop_all_detached,
        pty::hosted_client::host_reattach_detached,
        remote::commands::remote_connect,
        remote::commands::remote_disconnect,
        remote::commands::remote_state,
        remote::commands::remote_log,
        remote::commands::remote_shells,
        remote::commands::remote_ssh_hosts,
        remote::commands::remote_home,
        remote::commands::remote_browse_dirs,
        live_server::live_server_list,
        live_server::live_server_stop,
        live_server::live_server_start,
        sysmon::sys_folder_size,
        sysmon::sys_resource_usage,
        web_remote::remote_access_start,
        web_remote::remote_access_stop,
        web_remote::remote_access_status,
        web_remote::remote_pairing_start,
        web_remote::remote_devices_list,
        web_remote::remote_device_update,
        web_remote::remote_device_revoke,
        fs::tree::list_subdirs,
        fs::tree::fs_read_dir,
        fs::file::fs_read_file,
        fs::file::fs_read_binary,
        fs::file::fs_read_head,
        fs::preview::fs_publish_html,
        fs::preview::fs_drop_html,
        fs::assets::asset_grant,
        fs::assets::asset_revoke,
        fs::project_memory::fs_read_project_memory,
        fs::file::fs_write_file,
        fs::file::fs_stat,
        fs::file::fs_canonicalize,
        fs::mutate::fs_create_file,
        fs::mutate::fs_create_dir,
        fs::mutate::fs_rename,
        fs::mutate::fs_move,
        fs::mutate::fs_delete,
        fs::mutate::fs_delete_batch,
        fs::mutate::fs_save_export,
        fs::mutate::fs_upload_file,
        fs::copy::fs_copy,
        fs::clipboard::fs_clipboard_paths,
        fs::watch::fs_watch_add,
        fs::watch::fs_watch_remove,
        lsp::lsp_detect,
        lsp::lsp_host_pid,
        lsp::lsp_resolve_root,
        lsp::lsp_send,
        lsp::lsp_kill,
        fs::search::fs_search,
        fs::search::fs_warm_index,
        fs::search::fs_list_files,
        fs::grep::fs_grep,
        fs::grep::fs_grep_interactive,
        fs::grep::fs_glob,
        git::commands::git_resolve_repo,
        git::commands::git_panel_snapshot,
        git::commands::git_status,
        git::commands::git_diff,
        git::commands::git_diff_content,
        git::commands::git_stage,
        git::commands::git_unstage,
        git::commands::git_discard,
        git::commands::git_commit,
        git::commands::git_fetch,
        git::commands::git_pull_ff_only,
        git::commands::git_push,
        git::commands::git_history_page,
        git::commands::git_history_remote_web,
        git::commands::git_log,
        git::commands::git_show_commit,
        git::commands::git_commit_files,
        git::commands::git_commit_file_diff,
        git::commands::git_remote_url,
        git::commands::git_list_branches,
        git::commands::git_checkout_branch,
        git::commands_review::git_merge_base,
        git::commands_review::git_diff_summary,
        git::commands_review::git_diff_file,
        git::commands_review::git_apply_hunks,
        git::commands_review::git_worktree_list,
        git::commands_review::git_worktree_add,
        git::commands_tasks::task_project_config,
        git::commands_tasks::task_worktree_list,
        git::commands_tasks::task_worktree_create,
        git::commands_tasks::task_worktree_prepare_archive,
        git::commands_tasks::task_worktree_archive,
        git::commands_tasks::task_worktree_restore,
        git::commands_tasks::task_worktree_disk_usage,
        git::commands_review::git_worktree_remove,
        git::commands_review::git_worktree_prune,
        git::commands_review::git_checkpoint_create,
        git::commands_review::git_checkpoint_list,
        git::commands_review::git_checkpoint_restore,
        git::commands_review::git_checkpoint_prune,
        git::commands_review::git_branch_create,
        modules::turns::commands::review_page,
        modules::turns::commands::review_follow,
        modules::turns::commands::review_files,
        modules::turns::commands::review_mark_reviewed,
        modules::turns::commands::review_undo,
        modules::turns::commands::review_restore_preview,
        modules::turns::commands::review_restore,
        git::commands_review::git_branch_rename,
        git::commands_review::git_upstream_info,
        git::commands_review::git_watch,
        git::commands_review::git_unwatch,
        modules::github::commands::github_repository,
        modules::github::commands::github_item,
        modules::github::commands::github_files,
        modules::github::commands::github_mine,
        modules::github::commands::github_search,
        modules::github::commands::github_merge,
        shell::shell_run_command,
        shell::shell_session_open,
        shell::shell_session_run,
        shell::shell_session_close,
        shell::shell_bg_spawn,
        shell::shell_bg_logs,
        shell::shell_bg_kill,
        shell::shell_bg_list,
        workspace::wsl_list_distros,
        workspace::wsl_default_distro,
        workspace::ipc::wsl_home,
        workspace::workspace_authorize,
        workspace::workspace_current_dir,
        control::control_frontend_ready,
        control::control_respond,
        modules::agent_events::agent_decisions_ready,
        modules::agent_events::agent_decision_respond,
        get_launch_dir,
        get_launch_files,
        open_settings_window,
        open_space_window,
        focus_space_window,
        agent::agent_enable_hooks,
        agent::agent_disable_hooks,
        agent::agent_hooks_plan,
        agent::agent_hooks_apply,
        agent::agent_hooks_status,
        history::history_suggest,
        history::history_commands,
        history::history_record,
        history::history_list,
        vibrancy::window_backdrop_kind,
        vibrancy::window_set_backdrop,
        modules::window_presentation::window_presentation_state,
    ];
    builder
        .commands(tauri_specta::Commands(
            std::sync::Arc::new(move |invoke| match invoke.message.command() {
                "state_stream_open" => modules::state_stream::invoke_open(invoke),
                _ => handle(invoke),
            }),
            std::sync::Arc::new(move |types| {
                let mut commands = collect(types);
                commands
                    .functions
                    .extend(specta::function::collect_functions![
                        modules::state_stream::state_stream_open
                    ](types));
                commands
            }),
        ))
        .typ::<tyller_state::workspace::WorkspaceView>()
        .typ::<tyller_state::workspace::SpaceView<'static>>()
        .typ::<tyller_state::agents::AgentEntity>()
        .typ::<tyller_state::agents::AgentsSummary>()
        .typ::<tyller_state::agents::policy::NotificationEffect>()
        .typ::<tyller_state::explorer::Node>()
        .typ::<tyller_state::explorer::Meta>()
        .typ::<tyller_state::scm::ScmSummary>()
        .typ::<tyller_state::scm::ScmFile>()
        .typ::<tyller_state::updater::UpdaterSnapshot>()
}

fn editor_bindings() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::new().commands(tauri_specta::collect_commands![
        fs::file::fs_read_editor_file,
        fs::file::fs_save_editor_file,
        fs::file::fs_save_file_as,
        lsp::lsp_probe,
    ])
}

#[cfg(feature = "bench")]
fn bench_bindings() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::new().commands(tauri_specta::collect_commands![
        modules::bench::bench_config,
        modules::bench::bench_window,
        modules::bench::bench_exit,
    ])
}

#[cfg(test)]
#[path = "tests/bindings.rs"]
mod bindings_tests;

fn app_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some(std::ffi::OsStr::new("__terax_notify")) {
            if let (Some(agent), Some(event)) = (args.next(), args.next()) {
                if let (Some(agent), Some(event)) = (agent.to_str(), event.to_str()) {
                    agent::emit_conout_marker(agent, event);
                }
            }
            use std::io::Write;
            let mut out = std::io::stdout();
            let _ = out.write_all(b"{}");
            let _ = out.flush();
            std::process::exit(0);
        }
    }

    let cli_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if tyller_cli::cli_call(&cli_args) {
        std::process::exit(i32::from(tyller_cli::cli_code(cli_args)));
    }

    modules::runtime::install();
    let serve_opts = tyller_cli::serve::parse_serve_args(std::env::args_os().skip(1)).ok().flatten();
    let serve_port = serve_opts.as_ref().map(|o| o.port).unwrap_or(modules::web_remote::DEFAULT_PORT);
    let serve_https = serve_opts.as_ref().map(|o| o.https).unwrap_or(false);
    let serve_public_host = serve_opts.as_ref().and_then(|o| o.public_host.clone());
    if serve_opts.is_some() { modules::web_remote::set_headless(true); }

    let launch = parse_launch_target();
    let cli_dir = launch.dir.clone();
    workspace::init_launch_cwd(cli_dir.as_deref());
    let control_state = control::ControlState::default();
    let control_for_setup = control_state.clone();

    let editor_handler = editor_bindings().invoke_handler();
    let invoke_handler = command_bindings().invoke_handler();
    #[cfg(feature = "bench")]
    let bench_handler = bench_bindings().invoke_handler();
    // Keep raw IPC bodies, headers, responses and channels on their existing handlers.
    let raw_handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        pty::pty_write,
        lsp::lsp_spawn,
        modules::web_remote::remote_devices_inventory,
        modules::web_remote::remote_device_set_spaces,
        modules::web_remote::remote_device_set_orchestration,
        modules::workspace_state::orchestration_settings_snapshot,
        modules::workspace_state::worker_host::orchestration_workers,
        modules::workspace_state::usage::agent_usage_snapshot,
        modules::workspace::workspace_pick_folder,
        fs::file::fs_read_bytes,
        web_remote::app::audit::remote_audit_log,
        web_remote::app::proxy::remote_report_ports,
        web_remote::app::sessions::remote_relay_push,
        web_remote::app::download::fs_download_grant,
    ];

    let serve_opts_for_setup = serve_opts.clone();
    let serve_port_for_setup = serve_port;
    let serve_https_for_setup = serve_https;
    let serve_public_host_for_setup = serve_public_host;
    let serve_bind_for_setup = serve_opts.as_ref().map_or(modules::web_remote::RemoteBind::Loopback, |o| {
        match o.bind {
            tyller_cli::serve::ServeBind::Tailscale => modules::web_remote::RemoteBind::Tailscale,
            tyller_cli::serve::ServeBind::Loopback => modules::web_remote::RemoteBind::Loopback,
        }
    });
    let context = app_context();
    modules::import_old::at_start(&context.config().identifier);
    // Off the start path: it reads and may rewrite the agents' own config files.
    let _ = std::thread::Builder::new().name("agent-hook-names".into()).spawn(agent::move_to_new_name);
    let builder = tauri::Builder::default();
    #[cfg(feature = "native-vt")]
    let builder = builder.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new("terminal-clipboard")
            .on_event(|_, event| {
                if matches!(event, tauri::RunEvent::Exit) {
                    pty::stop_clipboard_writes();
                }
            })
            .build(),
    );
    // The terminal clipboard guard runs before this plugin drops its handle.
    let builder = builder.plugin(tauri_plugin_clipboard_manager::init());
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(app_menu::build)
        .on_menu_event(app_menu::handle_event);
    builder
        .plugin(tauri_plugin_process::init())
        // Skip restoring VISIBLE — frontend calls window.show() after first
        // paint so the user never sees a transparent window-shadow flash on
        // Windows/Linux.
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::all() & !StateFlags::VISIBLE)
                .build(),
        )
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(tauri_plugin_log::log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        // One async scheme multiplexes every terminal's output; see pty/hub.rs.
        .register_asynchronous_uri_scheme_protocol("tyller-pty", pty::stream_protocol)
        .register_asynchronous_uri_scheme_protocol("tyller-state", modules::state_stream::protocol)
        .register_asynchronous_uri_scheme_protocol("asset", fs::assets::serve)
        .register_asynchronous_uri_scheme_protocol("tyller-doc", fs::preview::serve)
        .on_page_load(|webview, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                if let Some(state) = webview.try_state::<modules::state_stream::StateStream>() {
                    state.page_started(webview.label(), webview.app_handle());
                    modules::agent_state::reset_focus(webview.app_handle(), webview.label());
                }
                if let Some(grants) = webview.try_state::<fs::assets::AssetGrants>() {
                    grants.revoke_owner(webview.label());
                }
                if let Some(state) = webview.try_state::<lsp::LspState>() {
                    state.close_window(webview.label());
                }
                if let Some(state) = webview.try_state::<pty::PtyState>() {
                    state.reset_webview(webview.label());
                }
                webview
                    .state::<modules::palette::PaletteState>()
                    .close(webview.label());
                // The reloaded page has no decision UI until it announces one.
                if let Some(state) = webview.try_state::<control::ControlState>() {
                    state
                        .hooks()
                        .broker
                        .set_window_ready(webview.label(), false);
                }
            }
        })
        .setup(move |_app| {
            #[cfg(feature = "bench")]
            modules::bench::guard(_app.handle())?;
            let publish = _app
                .state::<modules::state_stream::StateStream>()
                .publisher();
            let publish = modules::agent_command::follow_settings(publish);
            let settings = SettingsStore::load(&_app.path().app_data_dir()?, publish)?;
            // A debug build starts from a fresh profile in every browser check, and the
            // dialog would cover the page. TYLLER_WELCOME=1 shows it there too.
            if cfg!(debug_assertions) && std::env::var_os("TYLLER_WELCOME").is_none() {
                let seen = serde_json::json!({"welcomeSeen": true});
                let _ = settings.update(seen.as_object().cloned().unwrap_or_default());
            }
            _app.manage(settings);
            let app_h = _app.handle().clone();
            std::thread::spawn(move || modules::agent_command::find_freebuff_auth(&app_h));
            #[cfg(target_os = "macos")]
            modules::window_presentation::macos::install(_app.handle());
            // One install of the remote command/registry surface (its
            // device store rides the web-remote device store via
            // remote_access::attach below). CLI/listener errors surface
            // through the registry state/log, never a downgrade.
            modules::remote::commands::install(_app.handle(), (*_app.state::<control::ControlState>()).clone());
            // Isolated device store: paired devices persist under the app
            // data dir (XDG-isolated in QA), loaded before any listener.
            {
                let devices_path = _app.path().app_data_dir().ok().map(|dir| dir.join("remote-devices.json"));
                _app.state::<modules::web_remote::WebRemoteState>().attach_device_store(devices_path);
            }
            modules::remote_access::attach(_app.handle());
            // Wire verified hosted endpoint (if configured) so reconcile
            // reattaches via hosted::reattach_verified; fail-closed else.
            _app.state::<pty::PtyState>().discover_hosted_endpoints();
            // Shells open in the terminal host (found or started on first use).
            pty::hosted_client::remember(_app.handle());
            // Apply the persisted preference before any shell opens, so a
            // disabled setting never starts the host.
            let terminal_host = _app
                .state::<SettingsStore>()
                .read_settings(|s| s.terminal_host);
            pty::hosted_client::apply_setting(terminal_host);
            if serve_opts_for_setup.is_some() {
                let app_h = _app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = app_h.state::<modules::web_remote::WebRemoteState>();
                    // HTTPS on Tailscale claims or adopts the `tailscale serve`
                    // 443 proxy (read-only where pre-existing) and turns on
                    // Secure cookies. Never downgrade to plain HTTP on failure:
                    // --no-https is the only explicit no-TLS choice.
                    let started = modules::web_remote::start_listener(&app_h, &state, serve_bind_for_setup, serve_port_for_setup, false, serve_https_for_setup, serve_public_host_for_setup).await;
                    if let Err(error) = &started {
                        log::warn!("remote serve: {error}");
                    }
                });
            }
            modules::updater::initialize(_app.handle());
            modules::agent_state::initialize(&_app.state::<modules::state_stream::StateStream>());
            if let Err(error) = control::start(_app.handle().clone(), control_for_setup.clone()) {
                log::warn!("could not start Tyller control server: {error}");
            }
            #[cfg(target_os = "macos")]
            if let Some(main) = _app.get_webview_window("main") {
                let handle = _app.handle().clone();
                main.on_window_event(move |event| {
                    // CloseRequested can be cancelled by the frontend guard.
                    if matches!(event, WindowEvent::Destroyed) {
                        if let Some(settings) = handle.get_webview_window("settings") {
                            let _ = settings.destroy();
                        }
                    }
                });
            }
            Ok(())
        })
        .manage(modules::updater::Updater::default())
        .manage(modules::palette::PaletteState::default())
        .manage(modules::agent_state::AgentService::default())
        .manage(modules::turns::Turns::default())
        .manage(pty::PtyState::default())
        .manage(modules::explorer::ExplorerState::default())
        .manage(modules::scm::ScmState::default())
        .manage(modules::state_stream::StateStream::default())
        .manage(modules::window_presentation::WindowPresentationState::default())
        .manage(control_state)
        .manage(shell::ShellState::default())
        .manage(fs::watch::FsWatchState::default())
        .manage(fs::assets::AssetGrants::default())
        .manage(fs::preview::HtmlPreviews::default())
        .manage(git::watch::GitWatchState::default())
        .manage(modules::remote::watch::RemoteWatches::default())
        .manage(modules::remote::git_watch::RemoteGitWatches::default())
        .manage(history::HistoryState::default())
        .manage(lsp::LspState::default())
        .manage(fs::supersede::Supersede::default())
        .manage(fs::index::FileIndexState::default())
        .manage({
            let registry = workspace::WorkspaceRegistry::default();
            workspace::bootstrap_registry(&registry);
            if let Some(ref launch_dir) = cli_dir {
                let _ = registry.authorize(launch_dir);
            }
            registry
        })
        .manage(Mutex::new(LaunchInbox {
            pending: launch,
            ..Default::default()
        }))
        .manage(modules::workspace_state::WorkspaceService::default())
        .manage(Mutex::new(modules::workspace_state::worker_host::Workers::default()))
        .manage(modules::live_server::LiveServers::default())
        .manage(modules::sysmon::SysMonState::default())
        .manage(modules::remote_access::web_remote_state())
        .invoke_handler(move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
            #[cfg(feature = "bench")]
            if matches!(
                invoke.message.command(),
                "bench_config" | "bench_window" | "bench_exit"
            ) {
                return bench_handler(invoke);
            }
            match invoke.message.command() {
                "lsp_spawn"
                | "pty_write" | "remote_devices_inventory" | "remote_device_set_spaces"
                | "remote_device_set_orchestration"
                | "orchestration_settings_snapshot"
                | "orchestration_workers"
                | "agent_usage_snapshot"
                | "remote_audit_log"
                | "remote_report_ports"
                | "remote_relay_push"
                | "fs_download_grant" => {
                    raw_handler(invoke)
                }
                "workspace_pick_folder" => {
                    raw_handler(invoke)
                }
                "fs_read_bytes" => {
                    raw_handler(invoke)
                }
                "fs_read_editor_file" | "fs_save_editor_file" | "fs_save_file_as" | "lsp_probe" => {
                    editor_handler(invoke)
                }
                _ => invoke_handler(invoke),
            }
        })
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| {
            match event {
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Focused(true),
                    ..
                } => modules::scm::window_focused(app, &label),
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Destroyed,
                    ..
                } => {
                    if space_id_from_label(&label).is_some() {
                        app.state::<modules::workspace_state::WorkspaceService>().reset_space_views_of(app, &label);
                    }
                    app.state::<modules::palette::PaletteState>().close(&label);
                    if let Some(state) = app.try_state::<modules::state_stream::StateStream>() {
                        state.close(&label, app);
                        modules::agent_state::close_window(app, &label);
                    }
                    if let Some(grants) = app.try_state::<fs::assets::AssetGrants>() {
                        grants.revoke_owner(&label);
                    }
                    if let Some(state) = app.try_state::<lsp::LspState>() {
                        state.close_window(&label);
                    }
                    if let Some(state) = app.try_state::<pty::PtyState>() {
                        state.destroy_webview(&label);
                    }
                }
                // Servers exit on stdin EOF, but destructors are not guaranteed
                // on process exit; kill explicitly.
                tauri::RunEvent::Exit => {
                    modules::workspace_state::mark_session_ending();
                    // Hosted shells outlive the app: let go, never close.
                    if let Some(state) = app.try_state::<pty::PtyState>() {
                        pty::hosted_client::detach_all(&state);
                    }
                    if let Err(e) = app
                        .state::<modules::workspace_state::WorkspaceService>()
                        .flush()
                    {
                        log::error!("Could not save workspace on exit: {e}");
                    }
                    if let Some(store) = app.try_state::<SettingsStore>() {
                        if let Err(error) = store.close() {
                            log::error!("Could not flush settings on exit: {error}");
                        }
                    }
                    #[cfg(target_os = "macos")]
                    modules::window_presentation::macos::uninstall();
                    if let Some(state) = app.try_state::<lsp::LspState>() {
                        state.kill_all();
                    }
                    if let Some(state) = app.try_state::<control::ControlState>() {
                        state.shutdown();
                    }
                }
                // macOS delivers "Open With" files here, not as argv (cold and
                // warm start, several at once). Seed the drain-once state and
                // emit; canonicalize so the /tmp -> /private/tmp symlink can't
                // defeat openFileTab's path dedupe against a CLI launch.
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Opened { urls } => {
                    let entries = urls
                        .iter()
                        .filter_map(|u| u.to_file_path().ok())
                        .filter_map(|p| std::fs::canonicalize(p).ok())
                        .filter(|p| p.is_file())
                        .map(LaunchEntry::File)
                        .collect();
                    let target = resolve_launch_target(entries);
                    if target.files.is_empty() {
                        return;
                    }
                    if let Some(dir) = &target.dir {
                        if let Some(registry) = app.try_state::<workspace::WorkspaceRegistry>() {
                            let _ = registry.authorize(dir);
                        }
                    }
                    let native_owner = {
                        let state = app.state::<Mutex<LaunchInbox>>();
                        let mut inbox = state.lock().unwrap();
                        inbox.opened(&target);
                        inbox.owner == LaunchOwner::Native
                    };
                    if native_owner {
                        let app = app.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            if let Err(e) = modules::workspace_state::open_pending(&app) {
                                log::warn!("Could not open requested files: {e}");
                            }
                        });
                    }
                    let _ = app.emit("tyller:open-file", target.files);
                }
                _ => {}
            }
        });
}

#[cfg(all(test, windows))]
#[path = "tests/settings_window.rs"]
mod settings_window_tests;

#[cfg(test)]
mod launch_target_tests {
    use super::{resolve_launch_target, LaunchEntry, LaunchTarget};
    use std::path::PathBuf;

    #[test]
    fn no_entries_resolves_to_empty() {
        assert_eq!(resolve_launch_target(vec![]), LaunchTarget::default());
    }

    #[test]
    fn dir_arg_sets_workspace_and_opens_nothing() {
        let out = resolve_launch_target(vec![LaunchEntry::Dir(PathBuf::from("/home/u/proj"))]);
        assert_eq!(out.dir.as_deref(), Some("/home/u/proj"));
        assert!(out.files.is_empty());
    }

    #[test]
    fn file_arg_opens_file_and_uses_parent_as_workspace() {
        let out = resolve_launch_target(vec![LaunchEntry::File(PathBuf::from(
            "/home/u/proj/main.rs",
        ))]);
        assert_eq!(out.dir.as_deref(), Some("/home/u/proj"));
        assert_eq!(out.files, vec!["/home/u/proj/main.rs".to_string()]);
    }

    #[test]
    fn multiple_files_all_open_and_first_parent_wins() {
        let out = resolve_launch_target(vec![
            LaunchEntry::File(PathBuf::from("/a/one.txt")),
            LaunchEntry::File(PathBuf::from("/b/two.txt")),
        ]);
        assert_eq!(out.dir.as_deref(), Some("/a"));
        assert_eq!(
            out.files,
            vec!["/a/one.txt".to_string(), "/b/two.txt".to_string()]
        );
    }

    #[test]
    fn explicit_dir_takes_precedence_over_file_parent() {
        let out = resolve_launch_target(vec![
            LaunchEntry::Dir(PathBuf::from("/workspace")),
            LaunchEntry::File(PathBuf::from("/other/x.rs")),
        ]);
        assert_eq!(out.dir.as_deref(), Some("/workspace"));
        assert_eq!(out.files, vec!["/other/x.rs".to_string()]);
    }

    #[test]
    fn only_main_can_open_space_windows() {
        assert!(super::can_open_space_window("main"));
        assert!(!super::can_open_space_window("space-abc"));
        assert!(!super::can_open_space_window("settings"));
        assert!(!super::can_open_space_window("remote-0"));
    }

    #[test]
    fn space_window_label_round_trips() {
        assert_eq!(super::space_window_label("abc"), "space-abc");
        assert_eq!(super::space_id_from_label("space-abc"), Some("abc".to_string()));
        assert_eq!(super::space_id_from_label("main"), None);
    }

    #[test]
    fn desktop_cli_verbs_run_in_process_while_an_agent_folder_still_opens() {
        let words = |values: &[&str]| values.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert!(tyller_cli::cli_call(&words(&["agent", "list"])));
        assert!(tyller_cli::cli_call(&words(&["task", "report"])));
        assert!(tyller_cli::cli_call(&words(&["hook", "codex", "turn"])));
        assert!(tyller_cli::cli_call(&words(&["mcp"])));
        assert!(!tyller_cli::cli_call(&words(&["mcp", "extra"])));
        assert!(!tyller_cli::cli_call(&words(&["agent"])));
        assert!(!tyller_cli::cli_call(&words(&["."])));
        assert!(!tyller_cli::cli_call(&words(&["file"])));

        let out = resolve_launch_target(vec![LaunchEntry::Dir(PathBuf::from("/home/u/agent"))]);
        assert_eq!(out.dir.as_deref(), Some("/home/u/agent"));
        assert!(out.files.is_empty());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn unrepresentable_paths_do_not_open_a_different_file() {
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(vec![0xff])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0xd800])
        };
        let path = PathBuf::from("workspace").join(invalid);
        let target = resolve_launch_target(vec![
            LaunchEntry::Dir(path.clone()),
            LaunchEntry::File(path),
            LaunchEntry::File(PathBuf::from("other/valid.txt")),
        ]);
        assert_eq!(target.dir.as_deref(), Some("other"));
        assert_eq!(target.files, ["other/valid.txt"]);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn non_unicode_arguments_reach_the_resolver_without_panicking() {
        use super::launch_entries;
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(OsStr::from_bytes(b"notes-\xff.txt"));
        std::fs::write(&path, b"x").expect("write file");
        let canonical = std::fs::canonicalize(&path).expect("canonical path");

        let entries = launch_entries(std::iter::once(path.into_os_string()));
        assert_eq!(entries.len(), 1);
        assert!(matches!(&entries[0], LaunchEntry::File(entry) if *entry == canonical));
        assert_eq!(resolve_launch_target(entries), LaunchTarget::default());
    }
}

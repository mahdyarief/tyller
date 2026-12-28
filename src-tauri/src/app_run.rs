use std::sync::Mutex;

use crate::modules::workspace_state::coordinator_bot;
use tauri::Manager;
#[cfg(target_os = "macos")]
use tauri::{Emitter, WindowEvent};
use tauri_plugin_window_state::StateFlags;
use tyller_state::settings_store::SettingsStore;

#[cfg(target_os = "macos")]
use crate::modules::app_menu;
use crate::modules::{
    self, agent, control, fs, git, history, lsp, pty, shell, web_remote, workspace,
};

#[cfg(feature = "bench")]
use super::bench_bindings;
use super::{
    app_context, command_bindings, editor_bindings, parse_launch_target, space_id_from_label,
    LaunchInbox,
};
#[cfg(target_os = "macos")]
use super::{resolve_launch_target, LaunchEntry, LaunchOwner};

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
    let serve_opts = tyller_cli::serve::parse_serve_args(std::env::args_os().skip(1))
        .ok()
        .flatten();
    let serve_port = serve_opts
        .as_ref()
        .map(|o| o.port)
        .unwrap_or(modules::web_remote::DEFAULT_PORT);
    let serve_https = serve_opts.as_ref().map(|o| o.https).unwrap_or(false);
    let serve_public_host = serve_opts.as_ref().and_then(|o| o.public_host.clone());
    if serve_opts.is_some() {
        modules::web_remote::set_headless(true);
    }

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
        modules::workspace_state::coordinator_bot::coordinator_add_image,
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

    let mut lifetime = crate::windowless::Lifetime::new(serve_opts.is_some());
    let serve_opts_for_setup = serve_opts.clone();
    let serve_port_for_setup = serve_port;
    let serve_https_for_setup = serve_https;
    let serve_public_host_for_setup = serve_public_host;
    let serve_bind_for_setup =
        serve_opts
            .as_ref()
            .map_or(modules::web_remote::RemoteBind::Loopback, |o| {
                match o.bind {
                    tyller_cli::serve::ServeBind::Tailscale => {
                        modules::web_remote::RemoteBind::Tailscale
                    }
                    tyller_cli::serve::ServeBind::Loopback => {
                        modules::web_remote::RemoteBind::Loopback
                    }
                }
            });
    let context = app_context();
    modules::import_old::at_start(&context.config().identifier);
    // Off the start path: it reads and may rewrite the agents' own config files.
    let _ = std::thread::Builder::new()
        .name("agent-hook-names".into())
        .spawn(agent::move_to_new_name);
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
            modules::agent_updates::schedule(_app.handle().clone());
            let app_h = _app.handle().clone();
            std::thread::spawn(move || modules::agent_command::find_freebuff_auth(&app_h));
            #[cfg(target_os = "macos")]
            modules::window_presentation::macos::install(_app.handle());
            // One install of the remote command/registry surface (its
            // device store rides the web-remote device store via
            // remote_access::attach below). CLI/listener errors surface
            // through the registry state/log, never a downgrade.
            modules::remote::commands::install(
                _app.handle(),
                (*_app.state::<control::ControlState>()).clone(),
            );
            // Isolated device store: paired devices persist under the app
            // data dir (XDG-isolated in QA), loaded before any listener.
            {
                let devices_path = _app
                    .path()
                    .app_data_dir()
                    .ok()
                    .map(|dir| dir.join("remote-devices.json"));
                _app.state::<modules::web_remote::WebRemoteState>()
                    .attach_device_store(devices_path);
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
                    let started = modules::web_remote::start_listener(
                        &app_h,
                        &state,
                        serve_bind_for_setup,
                        serve_port_for_setup,
                        false,
                        serve_https_for_setup,
                        serve_public_host_for_setup,
                    )
                    .await;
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
        .manage(coordinator_bot::lifecycle::Running::default())
        .manage(coordinator_bot::grant::Registry::new(
            coordinator_bot::lifecycle::current_turn,
        ))
        .manage(Mutex::new(
            modules::workspace_state::worker_host::Workers::default(),
        ))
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
                | "pty_write"
                | "coordinator_add_image"
                | "remote_devices_inventory"
                | "remote_device_set_spaces"
                | "remote_device_set_orchestration"
                | "orchestration_settings_snapshot"
                | "orchestration_workers"
                | "agent_usage_snapshot"
                | "remote_audit_log"
                | "remote_report_ports"
                | "remote_relay_push"
                | "fs_download_grant" => raw_handler(invoke),
                "workspace_pick_folder" => raw_handler(invoke),
                "fs_read_bytes" => raw_handler(invoke),
                "fs_read_editor_file" | "fs_save_editor_file" | "fs_save_file_as" | "lsp_probe" => {
                    editor_handler(invoke)
                }
                _ => invoke_handler(invoke),
            }
        })
        .build(context)
        .expect("error while building tauri application")
        .run(move |app, event| {
            match event {
                tauri::RunEvent::ExitRequested {
                    code: None, api, ..
                } if lifetime.prevent_implicit_exit() => {
                    api.prevent_exit();
                }
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Focused(true),
                    ..
                } => {
                    lifetime.focused(&label);
                    modules::scm::window_focused(app, &label);
                }
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Destroyed,
                    ..
                } => {
                    if space_id_from_label(&label).is_some() {
                        app.state::<modules::workspace_state::WorkspaceService>()
                            .reset_space_views_of(app, &label);
                    }
                    app.state::<modules::palette::PaletteState>().close(&label);
                    if let Some(state) = app.try_state::<modules::state_stream::StateStream>() {
                        state.close(&label, app);
                        // Main still owns the running panes and their agents.
                        if label == "main"
                            && app
                                .state::<web_remote::WebRemoteState>()
                                .pages
                                .borrow()
                                .count
                                > 0
                        {
                            modules::agent_state::reset_focus(app, &label);
                        } else {
                            modules::agent_state::close_window(app, &label);
                        }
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
                    lifetime.destroyed(app, &label);
                    lifetime.reconcile_if_windowless(app);
                }
                // Servers exit on stdin EOF, but destructors are not guaranteed
                // on process exit; kill explicitly.
                tauri::RunEvent::Exit => {
                    modules::workspace_state::mark_session_ending();
                    coordinator_bot::shutdown(app);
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

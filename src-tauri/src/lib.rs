pub mod modules;

use std::sync::Mutex;
#[cfg(target_os = "macos")]
use tauri::PhysicalPosition;
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

mod app_run;
mod bindings;
mod launch;
mod windowless;

pub use app_run::run;
#[cfg(feature = "bench")]
pub(crate) use bindings::bench_bindings;
pub(crate) use bindings::{command_bindings, editor_bindings};
#[cfg(all(test, target_os = "linux"))]
pub(crate) use launch::launch_entries;
#[cfg(test)]
pub(crate) use launch::LaunchTarget;
pub(crate) use launch::{parse_launch_target, LaunchInbox, LaunchOwner};
#[cfg(any(test, target_os = "macos"))]
pub(crate) use launch::{resolve_launch_target, LaunchEntry};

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
    label
        .strip_prefix(SPACE_WINDOW_PREFIX)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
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
        app.state::<modules::workspace_state::WorkspaceService>()
            .reset_space_views_of(&app, &label);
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
            log::warn!(
                "space window {} did not show itself; showing it",
                window.label()
            );
            let _ = window.show();
            let _ = window.set_focus();
        }
    });

    Ok(())
}

#[cfg(test)]
#[path = "tests/bindings.rs"]
mod bindings_tests;

fn app_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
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
        assert_eq!(
            super::space_id_from_label("space-abc"),
            Some("abc".to_string())
        );
        assert_eq!(super::space_id_from_label("main"), None);
    }

    #[test]
    fn desktop_cli_verbs_run_in_process_while_an_agent_folder_still_opens() {
        let words = |values: &[&str]| {
            values
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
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

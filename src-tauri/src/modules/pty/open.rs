use super::io_commands::shows_terminals;
use super::*;
use crate::modules::control::ControlState;
use crate::modules::workspace::{user_spawn_cwd_or_home, WorkspaceEnv, WorkspaceRegistry};
use tauri::Manager;

#[derive(Clone, Debug, serde::Deserialize, specta::Type)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum PtyOpenPresentation {
    Class(PresentationClass),
    Options {
        class: PresentationClass,
        native_vt: bool,
    },
}

/// Legacy callers pass the leaf alone. The workspace-aware shell also supplies its tab.
#[derive(serde::Deserialize, specta::Type)]
#[serde(untagged)]
pub enum PtyPane {
    Leaf(u32),
    InTab {
        #[serde(rename = "leafId")]
        leaf_id: u32,
        #[serde(rename = "tabId")]
        tab_id: u32,
    },
}

#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn pty_open(
    webview: tauri::Webview,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    workspace: Option<WorkspaceEnv>,
    blocks: Option<bool>,
    shell: Option<String>,
    pane_id: Option<PtyPane>,
    presentation: Option<PtyOpenPresentation>,
    colors: Option<TerminalColors>,
) -> Result<u32, String> {
    let (pane_id, tab_id) = match pane_id {
        Some(PtyPane::Leaf(leaf_id)) => (Some(leaf_id), None),
        Some(PtyPane::InTab { leaf_id, tab_id }) => (Some(leaf_id), Some(tab_id)),
        None => (None, None),
    };
    let workspace = WorkspaceEnv::from_option(workspace);
    let colors = colors.filter(|_| shows_terminals(webview.label()));
    // An SSH workspace must never produce a local child process. Remote
    // shells use only the selected live registry lease, without local credentials.
    let blocks = blocks.unwrap_or(false);
    let state = webview
        .try_state::<PtyState>()
        .ok_or("PTY state is unavailable")?;
    let control = webview
        .try_state::<ControlState>()
        .ok_or("control state is unavailable")?;
    let app = webview.app_handle().clone();
    // A Windows helper cannot execute inside WSL without explicit path and
    // network translation. Do not inject credentials for a broken command.
    let control_env = if workspace.is_wsl() || workspace.is_ssh() {
        None
    } else {
        pane_id.and_then(|pane_id| control.shell_env(pane_id))
    };
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let credential = control_env.clone();
    let pending_credential = credential.as_ref().map(|env| control.pending_shell(env));
    let control_app = app.clone();
    // A workspace process survives the window viewing it.
    let owner: Arc<str> = Arc::from(
        if tab_id.is_some() && webview.label().starts_with("space-") {
            "main"
        } else {
            webview.label()
        },
    );
    let begin = || {
        state.begin_open(id, owner.clone(), || {
            app.get_webview_window(&owner).is_some()
        })
    };
    let is_private = if let Some((tab, leaf)) = tab_id.zip(pane_id) {
        if owner.as_ref() != "main" {
            return Err("workspace terminals belong to the main window".into());
        }
        crate::modules::workspace_state::with_terminal_leaf(
            &app,
            webview.label(),
            tab,
            leaf,
            &workspace,
            |private| {
                begin()?;
                Ok(private)
            },
        )?
    } else {
        begin()?;
        false
    };
    let hub = state.hub.clone();
    let (class, native_vt) = match presentation {
        Some(PtyOpenPresentation::Options { class, native_vt }) => (class, native_vt),
        Some(PtyOpenPresentation::Class(class)) => (class, false),
        None => (PresentationClass::default(), false),
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        if let WorkspaceEnv::Ssh { host } = &workspace {
            let dir = cwd.as_deref().ok_or("SSH workspace directory required")?;
            if !app.state::<WorkspaceRegistry>().covers(&workspace, dir) {
                return Err("SSH directory outside workspace".into());
            }
            let state = app.state::<PtyState>();
            return hosted_client::open_remote(
                &state,
                id,
                host,
                hosted_client::Open {
                    app: app.clone(),
                    owner,
                    class,
                    cols,
                    rows,
                    cwd,
                    blocks,
                    shell,
                    control: None,
                    colors,
                    pane_id,
                    tab_id,
                    native_vt,
                },
            );
        }
        // Authorizing the directory canonicalizes it, which touches the disk
        // (a network volume, or wsl.exe for a WSL workspace): never on a worker.
        let cwd = user_spawn_cwd_or_home(
            &app.state::<WorkspaceRegistry>(),
            cwd.as_deref(),
            &workspace,
        );
        // Every local shell opens in the terminal host first, so it
        // survives the app (React parity); in-process is the fallback.
        // Off by default: hosted terminals are opt-in (`terminalHost`).
        // Private terminal sessions must never enter host inventory, where
        // Settings could otherwise expose them after their pane disappears.
        if workspace.is_local() && hosted_client::enabled() && !is_private {
            let state = app.state::<PtyState>();
            match hosted_client::open(
                &state,
                id,
                hosted_client::Open {
                    app: app.clone(),
                    owner: owner.clone(),
                    class,
                    cols,
                    rows,
                    cwd: cwd.clone(),
                    blocks,
                    shell: shell.clone(),
                    control: control_env.clone(),
                    colors,
                    pane_id,
                    tab_id,
                    native_vt,
                },
            ) {
                Ok(hosted) => return Ok(hosted),
                Err(error) if error.starts_with(session::NATIVE_INIT_FAILURE) => return Err(error),
                Err(error) => hosted_client::note_once(&error),
            }
        }
        session::spawn(
            id,
            app,
            owner,
            hub,
            class,
            cols,
            rows,
            cwd,
            workspace,
            blocks,
            shell,
            control_env,
            colors,
            pane_id,
            tab_id,
            native_vt,
        )
        .map(|_| id)
    })
    .await;
    state.cancel_open(id);
    let id = result
        .map_err(|e| {
            log::error!("pty_open join failed: {e}");
            e.to_string()
        })?
        .inspect_err(|error| {
            // The webview reports this expected fallback once per pane.
            if !error.starts_with(session::NATIVE_INIT_FAILURE) {
                log::error!("pty_open failed: {error}");
            }
        })?;
    state.cancel_open(id);
    if let Some(env) = credential {
        control.activate_shell(
            &env,
            id,
            &crate::modules::agent_events::TauriAgentHost(&control_app),
        );
    }
    drop(pending_credential);
    log::info!("pty opened id={id} cols={cols} rows={rows}");
    Ok(id)
}

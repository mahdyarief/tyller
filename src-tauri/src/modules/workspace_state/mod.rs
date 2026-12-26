use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

use tauri::{AppHandle, Manager, Webview};
use tyller_state::settings_store::SettingsStore;
use tyller_state::workspace::close::{CloseOutcome, ClosePlan, ClosePolicy, CloseTarget};
use tyller_state::workspace::pane::PaneAction;
use tyller_state::workspace::persistence::{self, BootOptions, WORKSPACE_STORE_NAME};
use tyller_state::workspace::{
    BootId, DurableSpaceId, HostId, LifecycleError, OpenTab, PaneKey, PaneProjection, PaneStatus,
    SessionId, SpaceMeta, Stamp, TabId, TabKind, Target, Workspace, WorkspaceCommand, WorkspaceEnv,
};

use crate::modules::pty::hosted_client::{HostedShells, HOSTED_HOST};
use crate::modules::web_remote::access::{AccessError, AccessScope};
use crate::modules::web_remote::tabs::{RemotePane, RemoteTab, RemoteTabEntry, RemoteWorkspace};
use crate::modules::{fs, pty::PtyState, state_stream::StateStream, workspace};
use crate::{LaunchInbox, LaunchOwner};

mod boot;
mod context;
mod continued;
mod hosted;
mod leaves;
mod reattach;
mod remote_tabs;
mod remote_view;
mod saving;
mod session;
mod targets;
mod transfer;

pub use boot::*;
pub(crate) use context::*;
pub(crate) use continued::*;
pub(crate) use hosted::*;
pub(crate) use leaves::*;
#[cfg(test)]
use reattach::*;
pub(crate) use remote_view::*;
pub(crate) use saving::*;
use session::*;
use targets::*;
use transfer::*;

struct Session {
    model: Workspace,
    path: PathBuf,
    pending_plans: std::collections::HashMap<String, ClosePlan>,
    generation: u64,
    saved: u64,
    deadline: Instant,
    scheduled: bool,
    /// Revision stamp, separate from `generation`/`saved` (autosave
    /// counters). Bumped once per accepted changed transaction; never on
    /// reads, no-ops, rejects, or flush.
    stamp: Stamp,
    /// Lowest stamp an open-view spawn may still base on after an
    /// orchestration toggle; None means no grace range.
    pty_base: Option<Stamp>,
}

struct Inner {
    session: Mutex<Option<Session>>,
    last_write: Mutex<Option<Vec<u8>>>,
    /// Id and root of every Space in the saved file.
    saved_spaces: Mutex<Vec<(String, String)>>,
    invalidation: watch::Sender<u64>,
}

impl Default for Inner {
    fn default() -> Self {
        let (invalidation, _rx) = watch::channel(0u64);
        Self {
            session: Mutex::new(None),
            last_write: Mutex::new(None),
            saved_spaces: Mutex::default(),
            invalidation,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct WorkspaceService(Arc<Inner>);

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

mod public_context;
pub(crate) use public_context::public_context;

fn close_policy(app: &AppHandle) -> ClosePolicy {
    app.state::<SettingsStore>()
        .read_settings(|settings| ClosePolicy {
            confirm_running_terminal: settings.confirm_close_running_terminal,
        })
}

/// Settings receives no terminal, root, environment or editor metadata.
#[tauri::command]
pub(crate) fn orchestration_settings_snapshot(
    webview: Webview,
) -> Result<serde_json::Value, String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview.app_handle().state::<WorkspaceService>().with_session(|s| {
        let spaces = s.model.spaces().iter().map(|space| {
            serde_json::json!({
                "id": space.meta.id, "name": space.meta.name,
                "mcpRoot": if space.meta.env.is_local() && !s.model.is_remote_preserved(&space.meta.id) { space.meta.root.as_deref() } else {None},
                "orchestrationManage": true,
                "orchestration": space.meta.orchestration.unwrap_or_default(),
            })
        }).collect::<Vec<_>>();
        Ok(serde_json::json!({"spaces": spaces, "stamp": s.stamp, "activeId": s.model.active_id()}))
    })
}

pub(crate) fn settings_project(webview: &Webview, root: &str) -> Result<(), String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview
        .app_handle()
        .state::<WorkspaceService>()
        .with_session(|s| {
            if s.model.spaces().iter().any(|space| {
                space.meta.env.is_local()
                    && !s.model.is_remote_preserved(&space.meta.id)
                    && space.meta.root.as_deref() == Some(root)
            }) {
                Ok(())
            } else {
                Err("Workspace no longer available".into())
            }
        })
}

fn workspace_app(webview: &Webview) -> Result<AppHandle, String> {
    if webview.label() != "main" && crate::space_id_from_label(webview.label()).is_none() {
        return Err("workspace actions require a desktop workspace window".into());
    }
    Ok(webview.app_handle().clone())
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_boot(webview: Webview) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("only main can boot the workspace".into());
    }
    let app = webview.app_handle().clone();
    fs::blocking(move || boot(&app)).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_command(
    webview: Webview,
    command: WorkspaceCommand,
    base: Stamp,
) -> Result<Option<TabId>, String> {
    let label = webview.label().to_owned();
    let orchestration = matches!(command, WorkspaceCommand::SetOrchestration { .. });
    let app = if label == "settings" && orchestration {
        webview.app_handle().clone()
    } else {
        workspace_app(&webview)?
    };
    fs::blocking(move || {
        let service = app.state::<WorkspaceService>();
        service.with_session(|s| {
            // A resize may advance the view stamp. Toggle uses its own CAS within a boot.
            if !orchestration || s.stamp.boot_id != base.boot_id {
                check_base(&s.stamp, &base)?;
            }
            let mut affected = s.model.affected_spaces(&command);
            let create = matches!(command, WorkspaceCommand::CreateSpace { .. });
            let moved_from = match &command {
                WorkspaceCommand::MoveTab { tab_id, .. }
                | WorkspaceCommand::PlaceTab { tab_id, .. } => s
                    .model
                    .space_for_tab(*tab_id)
                    .map(|space| (*tab_id, space.meta.id.clone())),
                _ => None,
            };
            // Store a canonical root for locally-created spaces, so a symlink
            // alias picked in the UI cannot be retargeted later.
            let command = match command {
                WorkspaceCommand::CreateSpace { name, root, env } if env.is_local() => {
                    let root = root.map(|r| {
                        std::fs::canonicalize(&r)
                            .map(|p| crate::modules::fs::to_canon(&p))
                            .unwrap_or(r)
                    });
                    WorkspaceCommand::CreateSpace { name, root, env }
                }
                WorkspaceCommand::SetSpaceRoot { space_id, root } => {
                    let root = root.map(|r| {
                        std::fs::canonicalize(&r)
                            .map(|p| crate::modules::fs::to_canon(&p))
                            .unwrap_or(r)
                    });
                    WorkspaceCommand::SetSpaceRoot { space_id, root }
                }
                other => other,
            };
            let before = view_bytes(&s.model);
            let result = if label == "settings" && orchestration {
                s.model.apply(command, now())
            } else {
                s.model.apply_in_window(&label, command, now())
            }
            .map_err(|e| format!("{e:?}"))?;
            if let Some((tab_id, from)) = moved_from {
                if let Some(space) = s.model.space_for_tab(tab_id).filter(|s| s.meta.id != from) {
                    move_pane_records(&app, space, &from, Some(tab_id));
                }
            }
            if create {
                affected.extend(s.model.active_id().map(str::to_owned));
            }
            if orchestration {
                if s.commit_orchestration(&app.state::<StateStream>(), &affected, &before)? {
                    service.changed(s);
                }
            } else if s.commit_publish(&app.state::<StateStream>(), &affected, &before)? {
                service.changed(s);
            }
            Ok(result)
        })
    })
    .await
}

/// Shows a space in another window. If the target window never appears,
/// the space returns to main (same as React `spaces_set_view`).
#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_set_space_view(
    webview: Webview,
    space_id: String,
    label: String,
    base: Stamp,
) -> Result<u32, String> {
    let app = workspace_app(&webview)?;
    if webview.label() != "main"
        || (label != "main" && label != crate::space_window_label(&space_id))
    {
        return Err("invalid window label".into());
    }
    let service = app.state::<WorkspaceService>();
    let count = service.with_session(|s| {
        check_base(&s.stamp, &base)?;
        service.transfer(&app, s, &space_id, &label, true)
    })?;
    if label != "main" {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if app.get_webview_window(&label).is_none() {
                app.state::<WorkspaceService>()
                    .reset_space_views_of(&app, &label);
            }
        });
    }
    Ok(count)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_switch_environment(
    webview: Webview,
    space_id: String,
    env: WorkspaceEnv,
    base: Stamp,
) -> Result<Vec<u32>, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        let service = app.state::<WorkspaceService>();
        let changing = service.with_session(|s| {
            check_base(&s.stamp, &base)?;
            if s.model.active_for_window(webview.label()) != Some(space_id.as_str()) {
                return Err("space is not active in this window".into());
            }
            s.model
                .environment_change_needed(&space_id, &env)
                .map_err(|e| format!("{e:?}"))
        })?;
        if !changing {
            return Ok(Vec::new());
        }
        let home = match &env {
            WorkspaceEnv::Local => dirs::home_dir()
                .as_deref()
                .map(fs::to_canon)
                .ok_or("could not resolve home directory")?,
            WorkspaceEnv::Wsl { distro } => workspace::wsl_home(distro.clone())?,
            WorkspaceEnv::Ssh { .. } => {
                return Err("SSH workspaces resolve their home on the remote host".into())
            }
        };
        service.with_session(|s| {
            check_base(&s.stamp, &base)?;
            let before = view_bytes(&s.model);
            let disposed = s
                .model
                .switch_environment(&space_id, env.clone(), home.clone(), now())
                .map_err(|e| format!("{e:?}"))?;
            let _ = app
                .state::<workspace::WorkspaceRegistry>()
                .authorize(workspace::resolve_path(&home, &workspace::core_env(&env)));
            let ids = s
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.clone())
                .collect::<Vec<_>>();
            if s.commit_publish(&app.state::<StateStream>(), &ids, &before)? {
                service.changed(s);
            }
            Ok(disposed)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_pane(
    webview: Webview,
    tab_id: TabId,
    action: PaneAction,
    base: Stamp,
) -> Result<Option<u32>, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        if let PaneAction::SetCwd { leaf_id, .. } = &action {
            if app.state::<PtyState>().records_cwd(*leaf_id) {
                return Ok(None);
            }
        }
        let service = app.state::<WorkspaceService>();
        service.with_session(|s| {
            check_base(&s.stamp, &base)?;
            service.apply_pane(s, &app.state::<StateStream>(), tab_id, action)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_close_plan(
    webview: Webview,
    target: CloseTarget,
) -> Result<ClosePlan, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        let policy = close_policy(&app);
        let ptys = app.state::<PtyState>();
        app.state::<WorkspaceService>().with_session(|s| {
            if let CloseTarget::ExitedLeaf { leaf_id } = &target {
                if worker_host::keeps_exited_tab(&app, &s.model, *leaf_id) {
                    // The page takes this for an exit with nothing to close.
                    return Err("InvalidValue".into());
                }
            }
            let mut plan = match (webview.label().strip_prefix("space-"), &target) {
                (Some(id), CloseTarget::Window) => s.model.focus_window_plan(id),
                _ => s
                    .model
                    .close_plan(target, policy, |leaf| ptys.pane_has_process("main", leaf))
                    .map_err(|e| format!("{e:?}"))?,
            };
            plan.base = Some(s.stamp.clone());
            s.pending_plans
                .insert(webview.label().to_owned(), plan.clone());
            Ok(plan)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_close(
    webview: Webview,
    confirmed: ClosePlan,
) -> Result<CloseOutcome, String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || {
        let policy = close_policy(&app);
        let ptys = app.state::<PtyState>();
        let service = app.state::<WorkspaceService>();
        service.with_session(|s| {
            if s.pending_plans.get(webview.label()) != Some(&confirmed) {
                return Err("StaleClosePlan".into());
            }
            if let Some(plan_base) = &confirmed.base {
                check_base(&s.stamp, plan_base).map_err(|_| "StaleClosePlan")?;
            }
            s.pending_plans.remove(webview.label());
            let before = view_bytes(&s.model);
            if let (Some(id), CloseTarget::Window) =
                (webview.label().strip_prefix("space-"), &confirmed.target)
            {
                let result = s
                    .model
                    .close_focus_window(id, &confirmed)
                    .map_err(|e| format!("{e:?}"))?;
                if s.commit_publish(
                    &app.state::<StateStream>(),
                    &result.affected_space_ids,
                    &before,
                )? {
                    service.changed(s);
                }
                for leaf in &result.dispose_leaf_ids {
                    ptys.stop_leaf("main", *leaf);
                }
                return Ok(result);
            }
            let last_exit = matches!(confirmed.target, CloseTarget::ExitedLeaf { .. })
                && confirmed.close_tab_ids.len() == 1
                && s.model
                    .space_for_tab(confirmed.close_tab_ids[0])
                    .is_some_and(|space| {
                        webview.label().starts_with("space-")
                            && space.meta.window() == webview.label()
                            && space.tabs.len() == 1
                    });
            let mut result = s
                .model
                .apply_close(confirmed, policy, |leaf| {
                    ptys.pane_has_process("main", leaf)
                })
                .map_err(|e| format!("{e:?}"))?;
            if !result.close_window
                && s.commit_publish(
                    &app.state::<StateStream>(),
                    &result.affected_space_ids,
                    &before,
                )?
            {
                service.changed(s);
            }
            // The page only detaches its view. A quit lists no panes, so background terminals stay.
            for leaf in &result.dispose_leaf_ids {
                ptys.stop_leaf("main", *leaf);
            }
            result.close_window |= last_exit;
            Ok(result)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn workspace_flush(webview: Webview) -> Result<(), String> {
    let app = workspace_app(&webview)?;
    fs::blocking(move || app.state::<WorkspaceService>().flush()).await
}

#[cfg(test)]
pub(crate) fn install_test_session(service: &WorkspaceService, model: Workspace, path: PathBuf) {
    let mut slot = service.0.session.lock().unwrap();
    *slot = Some(Session {
        model,
        path,
        pending_plans: std::collections::HashMap::new(),
        generation: 1,
        saved: 0,
        deadline: Instant::now(),
        scheduled: false,
        stamp: Stamp::new(BootId("test-boot".into())),
        pty_base: None,
    });
}

#[cfg(test)]
#[path = "tests/service.rs"]
mod tests;

pub(crate) mod remote_spaces;

#[cfg(test)]
mod remote_visible_tests;

pub(crate) mod cli_decision;
mod skill_import;
#[allow(dead_code)] // S4 wires the task list.
mod task_list;
mod team_store;
pub(crate) mod usage;
pub(crate) mod worker_host;
mod worker_request;
mod worker_roles;
mod worker_tabs;

#[cfg(test)]
mod reattach_model_tests;

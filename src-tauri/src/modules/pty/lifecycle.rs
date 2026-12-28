use super::io_commands::can_present;
use super::*;
use tauri::Manager;

// ── Wave 1 lifecycle: reconcile, attach, detach, stop, open_view ──────
// Register these in lib.rs (integrator, Wave 2) alongside removing the
// startup close-all. Signatures use single named arguments per contract.

fn route_view(
    webview: &tauri::Webview,
    state: &PtyState,
    target: &reconcile::Target,
) -> Result<(), reconcile::LifecycleError> {
    let app = webview.app_handle();
    app.state::<crate::modules::workspace_state::WorkspaceService>()
        .with_space_window(&target.pane.space_id.0, webview.label(), || {
            state.hub.submit(Command::MoveView {
                id: target.pty_id,
                label: Arc::from(webview.label()),
            });
            crate::modules::agent_state::move_terminal(app, target.pty_id, webview.label());
        })
}

/// One document attachment, as issued by `pty_attach` / `pty_open_view`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDto {
    pub target: reconcile::Target,
    pub view_id: view::ViewId,
}

#[tauri::command]
#[specta::specta]
pub async fn pty_attach(
    state: tauri::State<'_, PtyState>,
    webview: tauri::Webview,
    target: reconcile::Target,
) -> Result<AttachmentDto, reconcile::LifecycleError> {
    // A saved hosted pane this run has not joined yet (a Retry, or a host
    // that was down at boot): join it now, or free the pane when its shell
    // is gone so it reopens fresh. Host IO stays off the async workers.
    if state.reconcile.owner(&target.pane).is_none() && hosted_client::is_hosted(&target.host_id.0)
    {
        let app = webview.app_handle().clone();
        let wanted = target.clone();
        tauri::async_runtime::spawn_blocking(move || {
            adopt_hosted(&app, &app.state::<PtyState>(), &wanted)
        })
        .await
        .map_err(|error| reconcile::LifecycleError::io(error.to_string()))??;
    }
    // Authorize against the trusted owner record first; never spawn here.
    let Some(owner) = state.reconcile.owner(&target.pane) else {
        return Err(reconcile::LifecycleError::stale(
            "no trusted owner for pane",
        ));
    };
    if owner.target != target || owner.exited {
        return Err(reconcile::LifecycleError::stale("target is no longer live"));
    }
    let transport = hosted_unsupported::UnsupportedHosted::default();
    route_view(&webview, &state, &target)?;
    let view_id = state
        .views
        .attach(&transport, target.pty_id, webview.label(), owner.generation);
    Ok(AttachmentDto { target, view_id })
}

/// Joins a saved hosted pane's shell and records its owner, or clears the
/// pane's target when the host no longer holds that shell (the pane then
/// opens fresh).
fn adopt_hosted(
    app: &tauri::AppHandle,
    state: &PtyState,
    target: &reconcile::Target,
) -> Result<(), reconcile::LifecycleError> {
    use reconcile::LifecycleError;
    let service = app.state::<crate::modules::workspace_state::WorkspaceService>();
    let shells = hosted_client::open_shells().map_err(LifecycleError::io)?;
    if shells.instance != target.pty_instance.0 || !shells.ids.contains(&target.pty_id) {
        service
            .clear_target(app, target)
            .map_err(LifecycleError::io)?;
        return Err(LifecycleError::disconnected(
            "the terminal host no longer holds this shell; it reopens fresh",
        ));
    }
    let leaf = service
        .hosted_leaf(&target.pane)
        .filter(|leaf| leaf.target == *target)
        .ok_or_else(|| LifecycleError::stale("the pane no longer names this shell"))?;
    adopt(app, state, &leaf).map_err(LifecycleError::io)
}

fn adopt(
    app: &tauri::AppHandle,
    state: &PtyState,
    leaf: &crate::modules::workspace_state::HostedLeaf,
) -> Result<(), String> {
    hosted_client::attach(
        state,
        app,
        "main",
        leaf.target.pty_id,
        Some(leaf.leaf_id),
        Some(leaf.tab_id),
        leaf.blocks,
    )?;
    state
        .reconcile
        .record_target(reconcile::OwnerRecord {
            target: leaf.target.clone(),
            generation: 0,
            exited: false,
        })
        .map_err(|error| error.message)
}

/// Joins the saved hosted shells at boot (the main window owns them, as it
/// owns every workspace terminal). A failure leaves the pane for a Retry.
pub(crate) fn adopt_saved(
    app: &tauri::AppHandle,
    leaves: Vec<crate::modules::workspace_state::HostedLeaf>,
) -> std::collections::HashSet<u32> {
    let mut attached = std::collections::HashSet::new();
    let state = app.state::<PtyState>();
    for leaf in leaves {
        if let Err(error) = adopt(app, &state, &leaf) {
            log::warn!(
                "could not join hosted terminal {}: {error}",
                leaf.target.pty_id
            );
        } else {
            attached.insert(leaf.target.pty_id);
        }
    }
    attached
}

#[tauri::command]
#[specta::specta]
pub fn pty_detach(
    state: tauri::State<PtyState>,
    webview: tauri::Webview,
    attachment: AttachmentDto,
) -> Result<(), reconcile::LifecycleError> {
    if !state
        .views
        .is_attached_to(&attachment.view_id, webview.label())
    {
        // Repeated detach of a retired own view succeeds without effects;
        // a live view of another document is forbidden.
        return if state.views.generation_of(&attachment.view_id).is_none() {
            Ok(())
        } else {
            Err(reconcile::LifecycleError::forbidden(
                "view belongs to another document",
            ))
        };
    }
    let transport = hosted_unsupported::UnsupportedHosted::default();
    state.views.detach(&transport, &attachment.view_id);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn pty_stop(
    state: tauri::State<PtyState>,
    webview: tauri::Webview,
    attachment: AttachmentDto,
) -> Result<(), reconcile::LifecycleError> {
    if !state
        .views
        .is_attached_to(&attachment.view_id, webview.label())
    {
        return Err(reconcile::LifecycleError::forbidden(
            "view belongs to another document",
        ));
    }
    let generation = state
        .views
        .generation_of(&attachment.view_id)
        .ok_or_else(|| reconcile::LifecycleError::stale("unknown view"))?;
    // Atomic match: owner + generation + session + instance. On any
    // mismatch, reject without kill and without retrying elsewhere.
    let proceed = reconcile::authorize_stop(&state.reconcile, &attachment.target, generation)?;
    if !proceed {
        return Ok(()); // exact re-stop: idempotent success
    }
    let target = attachment.target.clone();
    // Take and reap exactly the local matching session outside locks.
    let session = {
        let mut sessions = state.sessions.write().unwrap();
        let hit = sessions
            .get(&target.pty_id)
            .is_some_and(|s| can_present(&state, s, webview.label(), target.pty_id));
        if hit {
            sessions.remove(&target.pty_id)
        } else {
            None
        }
    };
    let had_local = state.sessions.read().unwrap().contains_key(&target.pty_id);
    if let Some(session) = session {
        state
            .hub
            .submit(hub::Command::Unregister { id: target.pty_id });
        reap(target.pty_id, session, "stop");
    } else if had_local {
        return Err(reconcile::LifecycleError::forbidden(
            "session belongs to another document; not stopped",
        ));
    }
    // Record exit only on confirmed removal (or non-local verified target).
    let _ = state.reconcile.record_target(reconcile::OwnerRecord {
        target: target.clone(),
        generation,
        exited: true,
    });
    Ok(())
}

/// Base stamp + pane for a fresh shell. Identity is recorded before the
/// acknowledgement; only one in-flight open per new pane.
#[derive(Clone, Debug, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenViewRequest {
    pub base: reconcile::Stamp,
    pub pane: reconcile::PaneKey,
    pub cols: u16,
    pub rows: u16,
    pub cwd: Option<String>,
    pub workspace: Option<crate::modules::workspace::WorkspaceEnv>,
    pub blocks: Option<bool>,
    pub shell: Option<String>,
    pub presentation: Option<PtyOpenPresentation>,
    pub colors: Option<TerminalColors>,
}

#[tauri::command]
#[specta::specta]
pub async fn pty_reconcile(
    app: tauri::AppHandle,
) -> Result<Vec<reconcile::PaneProjection>, reconcile::LifecycleError> {
    reconcile_app::reconcile(&app).await
}

#[tauri::command]
#[specta::specta]
pub async fn pty_open_view(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    request: OpenViewRequest,
) -> Result<AttachmentDto, reconcile::LifecycleError> {
    use tauri::Manager as _;
    let app = webview.app_handle().clone();
    // Fix3: resolve PaneKey through WorkspaceService::pane_snapshot.
    // Never parse pane_1 durable IDs as runtime u32.
    let (stamp, projections) = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .pane_snapshot_for_open(&request.base)?;
    let proj = projections
        .iter()
        .find(|pr| pr.pane == request.pane)
        .ok_or_else(|| reconcile::LifecycleError::invalid("unknown pane"))?;
    if proj.status != reconcile::PaneStatus::New {
        return Err(reconcile::LifecycleError::disconnected(
            "pane is not new; reconcile or attach first",
        ));
    }
    if state.reconcile.owner(&request.pane).is_some()
        || state.reconcile.is_quarantined(&request.pane)
    {
        return Err(reconcile::LifecycleError::disconnected(
            "pane already has an owner; reconcile first",
        ));
    }
    let (leaf_id, tab_id) = (proj.leaf_id, proj.tab_id);
    let spawned = pty_open(
        webview.clone(),
        request.cols,
        request.rows,
        request.cwd.clone(),
        request.workspace.clone(),
        request.blocks,
        request.shell.clone(),
        Some(PtyPane::InTab { leaf_id, tab_id }),
        request.presentation.clone(),
        request.colors,
    )
    .await;
    let spawned_id = match spawned {
        Ok(v) => v,
        Err(error) => {
            state.reconcile.quarantine(&request.pane);
            return Err(reconcile::LifecycleError::io(error));
        }
    };
    let target = match hosted_ids::wire_id(spawned_id).and(hosted_client::instance()) {
        Some(instance) => reconcile::Target {
            pane: request.pane.clone(),
            host_id: reconcile::HostId(hosted_client::HOSTED_HOST.into()),
            session_id: reconcile::SessionId(format!("host-{spawned_id}")),
            pty_instance: reconcile::PtyInstanceId(instance),
            pty_id: spawned_id,
        },
        None => reconcile::Target {
            pane: request.pane.clone(),
            host_id: reconcile::HostId("local".into()),
            session_id: reconcile::SessionId(format!("sess-{spawned_id}")),
            pty_instance: reconcile::PtyInstanceId(format!("local-{spawned_id}")),
            pty_id: spawned_id,
        },
    };
    // Record in WorkspaceService before replying; on failure quarantine, no duplicate spawn.
    let fresh = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .record_target(&app, stamp.clone(), target.clone());
    if let Err(e) = fresh {
        state.reconcile.quarantine(&request.pane);
        return Err(e);
    }
    // One-time agent resume: a confirmed fresh spawn whose restored leaf
    // carries a validated agent session types the resume command exactly
    // once, then clears the ref so reattach/replay/restart of this pane
    // never re-fires it. A stale, unknown-agent, or invalid id opens a
    // plain shell. Never reattach: this path is reached only after a new
    // owner spawn for a `New` pane.
    {
        let service = app.state::<crate::modules::workspace_state::WorkspaceService>();
        // The leaf was just bound to the fresh pty by record_target above,
        // so the stored ref (if restored) is now readable by pty id.
        if let Some(session_ref) = service.leaf_session_ref(spawned_id) {
            use crate::modules::workspace::WorkspaceEnv;
            let scope = match request.workspace.as_ref() {
                Some(WorkspaceEnv::Wsl { distro }) => format!("wsl:{distro}"),
                Some(WorkspaceEnv::Ssh { host }) => format!("ssh:{}", host.as_str()),
                _ => "local".to_string(),
            };
            let worker = crate::modules::workspace_state::worker_host::worker_pane(
                &service,
                tab_id,
                leaf_id,
                &session_ref.agent,
            );
            let (resume_enabled, line) = app
                .state::<tyller_state::settings_store::SettingsStore>()
                .read_settings(|s| {
                    (
                        s.terminal_resume_agents,
                        crate::modules::agent_resume::resume_line_for_role(
                            &session_ref,
                            s,
                            &scope,
                            worker,
                        ),
                    )
                });
            // Setting disabled: do not type, leave the id stored.
            if resume_enabled {
                if let Some(line) = line {
                    let session = state.sessions.read().unwrap().get(&spawned_id).cloned();
                    if let Some(session) = session {
                        let clear_app = app.clone();
                        let clear_id = spawned_id;
                        let resume = crate::modules::pty::session::ResumeLine {
                            line,
                            written: std::sync::Arc::new(move || {
                                clear_app
                                    .state::<crate::modules::workspace_state::WorkspaceService>()
                                    .set_leaf_session(&clear_app, clear_id, None);
                            }),
                        };
                        session.arm_resume(resume);
                    }
                }
            }
        }
    }
    state.reconcile.record_target(reconcile::OwnerRecord {
        target: target.clone(),
        generation: 0,
        exited: false,
    })?;
    let transport = hosted_unsupported::UnsupportedHosted::default();
    route_view(&webview, &state, &target)?;
    let view_id = state
        .views
        .attach(&transport, spawned_id, webview.label(), 0);
    Ok(AttachmentDto { target, view_id })
}

//! Loading the saved workspace when the app starts.

use super::*;

pub(super) fn open_files(model: &mut Workspace, files: &[String]) -> Result<(), String> {
    let space_id = model
        .active_id()
        .ok_or("workspace has no active space")?
        .to_string();
    for path in files {
        model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: space_id.clone(),
                    activate: true,
                    tab: OpenTab::launch_file(path.clone()),
                },
                now(),
            )
            .map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

/// A saved space root is a user-chosen trusted root: explorers and SCM must
/// reopen it after a restart without the user re-picking the folder. Remote
/// (SSH) roots are never local paths, so they stay untrusted.
///
/// Legacy roots stored as a symlink alias are migrated once to their canonical
/// target here, so a later retarget of that alias no longer widens access.
pub(super) fn authorize_saved_space_roots(
    registry: &workspace::WorkspaceRegistry,
    model: &mut Workspace,
) -> Vec<String> {
    // A migration marker in the retained state file makes the one-time alias
    // migration run exactly once. After that, a root that no longer spells its
    // canonical form is left untouched and unauthorized, so `trusted_root`
    // rejects a retargeted alias.
    let migrated = model.root_migration_done();
    let remote_preserved: std::collections::HashSet<String> = model
        .spaces()
        .iter()
        .filter(|space| model.is_remote_preserved_space(&space.meta.id, &space.meta.env))
        .map(|space| space.meta.id.clone())
        .collect();

    let mut changed = Vec::new();
    if !migrated {
        for space in model.spaces_mut() {
            if remote_preserved.contains(&space.meta.id) {
                continue;
            }
            if !space.meta.env.is_local() {
                continue;
            }
            if let Some(root) = space.meta.root.clone() {
                if let Ok(canon_path) = std::fs::canonicalize(&root) {
                    let canon = fs::to_canon(&canon_path);
                    if canon != root {
                        changed.push(space.meta.id.clone());
                    }
                    space.meta.root = Some(canon);
                }
            }
        }
    }

    let spaces: Vec<(
        String,
        Option<String>,
        tyller_state::workspace::WorkspaceEnv,
    )> = model
        .spaces()
        .iter()
        .map(|space| {
            (
                space.meta.id.clone(),
                space.meta.root.clone(),
                space.meta.env.clone(),
            )
        })
        .collect();
    for (id, root, env) in spaces {
        if remote_preserved.contains(&id) {
            continue;
        }
        let Some(root) = root else { continue };
        if env.is_ssh() {
            // SSH roots are server paths, not host paths.
            continue;
        }
        if env.is_local() {
            // Only authorize a root that still spells its canonical form. A
            // retargeted alias (or any other non-canonical root) stays
            // unauthorized and is rejected later by `trusted_root`.
            let Ok(canon_path) = std::fs::canonicalize(&root) else {
                continue;
            };
            if fs::to_canon(&canon_path) != root {
                continue;
            }
        }
        // WSL roots are not local canonical host paths, but they are still
        // trusted space roots and must remain authorized after restart.
        let _ = registry.authorize(workspace::resolve_path(&root, &workspace::core_env(&env)));
    }

    model.mark_root_migration_done();
    changed
}

/// Revoke remote device grants for the spaces whose root changed during the
/// one-time alias migration. Devices keep their other grants; only the
/// affected space IDs are removed.
pub fn revoke_remote_space_grants(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    space_ids: &[String],
) {
    for space_id in space_ids {
        for device in devices.inventory() {
            let mut ids = device.space_ids.clone();
            if ids.remove(space_id) {
                let _ = devices.set_space_ids(&device.id, ids);
            }
        }
    }
}

pub(super) fn boot(app: &AppHandle) -> Result<(), String> {
    let service = app.state::<WorkspaceService>();
    let mut slot = service.0.session.lock().unwrap();
    if slot.is_some() {
        return Ok(());
    }
    let path = app
        .path()
        .resolve(WORKSPACE_STORE_NAME, tauri::path::BaseDirectory::AppData)
        .map_err(|e| e.to_string())?;
    let path = dunce::simplified(&path).to_path_buf();
    let mut model = match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => {
            let model = persistence::load_workspace(&bytes).map_err(|e| e.to_string())?;
            if persistence::needs_migration_bytes(&bytes) {
                // First conversion: exclusive verified backup of the
                // original bytes before any converted write can happen.
                persistence::ensure_backup(&path, &bytes).map_err(|e| e.to_string())?;
            }
            model
        }
        Ok(_) => return Err("workspace store is empty; preserving the file".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Workspace::default(),
        Err(e) => return Err(e.to_string()),
    };
    model.reset_window_views();
    let default_env = app.state::<SettingsStore>().read_settings(|settings| {
        settings
            .default_workspace_env
            .strip_prefix("wsl:")
            .filter(|distro| !distro.is_empty())
            .map(|distro| WorkspaceEnv::Wsl {
                distro: distro.to_owned(),
            })
            .unwrap_or_default()
    });
    let env = model
        .spaces()
        .iter()
        .find(|s| Some(s.meta.id.as_str()) == model.active_id())
        .map_or(&default_env, |s| &s.meta.env);
    let home = dirs::home_dir().as_deref().map(fs::to_canon);
    let restored_home = match env {
        WorkspaceEnv::Local => home.clone(),
        WorkspaceEnv::Wsl { distro } => workspace::wsl_home(distro.clone()).ok(),
        WorkspaceEnv::Ssh { .. } => None,
    };
    let registry = app.state::<workspace::WorkspaceRegistry>();
    if let Some(restored_home) = &restored_home {
        let _ = registry.authorize(workspace::resolve_path(
            restored_home,
            &workspace::core_env(env),
        ));
    }
    let launch_dir = Some(fs::to_canon(workspace::resolve_launch_dir()));
    {
        let inbox = app.state::<Mutex<LaunchInbox>>();
        let mut inbox = inbox.lock().unwrap();
        persistence::boot_workspace(
            &mut model,
            BootOptions {
                explicit_launch_dir: inbox.pending.dir.clone(),
                launch_dir,
                home,
                restored_home,
                default_env,
                now: now(),
            },
        )
        .map_err(|e| format!("{e:?}"))?;
        open_files(&mut model, &inbox.pending.files)?;
        inbox.owner = LaunchOwner::Native;
        inbox.pending = Default::default();
    }
    // Local shells die with the previous process: drop their durable target
    // identities so the pane becomes `New` and reopens a fresh shell in the
    // saved cwd. Hosted targets are kept while the host holds their shell.
    // With background terminals off the host is not even started: asking it
    // would launch it, and the panes open in the app.
    let hosted = crate::modules::pty::hosted_client::enabled()
        .then(crate::modules::pty::hosted_client::open_shells)
        .and_then(|shells| {
            shells
                .inspect_err(|error| log::warn!("terminal host unavailable at boot: {error}"))
                .ok()
        });
    clear_local_pane_targets(&mut model, hosted.as_ref());
    for (env, cwd) in persistence::restored_cwds(&model) {
        let _ = registry.authorize(workspace::resolve_path(&cwd, &workspace::core_env(&env)));
    }
    let changed_space_roots = authorize_saved_space_roots(&registry, &mut model);
    if let Some(remote) = app.try_state::<crate::modules::web_remote::WebRemoteState>() {
        let devices = remote.devices();
        devices.sync_spaces(model.spaces().iter().map(|space| space.meta.id.as_str()));
        revoke_remote_space_grants(&devices, &changed_space_roots);
        let _ = service.0.devices.set(devices);
    }
    let ids = model
        .spaces()
        .iter()
        .map(|s| s.meta.id.clone())
        .collect::<Vec<_>>();
    *service.0.saved_spaces.lock().unwrap() = space_roots(&model);
    let session = slot.insert(Session {
        model,
        path,
        generation: 0,
        saved: 0,
        pending_plans: Default::default(),
        deadline: Instant::now(),
        scheduled: false,
        stamp: Stamp::new(new_boot_id()),
        pty_base: None,
    });
    session.publish(&app.state::<StateStream>(), &ids);
    service.changed(session);
    let saved = if hosted.is_some() {
        hosted_leaves(&session.model)
    } else {
        Vec::new()
    };
    drop(slot);
    // Join every saved hosted shell now, so /app/ and every window see it
    // before a pane mounts.
    let attached = crate::modules::pty::adopt_saved(app, saved);
    worker_host::recover_terminals(app, &attached);
    coordinator_bot::remember(app);
    coordinator_bot::lifecycle::recover(app, None);
    #[cfg(unix)]
    worker_host::resume_switches(app);
    worker_host::cleanup::start(app);
    worker_host::retention::start(app);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn open_pending(app: &AppHandle) -> Result<(), String> {
    let service = app.state::<WorkspaceService>();
    service.with_session(|s| {
        let state = app.state::<Mutex<LaunchInbox>>();
        let mut inbox = state.lock().unwrap();
        if inbox.pending.files.is_empty() {
            return Ok(());
        }
        open_files(&mut s.model, &inbox.pending.files)?;
        inbox.pending = Default::default();
        let id = s
            .model
            .active_id()
            .expect("boot selected a space")
            .to_string();
        let before = view_bytes(&s.model);
        if s.commit_publish(&app.state::<StateStream>(), &[id], &before)? {
            service.changed(s);
        }
        Ok(())
    })
}

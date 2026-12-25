use super::*;

/// Renames (or moves) a path. Refuses to overwrite an existing target.
#[tauri::command]
#[specta::specta]
pub async fn fs_rename(
    index: State<'_, FileIndexState>,
    from: String,
    to: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<(), String> {
    let index = index.inner().clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        rename(&*backend_for(&workspace), &from, &to)?;
        note_changed_in(&index, &workspace, &from);
        note_changed_in(&index, &workspace, &to);
        Ok(())
    })
    .await
}

pub(crate) fn rename(ws: &dyn Workspace, from: &str, to: &str) -> Result<(), String> {
    if !exists(ws, from) {
        return Err(format!("not found: {from}"));
    }
    if exists(ws, to) {
        return Err(format!("already exists: {to}"));
    }
    // The backend's rename never replaces, so a target created after the
    // check above is refused rather than overwritten.
    ws.rename(from, to).map_err(|e| {
        log::debug!("fs_rename({from} -> {to}) failed: {e}");
        e.to_string()
    })
}

/// Moves a path without clobbering unless replacement was explicitly approved.
#[tauri::command]
#[specta::specta]
pub async fn fs_move(
    app: AppHandle,
    from: String,
    to: String,
    root: String,
    expected_conflict: Option<String>,
    workspace: Option<WorkspaceEnv>,
) -> Result<FsMoveResult, String> {
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        let ws = backend_for(&workspace);
        let root = resolve_authorized_root(&*ws, &root, &app.state::<WorkspaceRegistry>())?;
        let moved = fs_move_impl(&*ws, &from, &to, &root, expected_conflict.as_deref())?;
        if moved == FsMoveResult::Moved {
            let index = app.state::<FileIndexState>();
            note_changed_in(&index, &workspace, &from);
            note_changed_in(&index, &workspace, &to);
        }
        Ok(moved)
    })
    .await
}

pub(crate) fn fs_move_impl(
    ws: &dyn Workspace,
    from: &str,
    to: &str,
    root: &str,
    expected_conflict: Option<&str>,
) -> Result<FsMoveResult, String> {
    authorize_mutation_entry(ws, from, root)?;
    authorize_mutation_entry(ws, to, root)?;
    if same_spelling(ws.env(), from, to) {
        return Ok(FsMoveResult::Moved);
    }
    let from_meta = metadata_if_exists(ws, from)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("not found: {from}"))?;
    let to_meta = metadata_if_exists(ws, to).map_err(|error| error.to_string())?;
    let replaceable =
        |to_meta: &Meta| from_meta.kind != EntryKind::Dir && to_meta.kind != EntryKind::Dir;

    if let Some(to_meta) = to_meta {
        let replaceable = replaceable(&to_meta);
        if !replaceable || expected_conflict != Some(to_meta.token.as_str()) {
            return Ok(move_conflict(&to_meta, replaceable));
        }
        ws.replace_file(from, to).map_err(|error| {
            log::warn!("fs_move replace({from} -> {to}) failed: {error}");
            error.to_string()
        })?;
        return Ok(FsMoveResult::Moved);
    }

    match ws.rename(from, to) {
        Ok(()) => Ok(FsMoveResult::Moved),
        Err(error) if is_conflict(&error) => {
            let to_meta = metadata_if_exists(ws, to)
                .map_err(|metadata_error| metadata_error.to_string())?
                .ok_or_else(|| "destination changed while moving".to_string())?;
            Ok(move_conflict(&to_meta, replaceable(&to_meta)))
        }
        Err(error) => {
            log::warn!("fs_move({from} -> {to}) failed: {error}");
            Err(error.to_string())
        }
    }
}

/// Deletes a file or directory (recursively for dirs). Callers are
/// responsible for confirming destructive operations with the user.
#[tauri::command]
#[specta::specta]
pub async fn fs_delete(
    index: State<'_, FileIndexState>,
    path: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<(), String> {
    let index = index.inner().clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        delete_path(&*backend_for(&workspace), &path)?;
        note_changed_in(&index, &workspace, &path);
        Ok(())
    })
    .await
}

pub(crate) fn delete_path(ws: &dyn Workspace, path: &str) -> Result<(), String> {
    remove_path(ws, path).map_err(|e| {
        log::warn!("fs_delete({path}) failed: {e}");
        e.to_string()
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fs_delete_batch(
    app: AppHandle,
    paths: Vec<String>,
    root: String,
    workspace: Option<WorkspaceEnv>,
) -> FsDeleteBatchResult {
    let count = paths.len();
    tauri::async_runtime::spawn_blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        let ws = backend_for(&workspace);
        let Ok(root) = resolve_authorized_root(&*ws, &root, &app.state::<WorkspaceRegistry>())
        else {
            return FsDeleteBatchResult {
                deleted: Vec::new(),
                failed: paths.len(),
            };
        };
        let result = fs_delete_batch_impl(&*ws, paths, &root);
        let index = app.state::<FileIndexState>();
        for deleted in &result.deleted {
            note_changed_in(&index, &workspace, deleted);
        }
        result
    })
    .await
    .unwrap_or(FsDeleteBatchResult {
        deleted: Vec::new(),
        failed: count,
    })
}

pub(crate) fn fs_delete_batch_impl(
    ws: &dyn Workspace,
    paths: Vec<String>,
    root: &str,
) -> FsDeleteBatchResult {
    let mut deleted = Vec::with_capacity(paths.len());
    let mut failed = 0;
    for path in paths {
        let result = authorize_mutation_entry(ws, &path, root)
            .and_then(|()| remove_path(ws, &path).map_err(|error| error.to_string()));
        match result {
            Ok(()) => deleted.push(path),
            Err(error) => {
                failed += 1;
                log::warn!("fs_delete_batch({path}) failed: {error}");
            }
        }
    }
    FsDeleteBatchResult { deleted, failed }
}

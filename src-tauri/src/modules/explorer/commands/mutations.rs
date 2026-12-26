use super::*;

#[tauri::command]
#[specta::specta]
pub async fn explorer_create(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    parent: String,
    name: String,
    directory: bool,
) -> Result<(), String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        root.check_path(&parent)?;
        root.authorize_dir(&app.state::<WorkspaceRegistry>(), &parent)?;
        let name = name.trim();
        if name.is_empty()
            || Path::new(name).is_absolute()
            || Path::new(name)
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err("invalid explorer entry name".into());
        }
        let name = if cfg!(windows) && !root.workspace.is_wsl() {
            std::borrow::Cow::Owned(name.replace('\\', "/"))
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        let path = model::join_path(&parent, &name);
        let resolved = root.check_path(&path)?;
        if path == parent || resolved == resolve_path(&parent, &root.workspace) {
            return Err("invalid explorer entry name".into());
        }
        let actual_parent = root.parent(&path);
        let (ancestor, result) = if directory {
            let ancestor = create_ancestor(&root, &actual_parent)?;
            (ancestor, create_dir_path(&resolved))
        } else {
            root.check_mutation(&app, &path)?;
            (actual_parent.clone(), create_file_path(&resolved))
        };
        // Recursive creation can add intermediate entries even when a later step fails.
        note_changed(&app.state::<FileIndexState>(), &resolved);
        root.refresh_paths(&app, [ancestor, actual_parent]);
        result
    })
    .await
}

pub(super) fn create_ancestor(root: &Root, parent: &str) -> Result<String, String> {
    let mut ancestor = parent.to_owned();
    loop {
        let resolved = resolve_path(&ancestor, &root.workspace);
        match resolved.symlink_metadata() {
            Ok(_) => {
                let canonical = resolved.canonicalize().map_err(|error| error.to_string())?;
                if !canonical.starts_with(&root.canonical) {
                    return Err("directory is outside the authorized explorer root".into());
                }
                return Ok(ancestor);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let next = root.parent(&ancestor);
                if next == ancestor {
                    return Err(error.to_string());
                }
                ancestor = next;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_rename(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    path: String,
    name: String,
) -> Result<Option<String>, String> {
    let root = registered(&app, &webview, &root_id)?;
    let Some(to) = model::plan_rename(&path, &name, cfg!(windows) && !root.workspace.is_wsl())
    else {
        return Ok(None);
    };
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        match move_entry(&app, &root, &path, &to, None)? {
            FsMoveResult::Moved => Ok(Some(to)),
            FsMoveResult::Conflict { .. } => {
                Err("an entry already exists at the rename destination".into())
            }
        }
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_relative_path(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    path: String,
) -> Result<String, String> {
    let root = registered(&app, &webview, &root_id)?;
    Ok(model::relative_path_for_copy(&root.display, &path).to_owned())
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_plan_move(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    sources: Vec<String>,
    hovered_path: Option<String>,
    inside_explorer: bool,
) -> Result<Vec<model::MoveItem>, String> {
    let root = registered(&app, &webview, &root_id)?;
    fs::blocking(move || {
        let windows = cfg!(windows) && !root.workspace.is_wsl();
        let hovered = {
            let session = lock(&root.session);
            hovered_path
                .as_deref()
                .map(|path| (path, session.tree.is_directory(path)))
        };
        let Some(target) =
            model::move_target(&sources, &root.display, hovered, inside_explorer, windows)
        else {
            return Ok(Vec::new());
        };
        let items = model::plan_batch_move(sources, target, windows);
        for item in &items {
            root.check_path(&item.from)?;
            root.check_path(&item.to)?;
        }
        Ok(items)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_move(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    from: String,
    to: String,
    expected_conflict: Option<String>,
) -> Result<FsMoveResult, String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        move_entry(&app, &root, &from, &to, expected_conflict.as_deref())
    })
    .await
}

fn move_entry(
    app: &AppHandle,
    root: &Root,
    from: &str,
    to: &str,
    expected: Option<&str>,
) -> Result<FsMoveResult, String> {
    let source = root.check_mutation(app, from)?;
    let destination = root.check_mutation(app, to)?;
    let moved = fs_move_impl_path(
        &source,
        &destination,
        &root.canonical,
        expected,
        &root.workspace,
    )?;
    if moved == FsMoveResult::Moved {
        let index = app.state::<FileIndexState>();
        note_changed(&index, &source);
        note_changed(&index, &destination);
        root.refresh_paths(app, [root.parent(from), root.parent(to)]);
    }
    Ok(moved)
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_delete(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    paths: Vec<String>,
) -> Result<FsDeleteBatchResult, String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        let mut result = FsDeleteBatchResult {
            deleted: Vec::new(),
            failed: 0,
        };
        let mut changed = BTreeSet::new();
        for path in plan_trash(&root, paths) {
            match root.check_mutation(&app, &path).and_then(|resolved| {
                // The trash library receives the entry path, never the target of a symlink.
                trash_entry(&root.workspace, &path, &resolved)?;
                note_changed(&app.state::<FileIndexState>(), &resolved);
                Ok(())
            }) {
                Ok(()) => {
                    changed.insert(root.parent(&path));
                    result.deleted.push(path);
                }
                Err(error) => {
                    log::debug!("explorer trash failed for {path}: {error}");
                    result.failed += 1;
                }
            }
        }
        root.refresh_paths(&app, changed);
        Ok(result)
    })
    .await
}

pub(super) fn plan_trash(root: &Root, mut paths: Vec<String>) -> Vec<String> {
    if cfg!(windows) && !root.workspace.is_wsl() {
        for path in &mut paths {
            *path = path.replace('\\', "/");
        }
    }
    let mut entries: Vec<_> = paths
        .into_iter()
        .map(|path| {
            let info = root.check_path(&path).ok().and_then(|resolved| {
                authorize_mutation_entry_path(&resolved, &root.canonical).ok()?;
                let metadata = resolved.symlink_metadata().ok()?;
                let entry = resolved
                    .parent()?
                    .canonicalize()
                    .ok()?
                    .join(resolved.file_name()?);
                Some((entry, metadata.is_dir()))
            });
            (path, info)
        })
        .collect();
    let directories: BTreeSet<_> = entries
        .iter()
        .filter_map(|(_, info)| {
            let (path, is_dir) = info.as_ref()?;
            is_dir.then_some(path.clone())
        })
        .collect();
    entries.retain(|(_, info)| {
        info.as_ref().is_none_or(|(path, _)| {
            !path
                .ancestors()
                .skip(1)
                .any(|ancestor| directories.contains(ancestor))
        })
    });
    // A selected link must stay in place until entries reached through it are trashed.
    entries.sort_by_key(|(path, _)| std::cmp::Reverse(path.matches('/').count()));
    entries.into_iter().map(|(path, _)| path).collect()
}

fn trash_entry(workspace: &WorkspaceEnv, _path: &str, resolved: &Path) -> Result<(), String> {
    if let WorkspaceEnv::Wsl { distro: _distro } = workspace {
        #[cfg(windows)]
        {
            // The workspace resolver uses native Windows paths for drvfs.
            // Move those same files through Windows Recycle Bin.
            use std::path::Prefix;
            let native_drive = matches!(resolved.components().next(), Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
            if !native_drive {
                if _path.contains('\\') {
                    return Err("WSL trash paths must use POSIX separators".into());
                }
                return super::super::super::workspace::wsl_exec_capture(
                    _distro,
                    "gio",
                    &["trash", "--", _path],
                )
                .map(|_| ());
            }
        }
        #[cfg(not(windows))]
        return Err("WSL trash is available only on Windows".into());
    }
    trash::delete(resolved).map_err(|error| error.to_string())
}

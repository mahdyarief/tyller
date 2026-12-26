use std::path::Component;

use tauri::Webview;
use tyller_state::explorer::Preferences;

use super::*;
use crate::modules::fs::clipboard::fs_clipboard_paths;
use crate::modules::fs::copy::{copy_to_directory, CopyFailure, CopyResult, MAX_COPY_SOURCES};
use crate::modules::fs::index::FileIndexState;
use crate::modules::fs::mutate::{
    authorize_mutation_entry_path, create_dir_path, create_file_path, fs_move_impl_path,
    note_changed, resolve_authorized_root, FsDeleteBatchResult, FsMoveResult,
};
use crate::modules::workspace::backend_for;

/// Returns this page's stable Explorer ID for a space and workspace root.
#[tauri::command]
#[specta::specta]
pub async fn explorer_open(
    app: AppHandle,
    webview: Webview,
    space_id: String,
    root: String,
    workspace: Option<WorkspaceEnv>,
    preferences: Preferences,
    token: String,
) -> Result<String, String> {
    if space_id.is_empty() || space_id.len() > 256 {
        return Err("invalid explorer space ID".into());
    }
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        // SSH roots go through backend_for (remote backend); local std::fs only for local/wsl.
        let _is_ssh_root = workspace.is_ssh();
        let display = if cfg!(windows) && !workspace.is_wsl() {
            root.replace('\\', "/")
        } else {
            root
        };
        let resolved = resolve_path(&display, &workspace);
        if !resolved.is_absolute()
            || resolved
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return Err("explorer root must be an absolute path".into());
        }
        let display = if resolved.file_name().is_some() && display.ends_with('/') {
            display.trim_end_matches('/').to_owned()
        } else {
            display
        };
        let ws = backend_for(&workspace);
        let canonical_str =
            resolve_authorized_root(&*ws, &display, &app.state::<WorkspaceRegistry>())?;
        {
            let meta = ws
                .symlink_metadata(&canonical_str)
                .map_err(|e| e.to_string())?;
            if meta.kind != tyller_workspace_core::workspace::EntryKind::Dir {
                return Err("explorer root must be a directory".into());
            }
        }
        let canonical = PathBuf::from(&canonical_str);
        let state = app.state::<ExplorerState>();
        let stream = app.state::<StateStream>();
        let root = stream
            .with_open_window_or_remote(&owner, &token, || {
                let mut registry = lock(&state.registry);
                if let Some(root_id) =
                    registry.find(&owner, &space_id, &display, &canonical, &workspace)
                {
                    registry.touch(&root_id);
                    return Ok(registry.roots[&root_id].root.clone());
                }
                registry.next_root_id = registry
                    .next_root_id
                    .checked_add(1)
                    .ok_or("explorer root ID space exhausted")?;
                let root_id = registry.next_root_id.to_string();
                let tree = Explorer::new(display.clone(), preferences);
                let initial_meta =
                    serde_json::to_value(&tree.meta).expect("Explorer meta serializes");
                let root = Arc::new(Root::new(
                    root_id.clone(),
                    owner.clone(),
                    display,
                    canonical,
                    workspace,
                    tree,
                ));
                stream.publish_batch([
                    (root.topic().as_str(), Change::Entities(Entities::default())),
                    (root.meta_topic().as_str(), Change::Replace(initial_meta)),
                ]);
                registry.roots.insert(
                    root_id.clone(),
                    Registration {
                        root: root.clone(),
                        space_id,
                    },
                );
                registry.touch(&root_id);
                registry.evict(&app, &owner);
                Ok::<Arc<Root>, String>(root)
            })
            .map_err(str::to_owned)??;
        check_current(&app, &root, &owner)?;
        root.set_preferences(&app, preferences);
        Ok(root.id.clone())
    })
    .await
}

fn registered(app: &AppHandle, webview: &Webview, root_id: &str) -> Result<Arc<Root>, String> {
    app.state::<ExplorerState>().get(root_id, webview.label())
}

impl Root {
    fn check_path(&self, path: &str) -> Result<PathBuf, String> {
        if model::relative_to(path, &self.display).is_none()
            && path != self.display.trim_end_matches('/')
        {
            return Err("path is outside the explorer root".into());
        }
        let resolved = resolve_path(path, &self.workspace);
        if !resolved.is_absolute()
            || resolved
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return Err("invalid explorer path".into());
        }
        Ok(resolved)
    }

    fn check_mutation(&self, app: &AppHandle, path: &str) -> Result<PathBuf, String> {
        let resolved = self.check_path(path)?;
        let registry = app.state::<WorkspaceRegistry>();
        if !registry.is_authorized(&self.canonical) {
            return Err("explorer root is no longer authorized".into());
        }
        authorize_mutation_entry_path(&resolved, &self.canonical)?;
        Ok(resolved)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_set_expanded(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    path: String,
    expanded: bool,
) -> Result<(), String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        root.check_path(&path)?;
        let mut session = lock(&root.session);
        if !session.tree.is_directory(&path) {
            return Err("explorer directory is not loaded".into());
        }
        if !session.tree.set_expanded(&path, expanded) {
            return Ok(());
        }
        let mut delta = Entities::default();
        root.sync_watches(&app, &mut session);
        if expanded && session.active {
            root.refresh_dirs(&app, &mut session, BTreeSet::from([path]), &mut delta);
        }
        root.publish(&app, &session, delta, true);
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_refresh(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    path: String,
) -> Result<(), String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        root.check_path(&path)?;
        root.refresh_with(&app, |tree| tree.refresh_targets(path));
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_set_preferences(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    preferences: Preferences,
) -> Result<(), String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        root.set_preferences(&app, preferences);
        Ok(())
    })
    .await
}

mod mutations;
#[cfg(test)]
use mutations::create_ancestor;
#[cfg(test)]
use mutations::plan_trash;
pub use mutations::*;

#[tauri::command]
#[specta::specta]
pub async fn explorer_copy(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    sources: Vec<String>,
    dest_dir: String,
    rename_on_conflict: Option<bool>,
) -> Result<CopyResult, String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        copy_into(
            &app,
            &root,
            sources,
            dest_dir,
            rename_on_conflict.unwrap_or(false),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_paste(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    selected: Option<String>,
) -> Result<CopyResult, String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    let internal = lock(&app.state::<ExplorerState>().registry)
        .clipboard
        .get(&owner)
        .cloned();
    let os_paths = if internal.is_some() {
        Vec::new()
    } else {
        fs_clipboard_paths(app.clone()).await?
    };
    fs::blocking(move || {
        check_current(&app, &root, &owner)?;
        let windows = cfg!(windows) && !root.workspace.is_wsl();
        let dest_dir = {
            let session = lock(&root.session);
            let selected = selected
                .as_deref()
                .map(|path| (path, session.tree.is_directory(path)));
            model::paste_target_dir(selected, &root.display, windows).to_owned()
        };
        let (sources, failed) = if let Some(clipboard) = internal {
            if !app
                .state::<WorkspaceRegistry>()
                .is_authorized(&clipboard.root)
            {
                return Err("clipboard source workspace is no longer authorized".into());
            }
            clipboard.resolve()
        } else {
            (os_paths, Vec::new())
        };
        let mut result = if sources.is_empty() {
            CopyResult::default()
        } else {
            copy_into(&app, &root, sources, dest_dir, true)?
        };
        result.failed.extend(failed);
        Ok(result)
    })
    .await
}

fn check_current(app: &AppHandle, root: &Arc<Root>, owner: &str) -> Result<(), String> {
    let current = app.state::<ExplorerState>().get(&root.id, owner)?;
    if !Arc::ptr_eq(root, &current) {
        return Err("explorer root changed before the operation".into());
    }
    Ok(())
}

fn copy_into(
    app: &AppHandle,
    root: &Root,
    sources: Vec<String>,
    dest_dir: String,
    rename_on_conflict: bool,
) -> Result<CopyResult, String> {
    root.check_path(&dest_dir)?;
    let dest = root.authorize_dir(app, &dest_dir)?;
    let result = copy_to_directory(
        sources,
        &dest_dir,
        &dest,
        &app.state::<FileIndexState>(),
        rename_on_conflict,
    )?;
    if !result.created.is_empty() {
        root.refresh_paths(app, [dest_dir]);
    }
    Ok(result)
}

/// Stores the selection in this page's file clipboard. The source workspace and
/// its paths are authorized again at paste time, including across spaces.
#[tauri::command]
#[specta::specta]
pub async fn explorer_clipboard_set(
    app: AppHandle,
    webview: Webview,
    root_id: String,
    paths: Vec<String>,
) -> Result<(), String> {
    let root = registered(&app, &webview, &root_id)?;
    let owner = webview.label().to_owned();
    fs::blocking(move || {
        if paths.len() > MAX_COPY_SOURCES {
            return Err(format!("copy at most {MAX_COPY_SOURCES} items at a time"));
        }
        let entries =
            model::exclude_nested_sources(paths, cfg!(windows) && !root.workspace.is_wsl())
                .into_iter()
                .map(|path| {
                    let resolved = root.check_mutation(&app, &path)?;
                    resolved
                        .symlink_metadata()
                        .map_err(|error| error.to_string())?;
                    Ok(resolved)
                })
                .collect::<Result<Vec<_>, String>>()?;
        let state = app.state::<ExplorerState>();
        let mut registry = lock(&state.registry);
        if !registry
            .roots
            .get(&root_id)
            .is_some_and(|item| item.root.owner == owner && Arc::ptr_eq(&item.root, &root))
        {
            return Err("explorer root changed while preparing the clipboard".into());
        }
        if entries.is_empty() {
            registry.clipboard.remove(&owner);
        } else {
            registry.clipboard.insert(
                owner,
                Arc::new(Clipboard {
                    root: root.canonical.clone(),
                    entries,
                }),
            );
        }
        Ok(())
    })
    .await
}

fn clipboard_entry(resolved: &Path, root: &Path) -> Result<String, String> {
    let canonical = resolved
        .parent()
        .ok_or("clipboard entry has no parent")?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !canonical.starts_with(root) {
        return Err("clipboard source is outside its authorized workspace".into());
    }
    let filename = resolved.file_name().ok_or("clipboard entry has no name")?;
    let resolved = canonical.join(filename);
    Ok(to_canon(resolved))
}

impl Clipboard {
    fn resolve(&self) -> (Vec<String>, Vec<CopyFailure>) {
        let mut sources = Vec::new();
        let mut failed = Vec::new();
        for path in &self.entries {
            match clipboard_entry(path, &self.root) {
                Ok(source) => sources.push(source),
                Err(message) => failed.push(CopyFailure {
                    source: to_canon(path),
                    message,
                }),
            }
        }
        (sources, failed)
    }
}

#[cfg(test)]
#[path = "tests/clipboard.rs"]
mod clipboard_tests;

#[cfg(test)]
#[path = "tests/mutations.rs"]
mod mutation_tests;

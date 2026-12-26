use super::blocking;
use super::index::{remote_change_path, FileIndexState};
use crate::modules::workspace::{
    backend_for, resolve_path, same_spelling, within, WorkspaceEnv, WorkspaceRegistry,
};
use serde::Serialize;
use std::io;
use std::path::Path;
use tauri::{AppHandle, Manager, State};
use tyller_workspace_core::workspace::{EntryKind, Meta, Workspace};

/// Tells the file-list cache that something under `path` changed. The watcher
/// only covers expanded directories, so our own mutations report themselves.
pub(crate) fn note_changed(index: &FileIndexState, entry: &Path) {
    note_dir_changed(index, entry.parent().unwrap_or(entry));
}

/// `note_changed` for a workspace path: by its host spelling on this
/// machine, by `remote_change_path` on a server.
pub(crate) fn note_changed_in(index: &FileIndexState, workspace: &WorkspaceEnv, entry: &str) {
    match workspace {
        WorkspaceEnv::Ssh { host } => {
            let entry = entry.trim_end_matches('/');
            let parent = match entry.rfind('/') {
                Some(0) | None => "/",
                Some(at) => &entry[..at],
            };
            index.note_change(&remote_change_path(host, parent));
        }
        _ => note_changed(index, &resolve_path(entry, workspace)),
    }
}

/// `note_dir_changed` for a workspace directory.
pub(super) fn note_dir_changed_in(index: &FileIndexState, workspace: &WorkspaceEnv, dir: &str) {
    match workspace {
        WorkspaceEnv::Ssh { host } => index.note_change(&remote_change_path(host, dir)),
        _ => note_dir_changed(index, &resolve_path(dir, workspace)),
    }
}

pub(super) fn note_dir_changed(index: &FileIndexState, dir: &Path) {
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    index.note_change(&super::to_canon(canonical));
}

#[derive(Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FsMoveResult {
    Moved,
    Conflict { replaceable: bool, token: String },
}

#[derive(Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FsDeleteBatchResult {
    pub(crate) deleted: Vec<String>,
    pub(crate) failed: usize,
}

fn metadata_if_exists(ws: &dyn Workspace, path: &str) -> io::Result<Option<Meta>> {
    match ws.symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn exists(ws: &dyn Workspace, path: &str) -> bool {
    ws.metadata(path).is_ok()
}

fn is_conflict(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty
    )
}

/// The root's canonical workspace path, when the registry covers it.
pub(crate) fn resolve_authorized_root(
    ws: &dyn Workspace,
    root: &str,
    registry: &WorkspaceRegistry,
) -> Result<String, String> {
    let canonical = registry
        .canonicalize_in(ws, root)
        .map_err(|error| format!("workspace root is not accessible: {error}"))?;
    if registry.covers(ws.env(), &canonical) {
        Ok(canonical)
    } else {
        Err(format!("workspace root is not authorized: {canonical}"))
    }
}

/// The entry itself may be a symlink or not exist yet; its parent is what
/// must resolve inside the root.
pub(crate) fn authorize_mutation_entry(
    ws: &dyn Workspace,
    path: &str,
    root: &str,
) -> Result<(), String> {
    let parent = Path::new(path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("path has no parent: {path}"))?;
    let canonical = ws
        .canonicalize(&parent.to_string_lossy())
        .map_err(|error| format!("path parent is not accessible: {error}"))?;
    if within(ws.env(), &canonical, root) {
        Ok(())
    } else {
        Err(format!("path is outside the authorized workspace: {path}"))
    }
}

/// The root as `std::fs::canonicalize` spells it, which on Windows is not the
/// form we show: compare it only with paths from that same call.
pub(crate) fn resolve_authorized_root_path(
    root: &str,
    workspace: &WorkspaceEnv,
    registry: &WorkspaceRegistry,
) -> Result<std::path::PathBuf, String> {
    let root = registry
        .canonicalize_cached(resolve_path(root, workspace))
        .map_err(|error| format!("workspace root is not accessible: {error}"))?;
    if registry.is_authorized(&root) {
        Ok(root)
    } else {
        Err(format!(
            "workspace root is not authorized: {}",
            super::to_canon(root)
        ))
    }
}

pub(crate) fn authorize_mutation_entry_path(path: &Path, root: &Path) -> Result<(), String> {
    let ws = backend_for(&WorkspaceEnv::Local);
    authorize_mutation_entry(&*ws, &path.to_string_lossy(), &super::to_canon(root))
}

fn move_conflict(metadata: &Meta, replaceable: bool) -> FsMoveResult {
    FsMoveResult::Conflict {
        replaceable,
        token: metadata.token.clone(),
    }
}

pub(crate) fn remove_path(ws: &dyn Workspace, path: &str) -> io::Result<()> {
    // The entry itself, never a symlink's target: deleting a link to a
    // directory removes the link only.
    if ws.symlink_metadata(path)?.kind == EntryKind::Dir {
        ws.remove_dir_all(path)
    } else {
        ws.remove_file(path)
    }
}

/// Largest export `fs_save_export` writes. Matches the renderer's PNG
/// canvas limit (64 MiB of pixels is far more than a table PNG needs).
pub(crate) const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;

/// Saves exported bytes (a table PNG) as a new file, refusing an existing
/// one. The parent must lie inside an authorized workspace root.
pub(crate) fn save_export(
    ws: &dyn Workspace,
    registry: &WorkspaceRegistry,
    root: &str,
    path: &str,
    data: &[u8],
) -> Result<String, String> {
    if data.len() > MAX_EXPORT_BYTES {
        return Err(format!(
            "export is too large: {} bytes (limit {MAX_EXPORT_BYTES})",
            data.len()
        ));
    }
    let root = resolve_authorized_root(ws, root, registry)?;
    authorize_mutation_entry(ws, path, &root)?;
    if exists(ws, path) {
        return Err(format!("already exists: {path}"));
    }
    // `create_file` is create-new (O_EXCL on the host backend), so a file
    // appearing after the check above is refused rather than overwritten;
    // write the bytes through the atomic writer only for the file we just
    // created. A failure there leaves an empty file, which the caller can
    // delete; overwriting is never the fallback.
    ws.create_file(path).map_err(|e| {
        log::warn!("fs_save_export create({path}) failed: {e}");
        e.to_string()
    })?;
    ws.write_atomic(path, data).map_err(|e| {
        log::warn!("fs_save_export write({path}) failed: {e}");
        e.to_string()
    })?;
    Ok(path.to_string())
}

/// Creates a new empty file. Fails if the file already exists.
#[tauri::command]
#[specta::specta]
pub async fn fs_create_file(
    index: State<'_, FileIndexState>,
    path: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<(), String> {
    let index = index.inner().clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        create_file(&*backend_for(&workspace), &path)?;
        note_changed_in(&index, &workspace, &path);
        Ok(())
    })
    .await
}

pub(crate) fn create_file(ws: &dyn Workspace, path: &str) -> Result<(), String> {
    if exists(ws, path) {
        return Err(format!("already exists: {path}"));
    }
    ws.create_file(path).map_err(|e| {
        log::debug!("fs_create_file({path}) failed: {e}");
        e.to_string()
    })
}

fn validate_upload_name(name: &str) -> Result<&str, String> {
    let segments = super::upload_path::checked_relative(name, cfg!(windows))
        .map_err(|_| "invalid upload file name".to_string())?;
    if segments.len() != 1 {
        return Err("invalid upload file name".into());
    }
    Ok(name)
}

pub(crate) fn upload_file(
    ws: &dyn Workspace,
    registry: &WorkspaceRegistry,
    dir: &str,
    name: &str,
    data: &[u8],
) -> Result<String, String> {
    let name = validate_upload_name(name)?;
    let canon_dir = resolve_authorized_root(ws, dir, registry)?;
    let target = if canon_dir == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", canon_dir.trim_end_matches('/'))
    };
    ws.write_atomic(&target, data).map_err(|e| {
        log::debug!("fs_upload_file({target}) failed: {e}");
        e.to_string()
    })?;
    Ok(target)
}

// Deprecated: the browser uses /api/app/upload. Kept for the desktop.
#[tauri::command]
#[specta::specta]
pub async fn fs_upload_file(
    app: AppHandle,
    index: State<'_, FileIndexState>,
    dir: String,
    name: String,
    data: Vec<u8>,
    workspace: Option<WorkspaceEnv>,
) -> Result<String, String> {
    let index = index.inner().clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        let target = upload_file(
            &*backend_for(&workspace),
            &app.state::<WorkspaceRegistry>(),
            &dir,
            &name,
            &data,
        )?;
        note_changed_in(&index, &workspace, &target);
        Ok(target)
    })
    .await
}

/// Saves exported bytes as a new file beside a document. Desktop only.
#[tauri::command]
#[specta::specta]
pub async fn fs_save_export(
    app: AppHandle,
    index: State<'_, FileIndexState>,
    root: String,
    path: String,
    data: Vec<u8>,
    workspace: Option<WorkspaceEnv>,
) -> Result<String, String> {
    let index = index.inner().clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        let written = save_export(
            &*backend_for(&workspace),
            &app.state::<WorkspaceRegistry>(),
            &root,
            &path,
            &data,
        )?;
        note_changed_in(&index, &workspace, &written);
        Ok(written)
    })
    .await
}

/// Creates a new directory. Fails if the directory already exists.
/// Parents are created as needed.
#[tauri::command]
#[specta::specta]
pub async fn fs_create_dir(
    index: State<'_, FileIndexState>,
    path: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<(), String> {
    let index = index.inner().clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        create_dir(&*backend_for(&workspace), &path)?;
        note_changed_in(&index, &workspace, &path);
        Ok(())
    })
    .await
}

pub(crate) fn create_dir(ws: &dyn Workspace, path: &str) -> Result<(), String> {
    if exists(ws, path) {
        return Err(format!("already exists: {path}"));
    }
    ws.create_dir_all(path).map_err(|e| {
        log::debug!("fs_create_dir({path}) failed: {e}");
        e.to_string()
    })
}

mod relocate;
#[cfg(test)]
pub(crate) use relocate::delete_path;
#[cfg(test)]
pub(crate) use relocate::fs_delete_batch_impl;
pub(crate) use relocate::fs_move_impl;
#[cfg(test)]
pub(crate) use relocate::rename;
pub use relocate::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn c_path(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))
}

#[cfg(target_os = "macos")]
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let from = c_path(from)?;
    let to = c_path(to)?;
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let from = c_path(from)?;
    let to = c_path(to)?;
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "windows")]
fn move_file_windows(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    let result = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) };
    if result != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    move_file_windows(from, to, false)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    if metadata_if_exists(to)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "destination already exists",
        ));
    }
    std::fs::rename(from, to)
}

pub(crate) fn create_file_path(pth: &Path) -> Result<(), String> {
    let ws = backend_for(&WorkspaceEnv::Local);
    create_file(&*ws, &pth.to_string_lossy())
}
pub(crate) fn create_dir_path(pth: &Path) -> Result<(), String> {
    let ws = backend_for(&WorkspaceEnv::Local);
    create_dir(&*ws, &pth.to_string_lossy())
}
pub(crate) fn fs_move_impl_path(
    from: &Path,
    to: &Path,
    root: &Path,
    expected: Option<&str>,
    workspace: &WorkspaceEnv,
) -> Result<FsMoveResult, String> {
    // Host spelling only; SSH callers use fs_move_impl with the backend.
    let _ = workspace;
    let ws = backend_for(&WorkspaceEnv::Local);
    fs_move_impl(
        &*ws,
        &from.to_string_lossy(),
        &to.to_string_lossy(),
        &super::to_canon(root),
        expected,
    )
}

#[cfg(test)]
#[path = "tests/mutate.rs"]
mod tests;

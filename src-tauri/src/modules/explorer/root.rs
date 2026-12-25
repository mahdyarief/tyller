//! The folder an explorer root stands for.

use super::*;
use crate::modules::fs::mutate::{
    fs_move_impl, resolve_authorized_root, resolve_authorized_root_path, FsMoveResult,
};
use crate::modules::workspace::backend_for;

/// The authorized folder every path of the explorer root must stay in.
pub(super) fn canonical_root(
    display: &str,
    workspace: &WorkspaceEnv,
    registry: &WorkspaceRegistry,
) -> Result<PathBuf, String> {
    let ws = backend_for(workspace);
    let canonical = if workspace.is_ssh() {
        PathBuf::from(resolve_authorized_root(&*ws, display, registry)?)
    } else {
        resolve_authorized_root_path(display, workspace, registry)?
    };
    let meta = ws.metadata(display).map_err(|e| e.to_string())?;
    if meta.kind != tyller_workspace_core::workspace::EntryKind::Dir {
        return Err("explorer root must be a directory".into());
    }
    Ok(canonical)
}

pub(super) fn fs_move_impl_path(from: &Path, to: &Path, root: &Path, expected: Option<&str>, workspace: &WorkspaceEnv) -> Result<FsMoveResult, String> {
    // Host spelling only; SSH callers use fs_move_impl with the backend.
    let _ = workspace;
    let ws = backend_for(&WorkspaceEnv::Local);
    fs_move_impl(&*ws, &from.to_string_lossy(), &to.to_string_lossy(), &to_canon(root), expected)
}

//! The folder an explorer root stands for.

use super::*;
use crate::modules::fs::mutate::resolve_authorized_root;
use crate::modules::workspace::backend_for;

/// The authorized folder every path of the explorer root must stay in.
pub(super) fn canonical_root(
    display: &str,
    workspace: &WorkspaceEnv,
    registry: &WorkspaceRegistry,
) -> Result<PathBuf, String> {
    let ws = backend_for(workspace);
    let canonical_str = resolve_authorized_root(&*ws, display, registry)?;
    {
        let meta = ws.symlink_metadata(&canonical_str).map_err(|e| e.to_string())?;
        if meta.kind != tyller_workspace_core::workspace::EntryKind::Dir {
            return Err("explorer root must be a directory".into());
        }
    }
    Ok(PathBuf::from(&canonical_str))
}

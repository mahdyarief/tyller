use super::*;

// `None` means "use bootstrapped default". `Some` is canonicalized to defeat
// symlink/`..` traversal and must sit under an authorized root.
pub fn authorize_spawn_cwd(
    registry: &WorkspaceRegistry,
    cwd: Option<&str>,
    workspace: &WorkspaceEnv,
) -> Result<Option<PathBuf>, String> {
    // Even with no cwd: the caller would start its process on this machine.
    if workspace.is_ssh() {
        return Err(tyller_workspace_core::env::not_on_this_machine().to_string());
    }
    let Some(cwd) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let resolved = resolve_path(cwd, workspace);
    let canonical =
        std::fs::canonicalize(&resolved).map_err(|e| format!("cwd not accessible: {e}"))?;
    if !canonical.is_dir() {
        return Err(format!("cwd is not a directory: {}", canonical.display()));
    }
    if !registry.is_authorized(&canonical) {
        return Err(format!(
            "cwd is outside the authorized workspace: {}",
            canonical.display()
        ));
    }
    Ok(Some(canonical))
}

// User-initiated terminal spawn: canonicalize, require a real dir, and register
// it as a root instead of rejecting paths outside existing roots.
pub fn authorize_user_spawn_cwd(
    registry: &WorkspaceRegistry,
    cwd: Option<&str>,
    workspace: &WorkspaceEnv,
) -> Result<Option<PathBuf>, String> {
    if workspace.is_ssh() {
        return Err(tyller_workspace_core::env::not_on_this_machine().to_string());
    }
    let Some(cwd) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let resolved = resolve_path(cwd, workspace);
    let canonical =
        std::fs::canonicalize(&resolved).map_err(|e| format!("cwd not accessible: {e}"))?;
    if !canonical.is_dir() {
        return Err(format!("cwd is not a directory: {}", canonical.display()));
    }
    registry.authorize(&canonical).map_err(|e| e.to_string())?;
    Ok(Some(canonical))
}

// A saved cwd can be stale or from another environment (e.g. a Windows path in
// a now-WSL space); the terminal must still open, so fall back to home.
pub fn user_spawn_cwd_or_home(
    registry: &WorkspaceRegistry,
    cwd: Option<&str>,
    workspace: &WorkspaceEnv,
) -> Option<String> {
    let cwd = cwd.map(str::trim).filter(|s| !s.is_empty())?;
    match authorize_user_spawn_cwd(registry, Some(cwd), workspace) {
        Ok(_) => Some(cwd.to_owned()),
        Err(e) => {
            log::warn!("pty cwd {cwd:?} unusable in {workspace:?} ({e}); opening home");
            None
        }
    }
}

pub fn bootstrap_registry(registry: &WorkspaceRegistry) {
    let _ = registry.authorize(resolve_launch_dir());
    if let Some(home) = dirs::home_dir() {
        let _ = registry.authorize(home);
    }
}

#[tauri::command]
#[specta::specta]
pub async fn workspace_authorize(
    app: tauri::AppHandle,
    path: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<String, String> {
    // Canonicalizing touches the disk (possibly a network volume).
    crate::modules::fs::blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        tauri::Manager::state::<WorkspaceRegistry>(&app)
            .authorize_in(&workspace, &path)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn workspace_current_dir(app: tauri::AppHandle) -> Result<String, String> {
    crate::modules::fs::blocking(move || {
        let launch = resolve_launch_dir();
        let canonical = tauri::Manager::state::<WorkspaceRegistry>(&app)
            .authorize(&launch)
            .map_err(|e| e.to_string())?;
        Ok(crate::modules::fs::to_canon(&canonical))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn workspace_pick_folder(
    default_path: Option<String>,
) -> Result<Option<String>, String> {
    crate::modules::fs::blocking(move || {
        let mut dialog = rfd::FileDialog::new().set_title("Open Folder");
        if let Some(path) = default_path.filter(|p| !p.trim().is_empty()) {
            let p = PathBuf::from(path);
            if p.is_dir() {
                dialog = dialog.set_directory(&p);
            } else if let Some(parent) = p.parent().filter(|parent| parent.is_dir()) {
                dialog = dialog.set_directory(parent);
            }
        }
        let selected = dialog.pick_folder();
        Ok(selected.map(|p| {
            let canonical = std::fs::canonicalize(&p).unwrap_or(p);
            crate::modules::fs::to_canon(&canonical)
        }))
    })
    .await
}

// The launch directory lives in the Tauri-free core, where a spawn reads it.
pub use tyller_pty_core::cwd::{
    init_launch_cwd, is_usable_launch_dir, launch_cwd_snapshot, resolve_launch_cwd,
};

pub fn resolve_launch_dir() -> PathBuf {
    if let Some(cwd) = launch_cwd_snapshot() {
        return cwd;
    }
    if let Some(cwd) = std::env::current_dir()
        .ok()
        .filter(|p| is_usable_launch_dir(p))
    {
        return cwd;
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

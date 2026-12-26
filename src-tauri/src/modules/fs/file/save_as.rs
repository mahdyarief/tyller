use super::*;

#[tauri::command]
#[specta::specta]
pub async fn fs_save_file_as(
    path: String,
    root: String,
    content: String,
    workspace: Option<WorkspaceEnv>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let written_in = WorkspaceEnv::from_option(workspace.clone());
    let app_for_live = app.clone();
    let path_for_live = path.clone();
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        let registry = app.state::<WorkspaceRegistry>();
        if workspace.is_ssh() {
            let ws = backend_for(&workspace);
            use crate::modules::fs::mutate::{authorize_mutation_entry, resolve_authorized_root};
            let root_c = resolve_authorized_root(&*ws, &root, &registry)?;
            authorize_mutation_entry(&*ws, &path, &root_c)?;
            if ws.metadata(&path).is_ok() {
                return Err(format!("already exists: {path}"));
            }
            ws.create_file(&path).map_err(|e| e.to_string())?;
            ws.write_atomic(&path, content.as_bytes())
                .map_err(|e| e.to_string())?;
            note_changed_in(&app.state::<FileIndexState>(), &workspace, &path);
            return Ok(());
        }
        let root = resolve_authorized_root_path(&root, &workspace, &registry)?;
        let target = resolve_path(&path, &workspace);
        let target = write_new_file(&target, &root, content.as_bytes())?;
        note_changed(&app.state::<FileIndexState>(), &target);
        Ok(())
    })
    .await?;
    app_for_live
        .state::<crate::modules::live_server::LiveServers>()
        .note_written(&path_for_live, &written_in);
    Ok(())
}

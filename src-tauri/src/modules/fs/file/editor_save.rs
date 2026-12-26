use super::*;

#[tauri::command]
#[specta::specta]
pub async fn fs_save_editor_file(
    path: String,
    content: String,
    expected: Option<EditorFileVersion>,
    workspace: Option<WorkspaceEnv>,
    app: tauri::AppHandle,
) -> Result<EditorSaveResult, String> {
    let written_in = WorkspaceEnv::from_option(workspace.clone());
    let handle = app.clone();
    let (path, result) = blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            let ws = backend_for(&workspace);
            if let Some(expected) = expected.as_ref() {
                let cur = read_file_backend(&workspace, &path, false);
                let matches = matches!(cur, Ok(ReadResult::Text { content, .. }) if content.len() as u64 == expected.size && content_version(content.as_bytes()).hash == expected.hash);
                if !matches { return Ok((path.clone(), EditorSaveResult::Changed)); }
            }
            let written = ws.write_atomic(&path, content.as_bytes()).map_err(|e| e.to_string())?;
            if written.created { note_changed_in(&handle.state::<FileIndexState>(), &workspace, &path); }
            let result = EditorSaveResult::Saved { version: content_version(content.as_bytes()), mtime: written.mtime_ms };
            return Ok((path, result));
        }
        let target = resolve_path(&path, &workspace);
        let (result, created) = save_editor_file(&target, content.as_bytes(), expected.as_ref())
            .map_err(|error| error.to_string())?;
        if created {
            note_changed(&handle.state::<FileIndexState>(), &target);
        }
        Ok((path, result))
    })
    .await?;
    if matches!(&result, EditorSaveResult::Saved { .. }) {
        // A live server of the folder reloads its pages on save.
        app.state::<crate::modules::live_server::LiveServers>()
            .note_written(&path, &written_in);
        let _ = app.emit(
            "fs:file-written",
            FileWrittenEvent {
                path,
                source: Some("editor".to_owned()),
            },
        );
    }
    Ok(result)
}

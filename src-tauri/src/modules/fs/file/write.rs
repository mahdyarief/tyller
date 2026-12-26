use super::*;

pub(super) fn stage_write(target: &Path, content: &[u8]) -> io::Result<NamedTempFile> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.as_file_mut().write_all(content)?;
    tmp.as_file_mut().sync_all()?;
    Ok(tmp)
}

/// Atomic write via O_EXCL tempfile in the target's parent, then rename.
pub(crate) fn write_atomic(target: &Path, content: &[u8]) -> io::Result<()> {
    stage_write(target, content)?
        .persist(target)
        .map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn publish_write(
    tmp: NamedTempFile,
    target: &Path,
    original: Option<fs::Metadata>,
) -> io::Result<(u64, bool)> {
    let written = tmp.persist(target).map_err(|error| error.error)?;
    if let Some(original) = &original {
        let _ = written.set_permissions(original.permissions());
    }
    let mtime = written
        .metadata()
        .map(|meta| mtime_millis(&meta))
        .unwrap_or(0);
    Ok((mtime, original.is_none()))
}

/// Returns the new mtime without a follow-up stat.
#[tauri::command]
#[specta::specta]
pub async fn fs_write_file(
    path: String,
    content: String,
    workspace: Option<WorkspaceEnv>,
    source: Option<String>,
    app: tauri::AppHandle,
    index: tauri::State<'_, FileIndexState>,
) -> Result<u64, String> {
    let index = index.inner().clone();
    let written_in = WorkspaceEnv::from_option(workspace.clone());
    let (path, mtime) = blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            let ws = backend_for(&workspace);
            let written = ws
                .write_atomic(&path, content.as_bytes())
                .map_err(|e| e.to_string())?;
            if written.created {
                note_changed_in(&index, &workspace, &path);
            }
            return Ok((path, written.mtime_ms));
        }
        let target = resolve_path(&path, &workspace);
        let write = || {
            let tmp = stage_write(&target, content.as_bytes())?;
            let _commit = super::FILE_MUTATIONS
                .lock()
                .map_err(|_| io::Error::other("file mutation lock poisoned"))?;
            publish_write(tmp, &target, fs::metadata(&target).ok())
        };
        let (mtime, created) = write().map_err(|error| {
            log::warn!("fs_write_file({}) failed: {error}", target.display());
            error.to_string()
        })?;
        if created {
            note_changed(&index, &target);
        }
        Ok((path, mtime))
    })
    .await?;
    // A live server of the folder reloads its pages, also on a server where
    // nothing else watches the folder.
    app.state::<crate::modules::live_server::LiveServers>()
        .note_written(&path, &written_in);
    let _ = app.emit("fs:file-written", FileWrittenEvent { path, source });

    Ok(mtime)
}

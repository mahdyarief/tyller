use super::*;

#[derive(Deserialize, Serialize, specta::Type, PartialEq, Eq)]
pub struct EditorFileVersion {
    pub(super) hash: String,
    pub(super) size: u64,
}

#[derive(Serialize, specta::Type)]
pub struct EditorFileRead {
    file: ReadResult,
    version: Option<EditorFileVersion>,
}

#[derive(Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EditorSaveResult {
    Saved {
        version: EditorFileVersion,
        mtime: u64,
    },
    Changed,
    Unavailable,
}

pub(super) fn content_version(content: &[u8]) -> EditorFileVersion {
    EditorFileVersion {
        hash: format!("{:x}", Sha256::digest(content)),
        size: content.len() as u64,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn fs_read_editor_file(
    path: String,
    workspace: Option<WorkspaceEnv>,
    force: bool,
) -> Result<EditorFileRead, String> {
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            let file = read_file_backend(&workspace, &path, force)?;
            let version = match &file {
                ReadResult::Text { content, .. } => Some(content_version(content.as_bytes())),
                _ => None,
            };
            return Ok(EditorFileRead { file, version });
        }
        let target = resolve_path(&path, &workspace);
        let file = read_file_sync(&target, force)?;
        let version = match &file {
            ReadResult::Text { content, .. } => Some(content_version(content.as_bytes())),
            _ => None,
        };
        Ok(EditorFileRead { file, version })
    })
    .await
}

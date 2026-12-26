use super::*;

#[tauri::command]
#[specta::specta]
pub async fn fs_read_file(
    path: String,
    workspace: Option<WorkspaceEnv>,
    force: Option<bool>,
) -> Result<ReadResult, String> {
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            return read_file_backend(&workspace, &path, force.unwrap_or(false));
        }
        read_file_sync(&resolve_path(&path, &workspace), force.unwrap_or(false))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fs_read_binary(
    path: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<ReadResultWithBytes, String> {
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            use tyller_workspace_core::workspace::EntryKind;
            let ws = backend_for(&workspace);
            let meta = ws.metadata(&path).map_err(|e| e.to_string())?;
            if meta.kind != EntryKind::File {
                return Err("only regular files can be read".into());
            }
            let size = meta.len;
            if size > MAX_BINARY_BYTES {
                return Ok(ReadResultWithBytes::TooLarge {
                    size,
                    limit: MAX_BINARY_BYTES,
                });
            }
            let read = ws
                .read(
                    &path,
                    tyller_workspace_core::workspace::ReadRequest {
                        offset: 0,
                        limit: MAX_BINARY_BYTES,
                    },
                )
                .map_err(|e| e.to_string())?;
            let bytes = read.bytes;
            if bytes.len() > MAX_BINARY_BYTES as usize {
                return Ok(ReadResultWithBytes::TooLarge {
                    size,
                    limit: MAX_BINARY_BYTES,
                });
            }
            return Ok(ReadResultWithBytes::Binary {
                content: base64::engine::general_purpose::STANDARD.encode(&bytes),
                size,
            });
        }
        let p = resolve_path(&path, &workspace);
        let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("only regular files can be read".into());
        }
        let size = meta.len();
        if size > MAX_BINARY_BYTES {
            return Ok(ReadResultWithBytes::TooLarge {
                size,
                limit: MAX_BINARY_BYTES,
            });
        }
        let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BINARY_BYTES as usize {
            return Ok(ReadResultWithBytes::TooLarge {
                size,
                limit: MAX_BINARY_BYTES,
            });
        }
        Ok(ReadResultWithBytes::Binary {
            content: base64::engine::general_purpose::STANDARD.encode(&bytes),
            size,
        })
    })
    .await
}

#[tauri::command]
pub async fn fs_read_bytes(
    path: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<tauri::ipc::Response, String> {
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            use tyller_workspace_core::workspace::EntryKind;
            let ws = backend_for(&workspace);
            let meta = ws.metadata(&path).map_err(|e| e.to_string())?;
            if meta.kind != EntryKind::File {
                return Err("only regular files can be read".into());
            }
            if meta.len > MAX_BINARY_BYTES {
                return Err(format!(
                    "file is larger than {} MB",
                    MAX_BINARY_BYTES / 1024 / 1024
                ));
            }
            let bytes = ws
                .read(
                    &path,
                    tyller_workspace_core::workspace::ReadRequest {
                        offset: 0,
                        limit: MAX_BINARY_BYTES,
                    },
                )
                .map_err(|e| e.to_string())?
                .bytes;
            if bytes.len() > MAX_BINARY_BYTES as usize {
                return Err(format!(
                    "file is larger than {} MB",
                    MAX_BINARY_BYTES / 1024 / 1024
                ));
            }
            return Ok(tauri::ipc::Response::new(bytes));
        }
        let p = resolve_path(&path, &workspace);
        let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("only regular files can be read".into());
        }
        if meta.len() > MAX_BINARY_BYTES {
            return Err(format!(
                "file is larger than {} MB",
                MAX_BINARY_BYTES / 1024 / 1024
            ));
        }
        let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BINARY_BYTES as usize {
            return Err(format!(
                "file is larger than {} MB",
                MAX_BINARY_BYTES / 1024 / 1024
            ));
        }
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
}

fn head_of(
    mut bytes: Vec<u8>,
    limit: u64,
    size: u64,
    partial_line: bool,
    offset: u64,
) -> Result<HeadResult, String> {
    let truncated = bytes.len() as u64 > limit;
    if bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
        return Err("binary file".into());
    }
    if truncated {
        bytes.truncate(limit as usize);
        match bytes.iter().rposition(|byte| *byte == b'\n') {
            Some(end) if !partial_line || end + 1 >= bytes.len() / 2 => bytes.truncate(end + 1),
            _ if partial_line => {
                if let Err(error) = std::str::from_utf8(&bytes) {
                    if error.error_len().is_none() {
                        bytes.truncate(error.valid_up_to());
                    }
                }
            }
            _ => return Err("the first line is too long to preview".into()),
        }
        if bytes.is_empty() {
            return Err("the first line is too long to preview".into());
        }
    }
    let consumed = bytes.len() as u64;
    let content = String::from_utf8(bytes).map_err(|_| "binary file".to_string())?;
    Ok(HeadResult {
        content,
        truncated,
        size,
        next_offset: if truncated {
            Some(offset.saturating_add(consumed))
        } else {
            None
        },
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fs_read_head(
    path: String,
    workspace: Option<WorkspaceEnv>,
    max_bytes: Option<u64>,
    partial_line: Option<bool>,
    offset: Option<u64>,
) -> Result<HeadResult, String> {
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        if workspace.is_ssh() {
            use tyller_workspace_core::workspace::EntryKind;
            let ws = backend_for(&workspace);
            let meta = ws.metadata(&path).map_err(|e| e.to_string())?;
            if meta.kind != EntryKind::File {
                return Err("only regular files can be read".into());
            }
            let limit = max_bytes.unwrap_or(MAX_HEAD_BYTES).clamp(1, MAX_HEAD_BYTES);
            let start = offset.unwrap_or(0).min(meta.len);
            let bytes = ws
                .read(
                    &path,
                    tyller_workspace_core::workspace::ReadRequest {
                        offset: start,
                        limit,
                    },
                )
                .map_err(|e| e.to_string())?
                .bytes;
            return head_of(bytes, limit, meta.len, partial_line.unwrap_or(false), start);
        }
        let p = resolve_path(&path, &workspace);
        let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("only regular files can be read".into());
        }
        let limit = max_bytes.unwrap_or(MAX_HEAD_BYTES).clamp(1, MAX_HEAD_BYTES);
        let size = meta.len();
        let start = offset.unwrap_or(0).min(size);
        // read up to limit+1 to detect truncation
        let mut file = std::fs::File::open(&p).map_err(|e| e.to_string())?;
        use std::io::{Read, Seek};
        file.seek(std::io::SeekFrom::Start(start))
            .map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; (limit as usize) + 1];
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        buf.truncate(n);
        head_of(buf, limit, size, partial_line.unwrap_or(false), start)
    })
    .await
}

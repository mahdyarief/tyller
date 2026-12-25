//! Row 125/126: Extract Here for a .zip beside itself (host-only).
//! Rejects traversal, absolute entries, symlinks and expansion beyond
//! limits. Disabled on SSH: this host-only unpack uses local std::fs, so
//! SSH must go through a backend that explicitly supports it (I).

use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};

use tauri::{AppHandle, Manager};
use zip::ZipArchive;

use super::super::fs::index::FileIndexState;
use super::super::fs::mutate::{note_changed_in, resolve_authorized_root};
use super::super::fs::to_canon;
use super::super::workspace::{
    is_absolute_in, resolve_path, within, WorkspaceEnv, WorkspaceRegistry,
};
use crate::modules::workspace::backend_for;
use tyller_workspace_core::workspace::{EntryKind, ReadRequest};

const MAX_ENTRIES: usize = 100_000;
const MAX_UNPACKED_BYTES: u64 = 16 << 30;

#[tauri::command]
#[specta::specta]
pub async fn explorer_extract_zip(
    app: AppHandle,
    archive: String,
    root: String,
    workspace: Option<WorkspaceEnv>,
) -> Result<String, String> {
    let workspace = WorkspaceEnv::from_option(workspace);
    if workspace.is_ssh() {
        return Err("extract is host-only and disabled on SSH".into());
    }
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let registry = app2.state::<WorkspaceRegistry>();
        let index = app2.state::<FileIndexState>().inner().clone();
        extract_zip(&archive, &root, &workspace, &registry, &index)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn extract_zip(
    archive: &str,
    root: &str,
    workspace: &WorkspaceEnv,
    registry: &WorkspaceRegistry,
    index: &FileIndexState,
) -> Result<String, String> {
    if workspace.is_ssh() {
        return Err("extract is host-only and disabled on SSH".into());
    }
    if !is_absolute_in(workspace, archive) {
        return Err("archive path must be absolute".into());
    }
    let ws = backend_for(workspace);
    let root_canon = resolve_authorized_root(&*ws, root, registry)?;
    let archive_canon = ws.canonicalize(archive).map_err(|e| e.to_string())?;
    if !within(workspace, &archive_canon, &root_canon) {
        return Err("archive is outside the authorized workspace".into());
    }
    let meta = ws.metadata(&archive_canon).map_err(|e| e.to_string())?;
    if meta.kind != EntryKind::File {
        return Err("archive is not a file".into());
    }
    let bytes = ws
        .read(
            &archive_canon,
            ReadRequest {
                offset: 0,
                limit: meta.len,
            },
        )
        .map_err(|e| e.to_string())?
        .bytes;
    // Read whole file (bounded by archive size on disk); extraction is local staging.
    let archive_path = resolve_path(&archive_canon, workspace);
    let dest_dir = archive_path
        .parent()
        .ok_or("archive has no parent folder")?
        .to_owned();
    let name = folder_name(&archive_path);
    let staging = tempfile::Builder::new()
        .prefix(".tyller-extract-")
        .tempdir_in(&dest_dir)
        .map_err(|e| e.to_string())?;
    let unpacked = staging.path().join(&name);
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    unpack(Cursor::new(bytes), &unpacked).map_err(|e| format!("couldn't extract: {e}"))?;
    let source = single_folder(&unpacked).unwrap_or(unpacked);
    let canon_dest = to_canon(&dest_dir);
    // Import never replaces an existing entry (rename-on-conflict inside backend).
    let created = ws
        .import(&source, &canon_dest, true)
        .map_err(|e| e.to_string())?;
    note_changed_in(index, workspace, &canon_dest);
    Ok(to_canon(dest_dir.join(&created)))
}

fn unpack<R: Read + std::io::Seek>(reader: R, dest: &Path) -> Result<(), String> {
    let mut archive = ZipArchive::new(reader).map_err(|e| e.to_string())?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!("archive has too many entries (>{MAX_ENTRIES})"));
    }
    let mut written: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let raw_name = entry.name().map_err(|e| e.to_string())?.into_owned();
        // Symlink entries: unix mode file-type 0o120000, or zip 9.9's
        // is_symlink() (writer-side mode bits are not always in unix_mode).
        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(format!("unsafe path: symlink entry {raw_name:?}"));
        }
        let Some(rel) = safe_relative(&raw_name) else {
            return Err(format!("unsafe path: {raw_name:?}"));
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Refuse writing through a symlink component inside staging.
        if let Some(parent) = out.parent() {
            if parent
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err("unsafe path: symlink component".into());
            }
        }
        let mut file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            written = written
                .checked_add(n as u64)
                .ok_or("archive expands too large")?;
            if written > MAX_UNPACKED_BYTES {
                return Err("archive expands beyond the size limit".into());
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn safe_relative(name: &str) -> Option<PathBuf> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.starts_with("//") {
        return None;
    }
    // Windows drive / UNC
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return None;
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        if part.contains('\0') {
            return None;
        }
        if matches!(
            Path::new(part).components().next(),
            Some(Component::ParentDir) | Some(Component::RootDir) | Some(Component::Prefix(_))
        ) {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

fn single_folder(dir: &Path) -> Option<PathBuf> {
    let mut entries = std::fs::read_dir(dir).ok()?;
    let only = entries.next()?.ok()?;
    if entries.next().is_some() || !only.file_type().ok()?.is_dir() {
        return None;
    }
    Some(only.path())
}

fn folder_name(archive: &Path) -> String {
    let file = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = match file.len().checked_sub(4) {
        Some(at) if file.is_char_boundary(at) && file[at..].eq_ignore_ascii_case(".zip") => {
            &file[..at]
        }
        _ => file.as_str(),
    };
    if stem.is_empty() {
        "archive".into()
    } else {
        stem.into()
    }
}

#[cfg(test)]
#[path = "tests/extract.rs"]
mod tests;

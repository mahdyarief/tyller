use std::path::Path;
use std::time::UNIX_EPOCH;
use std::{
    fs,
    io::{self, Read, Write},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use base64::Engine;
use tauri::{Emitter, Manager};
use tempfile::NamedTempFile;

use super::blocking;
use super::FILE_MUTATIONS;
use super::index::FileIndexState;
use super::mutate::{note_changed, note_changed_in, resolve_authorized_root_path};
use crate::modules::workspace::backend_for;
use super::read_policy::readable;
use crate::modules::workspace::{resolve_path, WorkspaceEnv, WorkspaceRegistry};

const MAX_READ_BYTES: u64 = 10 * 1024 * 1024; // 10 MB
/// Binary previews (DOCX/XLSX) carry base64 over IPC, so this matches
/// MAX_OFFICE_PREVIEW_BYTES in the renderer rather than the text limit.
const MAX_BINARY_BYTES: u64 = 20 * 1024 * 1024; // 20 MB
/// Ceiling for explicit "open anyway"; mirrored as FORCE_READ_LIMIT in useDocument.ts.
const FORCE_MAX_READ_BYTES: u64 = 50 * 1024 * 1024;
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Ceiling for `fs_read_head`: plenty for a few hundred table rows.
const MAX_HEAD_BYTES: u64 = 1024 * 1024;

#[derive(Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ReadResult {
    Text {
        content: String,
        size: u64,
        mtime: u64,
    },
    Binary {
        size: u64,
    },
    /// File exceeds MAX_READ_BYTES. UI decides whether to offer "open anyway".
    TooLarge {
        size: u64,
        limit: u64,
    },
}

#[derive(Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ReadResultWithBytes {
    Binary {
        content: String,
        size: u64,
    },
    TooLarge {
        size: u64,
        limit: u64,
    },
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HeadResult {
    pub content: String,
    /// The file continues past `content`.
    pub truncated: bool,
    pub size: u64,
    /// Byte offset the next chunk starts at.
    pub next_offset: Option<u64>,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum StatKind {
    File,
    Dir,
    Symlink,
}

#[derive(Serialize, specta::Type)]
pub struct FileStat {
    pub size: u64,
    pub mtime: u64,
    pub kind: StatKind,
}

fn mtime_millis(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

mod read;
pub use read::*;

fn read_file_sync(p: &Path, force: bool) -> Result<ReadResult, String> {
    let before = std::fs::metadata(p).map_err(|e| {
        log::debug!("fs_read_file stat({}) failed: {e}", p.display());
        e.to_string()
    })?;
    let (file, meta) = open_regular(p, before).map_err(|error| error.to_string())?;

    let size = meta.len();
    let limit = if force {
        FORCE_MAX_READ_BYTES
    } else {
        MAX_READ_BYTES
    };
    if size > limit {
        return Ok(ReadResult::TooLarge { size, limit });
    }

    let bytes = read_bounded(file, limit).map_err(|e| {
        log::debug!("fs_read_file read({}) failed: {e}", p.display());
        e.to_string()
    })?;
    let size = bytes.len() as u64;
    if size > limit {
        return Ok(ReadResult::TooLarge { size, limit });
    }

    // Null-byte sniff on the first chunk. Not perfect (misses UTF-16 BOM
    // cases) but catches the common "this is a PNG" mistake cheaply.
    let sniff_len = bytes.len().min(BINARY_SNIFF_BYTES);
    if bytes[..sniff_len].contains(&0) {
        return Ok(ReadResult::Binary { size });
    }

    match String::from_utf8(bytes) {
        Ok(content) => Ok(ReadResult::Text {
            content,
            size,
            mtime: mtime_millis(&meta),
        }),
        Err(_) => Ok(ReadResult::Binary { size }),
    }
}

pub(crate) fn read_file_sync_backend(ws: &dyn tyller_workspace_core::workspace::Workspace, path: &str, force: bool) -> Result<ReadResult, String> {
    use tyller_workspace_core::workspace::{EntryKind, ReadRequest};
    let before = ws.metadata(path).map_err(|e| e.to_string())?;
    if before.kind != EntryKind::File { return Err("only regular files can be opened in the editor".into()); }
    let limit = if force { FORCE_MAX_READ_BYTES } else { MAX_READ_BYTES };
    if before.len > limit { return Ok(ReadResult::TooLarge { size: before.len, limit }); }
    let read = ws.read(path, ReadRequest { offset: 0, limit }).map_err(|e| e.to_string())?;
    if read.size > limit { return Ok(ReadResult::TooLarge { size: read.size, limit }); }
    let bytes = read.bytes; let size = bytes.len() as u64;
    if size > limit { return Ok(ReadResult::TooLarge { size, limit }); }
    let sniff_len = bytes.len().min(BINARY_SNIFF_BYTES);
    if bytes[..sniff_len].contains(&0) { return Ok(ReadResult::Binary { size }); }
    match String::from_utf8(bytes) { Ok(content) => Ok(ReadResult::Text { content, size, mtime: read.mtime_ms }), Err(_) => Ok(ReadResult::Binary { size }) }
}
fn read_file_backend(workspace: &WorkspaceEnv, path: &str, force: bool) -> Result<ReadResult, String> {
    let ws = backend_for(workspace);
    read_file_sync_backend(&*ws, path, force)
}

fn open_regular(path: &Path, before: fs::Metadata) -> io::Result<(fs::File, fs::Metadata)> {
    if !before.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only regular files can be opened in the editor",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    // A FIFO swapped in after the metadata check must not block open().
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only regular files can be opened in the editor",
        ));
    }

    Ok((file, meta))
}

fn read_bounded(reader: impl Read, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[derive(Serialize, Clone)]
pub(super) struct FileWrittenEvent {
    pub(super) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) source: Option<String>,
}

mod write;
pub use write::*;
pub(crate) use write::write_atomic;
use write::publish_write;
use write::stage_write;

mod editor_read;
pub use editor_read::*;
use editor_read::content_version;

fn version_matches(file: fs::File, expected: &EditorFileVersion) -> io::Result<bool> {
    // Bound the read even if the file grows after checking its metadata.
    let mut file = file.take(expected.size.saturating_add(1));
    let mut digest = Sha256::new();
    let read = io::copy(&mut file, &mut digest)?;
    Ok(read == expected.size && format!("{:x}", digest.finalize()) == expected.hash)
}

fn same_snapshot(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    if !right.is_file()
        || left.len() != right.len()
        || left.modified().ok() != right.modified().ok()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        left.created().ok() == right.created().ok()
    }
}

fn save_editor_file(
    target: &Path,
    content: &[u8],
    expected: Option<&EditorFileVersion>,
) -> io::Result<(EditorSaveResult, bool)> {
    let version = content_version(content);
    let tmp = stage_write(target, content)?;
    let _commit = super::FILE_MUTATIONS
        .lock()
        .map_err(|_| io::Error::other("file mutation lock poisoned"))?;
    let original = if let Some(expected) = expected {
        let (file, meta) =
            match fs::metadata(target).and_then(|before| open_regular(target, before)) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
                    return Ok((EditorSaveResult::Changed, false));
                }
                Err(_) => return Ok((EditorSaveResult::Unavailable, false)),
            };
        if meta.len() != expected.size {
            return Ok((EditorSaveResult::Changed, false));
        }
        match version_matches(file, expected) {
            Ok(true) => {}
            Ok(false) => return Ok((EditorSaveResult::Changed, false)),
            Err(_) => return Ok((EditorSaveResult::Unavailable, false)),
        }
        let Ok(current) = fs::metadata(target) else {
            return Ok((EditorSaveResult::Unavailable, false));
        };
        if !same_snapshot(&meta, &current) {
            return Ok((EditorSaveResult::Changed, false));
        }
        Some(current)
    } else {
        fs::metadata(target).ok()
    };
    let (mtime, created) = publish_write(tmp, target, original)?;
    Ok((EditorSaveResult::Saved { version, mtime }, created))
}

mod editor_save;
pub use editor_save::*;

mod save_as;
pub use save_as::*;

fn write_new_file(
    target: &Path,
    root: &Path,
    content: &[u8],
) -> Result<std::path::PathBuf, String> {
    readable(target)?;
    let name = target.file_name().ok_or("invalid filename")?;
    let parent = target.parent().ok_or("path has no parent")?;
    if !target.is_absolute() {
        return Err("save destination must be absolute".into());
    }
    #[cfg(windows)]
    if name.to_string_lossy().contains(':') {
        return Err("invalid filename".into());
    }
    let parent = fs::canonicalize(parent).map_err(|error| error.to_string())?;
    if !parent.starts_with(root) {
        return Err("save destination is outside the authorized workspace".into());
    }
    let target = parent.join(name);
    readable(&target)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    tmp.as_file_mut()
        .write_all(content)
        .map_err(|error| error.to_string())?;
    tmp.as_file_mut()
        .sync_all()
        .map_err(|error| error.to_string())?;
    tmp.persist_noclobber(&target)
        .map_err(|error| error.error.to_string())?;
    Ok(target)
}

#[tauri::command]
#[specta::specta]
pub async fn fs_canonicalize(
    path: String,
    workspace: Option<WorkspaceEnv>,
    local_only: Option<bool>,
) -> Result<String, String> {
    validate_link_path(&path, local_only)?;
    blocking(move || {
        let workspace = WorkspaceEnv::from_option(workspace);
        // A link the user clicked must be a file on this machine: on every
        // platform, not only where the local branch below is compiled.
        if local_only == Some(true) && matches!(workspace, WorkspaceEnv::Ssh { .. }) {
            return Err(tyller_workspace_core::env::not_on_this_machine().to_string());
        }
        if workspace.is_ssh() {
            return backend_for(&workspace).canonicalize(&path).map_err(|e| e.to_string());
        }
        #[cfg(windows)]
        if local_only == Some(true) {
            let canon =
                super::local_file::canonicalize(&super::local_file::open(&path, &workspace)?)?;
            return match &workspace {
                WorkspaceEnv::Wsl { distro } => canonical_wsl_path(&canon, distro),
                WorkspaceEnv::Local => Ok(canon),
                WorkspaceEnv::Ssh { .. } => Err("SSH paths are not local files".into()),
            };
        }
        let p = resolve_path(&path, &workspace);
        let canon = std::fs::canonicalize(&p).map_err(|e| e.to_string())?;
        let canon = super::to_canon(&canon);
        #[cfg(windows)]
        if let WorkspaceEnv::Wsl { distro } = &workspace {
            return canonical_wsl_path(&canon, distro);
        }
        Ok(canon)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fs_stat(
    path: String,
    workspace: Option<WorkspaceEnv>,
    local_only: Option<bool>,
) -> Result<FileStat, String> {
    validate_link_path(&path, local_only)?;
    blocking(move || {
        #[cfg(windows)]
        if local_only == Some(true) {
            let file = super::local_file::open(&path, &WorkspaceEnv::from_option(workspace))?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() && !meta.is_dir() {
                return Err("only regular files and directories can be opened".into());
            }
            return Ok(FileStat {
                size: meta.len(),
                mtime: mtime_millis(&meta),
                kind: if meta.is_dir() {
                    StatKind::Dir
                } else {
                    StatKind::File
                },
            });
        }
        stat_path(path, workspace)
    })
    .await
}

#[cfg(any(windows, test))]
pub(crate) fn canonical_wsl_path(path: &str, distro: &str) -> Result<String, String> {
    for host in ["wsl.localhost", "wsl$"] {
        let prefix = format!("//{host}/{distro}");
        if path
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
        {
            let tail = &path[prefix.len()..];
            if tail.is_empty() {
                return Ok("/".into());
            }
            if tail.starts_with('/') {
                return Ok(tail.into());
            }
        }
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":/" {
        return Ok(format!(
            "/mnt/{}/{}",
            (bytes[0] as char).to_ascii_lowercase(),
            &path[3..]
        ));
    }
    Err("canonical path is outside the workspace's WSL namespace".into())
}

fn validate_link_path(path: &str, local_only: Option<bool>) -> Result<(), String> {
    if local_only == Some(true)
        && path
            .as_bytes()
            .get(..2)
            .is_some_and(|prefix| prefix.iter().all(|byte| matches!(byte, b'/' | b'\\')))
    {
        return Err("network and device paths are not local file links".into());
    }
    Ok(())
}

fn stat_path(path: String, workspace: Option<WorkspaceEnv>) -> Result<FileStat, String> {
    let workspace = WorkspaceEnv::from_option(workspace);
    if workspace.is_ssh() {
        use tyller_workspace_core::workspace::EntryKind;
        let ws = backend_for(&workspace);
        let meta = ws.metadata(&path).map_err(|e| e.to_string())?;
        if meta.kind != EntryKind::File && meta.kind != EntryKind::Dir { return Err("only regular files and directories can be opened".into()); }
        let kind = if ws.symlink_metadata(&path).is_ok_and(|m| m.kind == EntryKind::Symlink) { StatKind::Symlink } else if meta.kind == EntryKind::Dir { StatKind::Dir } else { StatKind::File };
        return Ok(FileStat { size: meta.len, mtime: meta.mtime_ms, kind });
    }
    let p = resolve_path(&path, &workspace);
    let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
    if !meta.is_file() && !meta.is_dir() {
        return Err("only regular files and directories can be opened".into());
    }
    // fs::metadata follows symlinks, so the link check needs symlink_metadata.
    let kind = if std::fs::symlink_metadata(&p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        StatKind::Symlink
    } else if meta.is_dir() {
        StatKind::Dir
    } else {
        StatKind::File
    };
    Ok(FileStat {
        size: meta.len(),
        mtime: mtime_millis(&meta),
        kind,
    })
}

#[cfg(test)]
#[path = "tests/editor_save.rs"]
mod editor_save_tests;

#[cfg(test)]
#[path = "tests/file.rs"]
mod tests;

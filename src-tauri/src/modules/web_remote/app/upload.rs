//! Upload sessions for the web app: staging folders, chunks, finish, abort.
//!
//! A browser never writes into the destination. Each upload lands in a
//! host-side staging folder, `<app cache>/web-uploads/<uploadId>/`, and
//! `finish` hands every top-level entry to `Workspace::import` once. A folder
//! therefore appears all at once, a name clash becomes "name copy", and an SSH
//! workspace works unchanged (the copy is the backend's own, over SSH).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::modules::fs::index::FileIndexState;
use crate::modules::fs::mutate::resolve_authorized_root;
use crate::modules::fs::upload_path::{checked_relative, staging_join}; // exists in Solid
use crate::modules::workspace::{backend_for, WorkspaceEnv, WorkspaceRegistry};

mod chunks;
mod ending;
mod routes;

pub(crate) use routes::*;

pub const MAX_UPLOAD_TOTAL_BYTES: u64 = 10 * 1024 * 1024 * 1024;
pub const MAX_UPLOAD_FILES: usize = 50_000;
pub const UPLOAD_CHUNK_BYTES: usize = 8 * 1024 * 1024;

/// A batch (several files in one request) has at most this many files.
pub const MAX_BATCH_FILES: usize = 512;
pub const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Staging must keep this much room free beyond the upload itself.
pub const STAGING_FREE_MARGIN: u64 = 64 * 1024 * 1024;

/// What the host needs from the app around an upload: the authorized-root
/// check and the explorer's change notification. A trait object, so the HTTP
/// layer and its tests never hold a Tauri app handle.
pub trait TransferHost: Send + Sync {
    fn resolve_root(&self, workspace: &WorkspaceEnv, dest_dir: &str) -> Result<String, String>;
    fn note_changed(&self, workspace: &WorkspaceEnv, path: &str);
}

pub struct AppTransferHost(pub tauri::AppHandle);

impl TransferHost for AppTransferHost {
    fn resolve_root(&self, workspace: &WorkspaceEnv, dest_dir: &str) -> Result<String, String> {
        use tauri::Manager;
        let ws = backend_for(workspace);
        let registry = self.0.state::<WorkspaceRegistry>();
        resolve_authorized_root(&*ws, dest_dir, &registry)
    }

    fn note_changed(&self, _workspace: &WorkspaceEnv, path: &str) {
        use tauri::Manager;
        let index = self.0.state::<FileIndexState>();
        index.note_change(path);
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Conflict {
    /// "name copy", "name copy 2"… (the default).
    Rename,
    /// Refuse a clash, so the browser can ask.
    Fail,
}

fn default_conflict() -> Conflict {
    Conflict::Rename
}

/// Who began an upload. Every later request must match the device, and a
/// session end drops its uploads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub device: String,
    pub session: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BeginFile {
    pub path: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginRequest {
    pub session: String,
    pub dest_dir: String,
    /// Local when left out, as for every other command.
    #[serde(default)]
    pub workspace: WorkspaceEnv,
    #[serde(default = "default_conflict")]
    pub conflict: Conflict,
    pub files: Vec<BeginFile>,
    #[serde(default)]
    pub dirs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Begun {
    #[serde(rename = "uploadId")]
    pub upload_id: String,
    #[serde(rename = "chunkSize")]
    pub chunk_size: usize,
    #[serde(rename = "batchMaxFiles")]
    pub batch_max_files: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportedEntry {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadError {
    BadRequest(String),
    Forbidden(String),
    NotFound,
    Conflict {
        received: u64,
    },
    /// A batch names a file that is mid-write or partially received.
    BatchConflict {
        files: Vec<BatchFileResult>,
    },
    TooLarge(String),
    NoSpace,
    Internal(String),
}

/// One file of a batch result: its index and the received byte count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BatchFileResult {
    pub index: usize,
    pub received: u64,
}

/// The outcome of `write_batch`: the per-file results, and whether every
/// listed file reached its declared size.
#[derive(Debug)]
pub enum BatchOutcome {
    /// Every listed file is complete.
    Complete(Vec<BatchFileResult>),
    /// A write failed partway; `files` records which completed.
    Partial(Vec<BatchFileResult>),
}

struct Staged {
    segments: Vec<String>,
    size: u64,
    received: u64,
    /// A chunk is being written outside the lock; another one for this file
    /// waits its turn (it gets a conflict and resumes).
    writing: bool,
}

struct Upload {
    device: String,
    dest_dir: String,
    workspace: WorkspaceEnv,
    conflict: Conflict,
    files: Vec<Staged>,
    dirs: Vec<Vec<String>>,
    staging_root: PathBuf,
    last_seen: Instant,
}

pub struct UploadState {
    /// `<app cache>/web-uploads`.
    base: PathBuf,
    host: Arc<dyn TransferHost>,
    uploads: Mutex<HashMap<String, Upload>>,
}

impl UploadState {
    pub fn new(base: PathBuf, host: Arc<dyn TransferHost>) -> Self {
        let _ = std::fs::create_dir_all(&base);
        Self {
            base,
            host,
            uploads: Mutex::new(HashMap::new()),
        }
    }

    /// Declares an upload: every path is checked, the limits and the staging
    /// free space are enforced, and the staging tree is created empty. Nothing
    /// is written outside it.
    pub fn begin(
        &self,
        request: BeginRequest,
        owner: Owner,
        now: Instant,
    ) -> Result<Begun, UploadError> {
        let windows_rules = cfg!(windows);
        let mut files = Vec::with_capacity(request.files.len());
        let mut file_paths: HashSet<String> = HashSet::new();
        let mut total: u64 = 0;
        for file in &request.files {
            let segments =
                checked_relative(&file.path, windows_rules).map_err(UploadError::BadRequest)?;
            let joined = segments.join("/");
            if !file_paths.insert(joined) {
                return Err(UploadError::BadRequest(format!(
                    "duplicate upload path: {}",
                    file.path
                )));
            }
            total = total
                .checked_add(file.size)
                .ok_or_else(|| UploadError::TooLarge("upload is too large".into()))?;
            files.push(Staged {
                segments,
                size: file.size,
                received: 0,
                writing: false,
            });
        }
        if files.len() > MAX_UPLOAD_FILES {
            return Err(UploadError::TooLarge(format!(
                "more than {MAX_UPLOAD_FILES} files"
            )));
        }
        if total > MAX_UPLOAD_TOTAL_BYTES {
            return Err(UploadError::TooLarge(format!(
                "more than {MAX_UPLOAD_TOTAL_BYTES} bytes"
            )));
        }

        let mut dirs = Vec::with_capacity(request.dirs.len());
        let mut dir_paths: HashSet<String> = HashSet::new();
        for dir in &request.dirs {
            let segments = checked_relative(dir, windows_rules).map_err(UploadError::BadRequest)?;
            let joined = segments.join("/");
            if dir_paths.insert(joined) {
                dirs.push(segments);
            }
        }
        if files.is_empty() && dirs.is_empty() {
            return Err(UploadError::BadRequest("nothing to upload".into()));
        }
        // A file may not also be a folder: its path cannot be a declared
        // folder, nor the parent of another entry.
        for dir in dir_paths.iter() {
            if file_paths.contains(dir) {
                return Err(UploadError::BadRequest(format!(
                    "path is both a file and a folder: {dir}"
                )));
            }
        }
        for file in file_paths.iter() {
            let segments: Vec<&str> = file.split('/').collect();
            for end in 1..segments.len() {
                let prefix = segments[..end].join("/");
                if file_paths.contains(&prefix) {
                    return Err(UploadError::BadRequest(format!(
                        "path is both a file and a folder: {prefix}"
                    )));
                }
            }
        }

        let dest_dir = self
            .host
            .resolve_root(&request.workspace, &request.dest_dir)
            .map_err(UploadError::Forbidden)?;

        let free = free_space(&self.base).unwrap_or(0);
        if free < total.saturating_add(STAGING_FREE_MARGIN) {
            return Err(UploadError::NoSpace);
        }

        let upload_id = random_id();
        let staging_root = self.base.join(&upload_id);
        let built = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&staging_root)?;
            for dir in &dirs {
                std::fs::create_dir_all(staging_join(&staging_root, dir))?;
            }
            for file in &files {
                let path = staging_join(&staging_root, &file.segments);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::File::create(&path)?;
            }
            Ok(())
        })();
        if let Err(error) = built {
            let _ = std::fs::remove_dir_all(&staging_root);
            return Err(UploadError::Internal(error.to_string()));
        }

        self.uploads.lock().unwrap().insert(
            upload_id.clone(),
            Upload {
                device: owner.device,
                dest_dir,
                workspace: request.workspace,
                conflict: request.conflict,
                files,
                dirs,
                staging_root,
                last_seen: now,
            },
        );
        Ok(Begun {
            upload_id,
            chunk_size: UPLOAD_CHUNK_BYTES,
            batch_max_files: MAX_BATCH_FILES,
        })
    }

    /// The devices with an upload in flight, for the app-grant sweep.
    pub fn devices(&self) -> Vec<String> {
        let guard = self.uploads.lock().unwrap();
        let mut devices: Vec<String> = guard.values().map(|upload| upload.device.clone()).collect();
        devices.sort();
        devices.dedup();
        devices
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.uploads.lock().unwrap().len()
    }

}

// ── HTTP ───────────────────────────────────────────────────────────────

use crate::modules::web_remote::server::ReqBody;
use http_body_util::{BodyExt, Limited};
use hyper::{Method, Request, Response, StatusCode};

use super::invoke::authorize_app_request;
use super::policy::CommandClass;
use crate::modules::web_remote::server::{full, json, same_client, secure, text, Body, Deps};

fn join_workspace_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn random_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        // No randomness means no safe ids; a timestamp is still unguessable
        // enough within one process, and the id is bound to its device.
        return format!("{:x}-{}", std::process::id(), unique_seq());
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unique_seq() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Free bytes on the disk holding `path`.
#[cfg(unix)]
fn free_space(path: &Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has NUL"))?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(windows)]
fn free_space(path: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(free)
}

#[cfg(test)]
mod http_tests;

#[cfg(test)]
mod tests;

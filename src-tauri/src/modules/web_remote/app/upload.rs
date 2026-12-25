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

/// One file of a batch plan: where its bytes sit in the request body,
/// and whether the file still needs them written (already complete
/// files are skipped, so a retried batch rewrites nothing).
struct BatchFilePlan {
    index: usize,
    path: PathBuf,
    start: usize,
    len: usize,
    write: bool,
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

    /// Appends one chunk at the offset the host is waiting for. Any other
    /// offset is a conflict carrying the acknowledged size, so a retry or a
    /// duplicate resumes instead of corrupting the file.
    pub fn write_chunk(
        &self,
        upload_id: &str,
        device: &str,
        file_index: usize,
        offset: u64,
        bytes: &[u8],
        now: Instant,
    ) -> Result<u64, UploadError> {
        // Check and claim the file under the lock, write outside it: an 8 MiB
        // write and fsync must not hold up every other upload.
        let (path, end, size_reached) = {
            let mut guard = self.uploads.lock().unwrap();
            let upload = guard
                .get_mut(upload_id)
                .filter(|upload| upload.device == device)
                .ok_or(UploadError::NotFound)?;
            let staging_root = upload.staging_root.clone();
            upload.last_seen = now;
            let file = upload
                .files
                .get_mut(file_index)
                .ok_or_else(|| UploadError::BadRequest("no such file in this upload".into()))?;
            if file.writing || offset != file.received {
                return Err(UploadError::Conflict {
                    received: file.received,
                });
            }
            let end = offset
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| UploadError::TooLarge("chunk is too large".into()))?;
            if end > file.size {
                return Err(UploadError::TooLarge(
                    "chunk runs past the declared file size".into(),
                ));
            }
            file.writing = true;
            (
                staging_join(&staging_root, &file.segments),
                end,
                end == file.size,
            )
        };
        // Positioned, not appended: bytes a failed write left past `offset`
        // are cut off first, so a retry can never corrupt the file.
        let write = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|mut target| {
                target.set_len(offset)?;
                target.seek(std::io::SeekFrom::Start(offset))?;
                target.write_all(bytes)?;
                if size_reached {
                    target.sync_all()?;
                }
                Ok(())
            });
        let mut guard = self.uploads.lock().unwrap();
        // An abort or sweep while writing removed the upload: nothing to keep.
        let file = guard
            .get_mut(upload_id)
            .and_then(|upload| upload.files.get_mut(file_index))
            .ok_or(UploadError::NotFound)?;
        file.writing = false;
        if let Err(error) = write {
            return Err(UploadError::Internal(error.to_string()));
        }
        file.received = end;
        Ok(end)
    }

    /// Writes the files named by `indices` in one request: the body is
    /// their bytes concatenated in the listed order. Already complete
    /// files are skipped, so a retried batch rewrites nothing.
    ///
    /// A file is written whole outside the lock (cut back to offset 0,
    /// seek there, write). No fsync is done here: `finish` imports the
    /// staging files by copying them out (`import_item` ->
    /// `copy_recursive`), so syncing the staging files would not protect
    /// the imported files, and a host crash loses the upload anyway.
    pub fn write_batch(
        &self,
        upload_id: &str,
        device: &str,
        indices: &[usize],
        bytes: &[u8],
        now: Instant,
    ) -> Result<BatchOutcome, UploadError> {
        // Check the manifest and claim the files under the lock; the
        // writes happen outside it.
        let plan = {
            let mut guard = self.uploads.lock().unwrap();
            let upload = guard
                .get_mut(upload_id)
                .filter(|upload| upload.device == device)
                .ok_or(UploadError::NotFound)?;
            upload.last_seen = now;
            if indices.is_empty() {
                return Err(UploadError::BadRequest(
                    "a batch needs at least one file index".into(),
                ));
            }
            if indices.len() > MAX_BATCH_FILES {
                return Err(UploadError::TooLarge(format!(
                    "a batch has at most {MAX_BATCH_FILES} files"
                )));
            }
            for pair in indices.windows(2) {
                if pair[1] <= pair[0] {
                    return Err(UploadError::BadRequest(
                        "batch indices must be strictly ascending".into(),
                    ));
                }
            }
            for &index in indices {
                if index >= upload.files.len() {
                    return Err(UploadError::BadRequest(format!(
                        "no such file in this upload: {index}"
                    )));
                }
            }
            // The body is the concatenation of the listed files' bytes,
            // so its length is the sum of their declared sizes.
            let mut total: u64 = 0;
            for &index in indices {
                total = total
                    .checked_add(upload.files[index].size)
                    .ok_or_else(|| UploadError::TooLarge("batch is too large".into()))?;
            }
            if total > UPLOAD_CHUNK_BYTES as u64 {
                return Err(UploadError::TooLarge(format!(
                    "a batch is at most {UPLOAD_CHUNK_BYTES} bytes"
                )));
            }
            if total != bytes.len() as u64 {
                return Err(UploadError::BadRequest(format!(
                    "batch body is {} bytes but the files declare {total}",
                    bytes.len()
                )));
            }
            // Every listed file is untouched or complete, and none is
            // being written: a batch is refused as a whole, before any
            // write.
            let mut conflicts: Vec<BatchFileResult> = Vec::new();
            for &index in indices {
                let file = &upload.files[index];
                if file.writing || (file.received != 0 && file.received != file.size) {
                    conflicts.push(BatchFileResult {
                        index,
                        received: file.received,
                    });
                }
            }
            if !conflicts.is_empty() {
                return Err(UploadError::BatchConflict { files: conflicts });
            }
            // Byte ranges from the declared sizes; a complete file is
            // skipped, its bytes in the body are ignored.
            let staging_root = upload.staging_root.clone();
            let mut plan = Vec::with_capacity(indices.len());
            let mut cursor: usize = 0;
            for &index in indices {
                let file = &upload.files[index];
                let len = file.size as usize;
                let write = file.received == 0 && len > 0;
                plan.push(BatchFilePlan {
                    index,
                    path: staging_join(&staging_root, &file.segments),
                    start: cursor,
                    len,
                    write,
                });
                cursor += len;
            }
            // Claim the files that still need their bytes.
            for file in plan.iter().filter(|file| file.write) {
                upload.files[file.index].writing = true;
            }
            plan
        };
        // Write the claimed files outside the lock, each whole: cut the
        // file back to offset 0, seek there, then write the slice.
        let mut written: Vec<bool> = Vec::with_capacity(plan.len());
        for file in &plan {
            if !file.write {
                // Already complete; nothing to write.
                written.push(true);
                continue;
            }
            let slice = &bytes[file.start..file.start + file.len];
            let write = std::fs::OpenOptions::new()
                .write(true)
                .open(&file.path)
                .and_then(|mut target| {
                    target.set_len(0)?;
                    target.seek(std::io::SeekFrom::Start(0))?;
                    target.write_all(slice)?;
                    Ok(())
                });
            written.push(write.is_ok());
        }
        // Record the writes under the lock: a failed write clears the
        // claim and leaves the file at offset 0.
        {
            let mut guard = self.uploads.lock().unwrap();
            // An abort or sweep while writing removed the upload.
            let upload = guard.get_mut(upload_id).ok_or(UploadError::NotFound)?;
            for (file, ok) in plan.iter().zip(written.iter()) {
                if let Some(target) = upload.files.get_mut(file.index) {
                    target.writing = false;
                    if *ok {
                        target.received = target.size;
                    }
                }
            }
        }
        let files: Vec<BatchFileResult> = plan
            .iter()
            .zip(written.iter())
            .map(|(file, ok)| BatchFileResult {
                index: file.index,
                received: if !file.write || *ok {
                    file.len as u64
                } else {
                    0
                },
            })
            .collect();
        let complete = files
            .iter()
            .zip(&plan)
            .all(|(result, file)| result.received == file.len as u64);
        Ok(if complete {
            BatchOutcome::Complete(files)
        } else {
            BatchOutcome::Partial(files)
        })
    }

    /// Imports every top-level staged entry into the destination, then removes
    /// the staging folder. Every file must be complete first.
    pub fn finish(&self, upload_id: &str, device: &str) -> Result<Vec<ImportedEntry>, UploadError> {
        let upload = {
            let mut guard = self.uploads.lock().unwrap();
            match guard.get(upload_id) {
                Some(upload) if upload.device == device => guard.remove(upload_id).unwrap(),
                _ => return Err(UploadError::NotFound),
            }
        };
        let incomplete: Vec<String> = upload
            .files
            .iter()
            .filter(|file| file.received != file.size)
            .map(|file| file.segments.join("/"))
            .collect();
        if !incomplete.is_empty() {
            self.uploads
                .lock()
                .unwrap()
                .insert(upload_id.to_string(), upload);
            return Err(UploadError::BadRequest(format!(
                "upload is incomplete: {}",
                incomplete.join(", ")
            )));
        }

        let dest_dir = match self.host.resolve_root(&upload.workspace, &upload.dest_dir) {
            Ok(dest) => dest,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&upload.staging_root);
                return Err(UploadError::Forbidden(error));
            }
        };
        let mut tops: BTreeSet<String> = BTreeSet::new();
        for file in &upload.files {
            if let Some(first) = file.segments.first() {
                tops.insert(first.clone());
            }
        }
        for dir in &upload.dirs {
            if let Some(first) = dir.first() {
                tops.insert(first.clone());
            }
        }

        let ws = backend_for(&upload.workspace);
        let rename = upload.conflict == Conflict::Rename;
        let mut entries = Vec::with_capacity(tops.len());
        for top in tops {
            let source = upload.staging_root.join(&top);
            match ws.import(&source, &dest_dir, rename) {
                Ok(name) => {
                    let path = join_workspace_path(&dest_dir, &name);
                    self.host.note_changed(&upload.workspace, &path);
                    entries.push(ImportedEntry { name, path });
                }
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&upload.staging_root);
                    return Err(UploadError::Internal(error.to_string()));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&upload.staging_root);
        Ok(entries)
    }

    /// Removes an upload and its staging folder.
    pub fn abort(&self, upload_id: &str, device: &str) -> Result<(), UploadError> {
        let upload = {
            let mut guard = self.uploads.lock().unwrap();
            match guard.get(upload_id) {
                Some(upload) if upload.device == device => guard.remove(upload_id).unwrap(),
                _ => return Err(UploadError::NotFound),
            }
        };
        let _ = std::fs::remove_dir_all(&upload.staging_root);
        Ok(())
    }

    /// Removes every upload of a device, e.g. when its `app` grant is revoked.
    pub fn abort_device(&self, device: &str) {
        let removed: Vec<Upload> = {
            let mut guard = self.uploads.lock().unwrap();
            let ids: Vec<String> = guard
                .iter()
                .filter(|(_, upload)| upload.device == device)
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter().filter_map(|id| guard.remove(&id)).collect()
        };
        for upload in removed {
            let _ = std::fs::remove_dir_all(&upload.staging_root);
        }
    }

    /// Drops uploads idle past the timeout (and any session `keep` refuses).
    /// Drops uploads idle for `UPLOAD_IDLE_TIMEOUT`. An upload belongs to its
    /// device, not to the page that began it: a second /app tab replaces the
    /// device's page session, and that must not cancel a running upload.
    /// A device losing its `app` grant is handled by the caller.
    pub fn sweep(&self, now: Instant) {
        let removed: Vec<Upload> = {
            let mut guard = self.uploads.lock().unwrap();
            let ids: Vec<String> = guard
                .iter()
                .filter(|(_, upload)| {
                    now.saturating_duration_since(upload.last_seen) >= UPLOAD_IDLE_TIMEOUT
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter().filter_map(|id| guard.remove(&id)).collect()
        };
        for upload in removed {
            let _ = std::fs::remove_dir_all(&upload.staging_root);
        }
    }

    /// Every upload and every leftover staging folder, on listener start and
    /// stop (a previous run may have left folders behind).
    pub fn clear_all(&self) {
        let removed: Vec<Upload> = {
            let mut guard = self.uploads.lock().unwrap();
            guard.drain().map(|(_, upload)| upload).collect()
        };
        for upload in removed {
            let _ = std::fs::remove_dir_all(&upload.staging_root);
        }
        if let Ok(dir) = std::fs::read_dir(&self.base) {
            for entry in dir.flatten() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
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

const MAX_BEGIN_BYTES: usize = 1024 * 1024;

/// `POST /api/app/upload`, `PUT /api/app/upload/<id>?file=&offset=`,
/// `PUT /api/app/upload/<id>/batch?files=…`, `POST /api/app/upload/<id>/finish`,
/// `DELETE /api/app/upload/<id>`.
pub(crate) async fn handle(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    if let Some(refusal) = same_client(request.headers()) {
        return refusal;
    }
    let Some(transfers) = &deps.transfers else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Transfers are unavailable.",
        ));
    };
    let caller = match authorize_app_request(deps, &request, CommandClass::Write) {
        Ok(caller) => caller,
        Err(response) => return *response,
    };
    if let Err(response) = transfers.admit(&caller.id) {
        return *response;
    }
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let route = match (method.clone(), path.as_str()) {
        (Method::POST, "/api/app/upload") => Route::Begin,
        (Method::PUT, _) => match upload_batch_id_from(&path) {
            Some(id) => Route::Batch(id.to_string()),
            None => match upload_id_from(&path) {
                Some(id) => Route::Chunk(id.to_string()),
                None => return secure(text(StatusCode::NOT_FOUND, "Not found.")),
            },
        },
        (Method::POST, _) => match upload_id_from(&path) {
            Some(id) if path.ends_with("/finish") => Route::Finish(id.to_string()),
            _ => return secure(text(StatusCode::NOT_FOUND, "Not found.")),
        },
        (Method::DELETE, _) => match upload_id_from(&path) {
            Some(id) => Route::Abort(id.to_string()),
            None => return secure(text(StatusCode::NOT_FOUND, "Not found.")),
        },
        _ => {
            return secure(text(
                StatusCode::METHOD_NOT_ALLOWED,
                "Unsupported transfer request.",
            ))
        }
    };

    match route {
        Route::Begin => begin(deps, transfers, request, &caller.id).await,
        Route::Chunk(id) => chunk(transfers, request, &caller.id, &id).await,
        Route::Batch(id) => batch(transfers, request, &caller.id, &id).await,
        Route::Finish(id) => {
            // The import copies the whole tree (over SSH for a server
            // workspace): never on the server's async threads.
            let uploads = Arc::clone(&transfers.uploads);
            let device = caller.id.clone();
            match on_worker(move || uploads.finish(&id, &device)).await {
                Ok(entries) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "entries": entries }),
                )),
                Err(error) => refuse(error),
            }
        }
        Route::Abort(id) => {
            let uploads = Arc::clone(&transfers.uploads);
            let device = caller.id.clone();
            let aborted = on_worker(move || uploads.abort(&id, &device)).await;
            match aborted {
                Ok(()) => secure(
                    Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .body(full(Vec::new()))
                        .unwrap(),
                ),
                Err(error) => refuse(error),
            }
        }
    }
}

enum Route {
    Begin,
    Chunk(String),
    Batch(String),
    Finish(String),
    Abort(String),
}

/// `/api/app/upload/<id>` and `/api/app/upload/<id>/finish` both name an id.
fn upload_id_from(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/api/app/upload/")?;
    let id = rest.split('/').next()?;
    if id.is_empty() {
        return None;
    }
    Some(id)
}

/// `/api/app/upload/<id>/batch` names an id; the indices are in the query.
fn upload_batch_id_from(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/api/app/upload/")?;
    let (id, tail) = rest.split_once('/')?;
    if tail != "batch" || id.is_empty() {
        return None;
    }
    Some(id)
}

async fn begin(
    deps: &Deps,
    transfers: &Arc<super::transfers::Transfers>,
    request: Request<ReqBody>,
    device: &str,
) -> Response<Body> {
    let Some(relay) = &deps.relay else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ));
    };
    let bytes = match read_limited(request.into_body(), MAX_BEGIN_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let Ok(request) = serde_json::from_slice::<BeginRequest>(&bytes) else {
        return secure(text(StatusCode::BAD_REQUEST, "Invalid upload request."));
    };
    if relay.lookup(&request.session, device).is_none() {
        return secure(text(StatusCode::NOT_FOUND, "Session not found."));
    }
    let owner = Owner {
        device: device.to_string(),
        session: request.session.clone(),
    };
    let uploads = Arc::clone(&transfers.uploads);
    match on_worker(move || uploads.begin(request, owner, Instant::now())).await {
        Ok(begun) => secure(json(StatusCode::OK, &begun)),
        Err(error) => refuse(error),
    }
}

async fn chunk(
    transfers: &super::transfers::Transfers,
    request: Request<ReqBody>,
    device: &str,
    upload_id: &str,
) -> Response<Body> {
    let query = request.uri().query().unwrap_or_default();
    let Some(file_index) = query_param(query, "file").and_then(|v| v.parse::<usize>().ok()) else {
        return secure(text(StatusCode::BAD_REQUEST, "Missing chunk file index."));
    };
    let Some(offset) = query_param(query, "offset").and_then(|v| v.parse::<u64>().ok()) else {
        return secure(text(StatusCode::BAD_REQUEST, "Missing chunk offset."));
    };
    let bytes = match read_limited(request.into_body(), UPLOAD_CHUNK_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let uploads = Arc::clone(&transfers.uploads);
    let (upload_id, device) = (upload_id.to_string(), device.to_string());
    match on_worker(move || {
        uploads.write_chunk(
            &upload_id,
            &device,
            file_index,
            offset,
            &bytes,
            Instant::now(),
        )
    })
    .await
    {
        Ok(received) => secure(json(
            StatusCode::OK,
            &serde_json::json!({ "received": received }),
        )),
        Err(error) => refuse(error),
    }
}

async fn batch(
    transfers: &super::transfers::Transfers,
    request: Request<ReqBody>,
    device: &str,
    upload_id: &str,
) -> Response<Body> {
    let query = request.uri().query().unwrap_or_default();
    let Some(files) = query_param(query, "files") else {
        return secure(text(StatusCode::BAD_REQUEST, "Missing batch file indices."));
    };
    let Some(indices) = parse_index_list(files) else {
        return secure(text(StatusCode::BAD_REQUEST, "Invalid batch file indices."));
    };
    let bytes = match read_limited(request.into_body(), UPLOAD_CHUNK_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let uploads = Arc::clone(&transfers.uploads);
    let (upload_id, device) = (upload_id.to_string(), device.to_string());
    match on_worker(move || {
        uploads.write_batch(&upload_id, &device, &indices, &bytes, Instant::now())
    })
    .await
    {
        Ok(BatchOutcome::Complete(files)) => {
            secure(json(StatusCode::OK, &serde_json::json!({ "files": files })))
        }
        Ok(BatchOutcome::Partial(files)) => secure(json(
            StatusCode::INTERNAL_SERVER_ERROR,
            &serde_json::json!({ "files": files }),
        )),
        Err(error) => refuse(error),
    }
}

/// `files=0,1,2` → `[0, 1, 2]`; any empty or non-numeric part is refused.
fn parse_index_list(value: &str) -> Option<Vec<usize>> {
    if value.is_empty() {
        return None;
    }
    let mut indices = Vec::new();
    for part in value.split(',') {
        indices.push(part.parse::<usize>().ok()?);
    }
    Some(indices)
}

/// Runs upload work (file writes, fsync, the import) on a blocking worker:
/// on the server's async threads it would stall every other request,
/// terminal output included.
async fn on_worker<T, F>(work: F) -> Result<T, UploadError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, UploadError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(UploadError::Internal(error.to_string())))
}

fn query_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if key == name {
            Some(value)
        } else {
            None
        }
    })
}

async fn read_limited(body: ReqBody, limit: usize) -> Result<Vec<u8>, Box<Response<Body>>> {
    match Limited::new(body, limit).collect().await {
        Ok(collected) => Ok(collected.to_bytes().to_vec()),
        Err(_) => Err(Box::new(secure(text(
            StatusCode::PAYLOAD_TOO_LARGE,
            "That request body is too large.",
        )))),
    }
}

fn refuse(error: UploadError) -> Response<Body> {
    match error {
        UploadError::BadRequest(message) => secure(text(StatusCode::BAD_REQUEST, &message)),
        UploadError::Forbidden(message) => secure(text(StatusCode::FORBIDDEN, &message)),
        UploadError::NotFound => secure(text(StatusCode::NOT_FOUND, "Upload not found.")),
        UploadError::Conflict { received } => secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({ "received": received }),
        )),
        UploadError::BatchConflict { files } => secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({ "files": files }),
        )),
        UploadError::TooLarge(message) => secure(text(StatusCode::PAYLOAD_TOO_LARGE, &message)),
        UploadError::NoSpace => secure(text(
            StatusCode::INSUFFICIENT_STORAGE,
            "Not enough free space for this upload.",
        )),
        UploadError::Internal(message) => {
            log::warn!("web upload failed: {message}");
            secure(text(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The upload failed.",
            ))
        }
    }
}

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
mod http_tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    use tokio::sync::watch;

    use super::super::audit::RateLimiter;
    use super::super::transfers::Transfers;
    use super::*;
    use crate::modules::web_remote::app::sessions::{
        InvokeRequestBody, InvokeResult, RelayHost, SessionManager, MAX_APP_TABS_HTTP,
    };
    use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, Deps, TabEvents};
    use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
    use crate::modules::web_remote::tabs::TabRegistry;

    struct NoAssets;
    impl Assets for NoAssets {
        fn read(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    struct NoPtys;
    impl PtySessions for NoPtys {
        fn terminal(
            &self,
            _: u32,
        ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
            None
        }
    }

    struct NoEvents;
    impl TabEvents for NoEvents {
        fn open(&self, _: &str, _: &str) -> Option<u32> {
            None
        }
        fn close(&self, _: u32) -> bool {
            false
        }
    }

    struct FakeRelay;
    impl RelayHost for FakeRelay {
        fn open_relay<'a>(
            &'a self,
            _: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn close_relay(&self, _: &str) {}

        fn invoke<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            _: InvokeRequestBody,
            _: Vec<(String, String)>,
            _: u32,
            _: u32,
        ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
            Box::pin(async { Err("not used".into()) })
        }
    }

    struct TestHost {
        registry: WorkspaceRegistry,
        notes: Mutex<Vec<String>>,
    }

    impl TransferHost for TestHost {
        fn resolve_root(&self, workspace: &WorkspaceEnv, dest_dir: &str) -> Result<String, String> {
            let ws = backend_for(workspace);
            resolve_authorized_root(&*ws, dest_dir, &self.registry)
        }

        fn note_changed(&self, _: &WorkspaceEnv, path: &str) {
            self.notes.lock().unwrap().push(path.to_string());
        }
    }

    struct Harness {
        port: u16,
        token: String,
        session: String,
        _stop: watch::Sender<bool>,
        dest: tempfile::TempDir,
        staging: tempfile::TempDir,
        state: Arc<UploadState>,
        devices: Arc<DeviceStore>,
        rate_limit: Arc<RateLimiter>,
        transfers: Arc<Transfers>,
        _host: Arc<TestHost>,
    }

    async fn harness() -> Harness {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let (info, token) = devices.add("browser");
        assert!(devices.update(
            &info.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            }
        ));
        let relay = Arc::new(SessionManager::new(Arc::new(FakeRelay)));
        let session = relay
            .create_or_reuse(&info.id, None, None, MAX_APP_TABS_HTTP)
            .await
            .unwrap()
            .id;
        let dest = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir().unwrap();
        let host = Arc::new(TestHost {
            registry: WorkspaceRegistry::default(),
            notes: Mutex::new(Vec::new()),
        });
        host.registry.authorize(dest.path()).unwrap();
        let uploads = Arc::new(UploadState::new(
            staging.path().join("web-uploads"),
            host.clone(),
        ));
        let rate_limit = Arc::new(RateLimiter::default());
        let transfers = Arc::new(Transfers::new(
            uploads.clone(),
            Arc::new(super::super::download::DownloadGrants::default()),
        ));
        let deps = Deps {
            assets: Arc::new(NoAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices: devices.clone(),
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: Some(relay),
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: Some(rate_limit.clone()),
            transfers: Some(Arc::clone(&transfers)),
            access: Arc::new(crate::modules::web_remote::access::DenyAllAccess),
            documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        };
        let (stop, stopped) = watch::channel(false);
        tokio::spawn(accept_loop(listener, deps, stopped));
        Harness {
            port,
            token,
            session,
            _stop: stop,
            dest,
            staging,
            state: uploads,
            devices,
            rate_limit,
            transfers,
            _host: host,
        }
    }

    impl Harness {
        async fn call(
            &self,
            method: &str,
            path: &str,
            extra: &[(&str, &str)],
            body: &[u8],
        ) -> (u16, Vec<u8>) {
            self.call_with(method, path, &self.token, extra, body).await
        }

        async fn call_with(
            &self,
            method: &str,
            path: &str,
            token: &str,
            extra: &[(&str, &str)],
            body: &[u8],
        ) -> (u16, Vec<u8>) {
            let port = self.port;
            let mut headers: Vec<(String, String)> = vec![
                ("Host".into(), format!("localhost:{port}")),
                ("Origin".into(), format!("http://localhost:{port}")),
                ("X-Tyller-Remote".into(), "1".into()),
                ("Cookie".into(), format!("tyller_remote={token}")),
                ("Content-Length".into(), body.len().to_string()),
                ("Connection".into(), "close".into()),
            ];
            for (name, value) in extra {
                headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
                if !value.is_empty() {
                    headers.push((name.to_string(), value.to_string()));
                }
            }
            let head: String = headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}\r\n"))
                .collect();
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            stream
                .write_all(format!("{method} {path} HTTP/1.1\r\n{head}\r\n").as_bytes())
                .await
                .unwrap();
            stream.write_all(body).await.unwrap();
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.unwrap();
            let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let status: u16 = String::from_utf8_lossy(&raw[..split])
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            (status, raw[split + 4..].to_vec())
        }

        async fn begin(&self, files: &[(&str, u64)], dirs: &[&str]) -> (u16, serde_json::Value) {
            let body = serde_json::json!({
                "session": self.session,
                "destDir": self.dest.path().to_string_lossy(),
                "workspace": { "kind": "local" },
                "conflict": "rename",
                "files": files.iter().map(|(path, size)| serde_json::json!({
                    "path": path, "size": size
                })).collect::<Vec<_>>(),
                "dirs": dirs,
            });
            let (status, bytes) = self
                .call(
                    "POST",
                    "/api/app/upload",
                    &[],
                    serde_json::to_vec(&body).unwrap().as_slice(),
                )
                .await;
            let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            (status, value)
        }
    }

    #[tokio::test]
    async fn begin_two_chunks_and_finish_puts_the_bytes_on_disk() {
        let h = harness().await;
        let (status, begun) = h
            .begin(&[("hello.txt", 10), ("sub/inner.txt", 3)], &[])
            .await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap().to_string();
        assert_eq!(begun["chunkSize"], serde_json::json!(UPLOAD_CHUNK_BYTES));

        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &[],
                b"hello",
            )
            .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["received"],
            serde_json::json!(5)
        );
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=5"),
                &[],
                b"world",
            )
            .await;
        assert_eq!(status, 200);
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=1&offset=0"),
                &[],
                b"end",
            )
            .await;
        assert_eq!(status, 200);

        let (status, body) = h
            .call("POST", &format!("/api/app/upload/{id}/finish"), &[], b"")
            .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let finished: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(finished["entries"].as_array().unwrap().len(), 2);
        assert_eq!(
            std::fs::read(h.dest.path().join("hello.txt")).unwrap(),
            b"helloworld"
        );
        assert_eq!(
            std::fs::read(h.dest.path().join("sub/inner.txt")).unwrap(),
            b"end"
        );
        assert_eq!(h.state.len(), 0);
        assert_eq!(
            std::fs::read_dir(h.staging.path().join("web-uploads"))
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn a_wrong_offset_answers_409_with_the_acknowledged_size() {
        let h = harness().await;
        let (_, begun) = h.begin(&[("a.txt", 4)], &[]).await;
        let id = begun["uploadId"].as_str().unwrap();
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &[],
                b"ab",
            )
            .await;
        assert_eq!(status, 200);
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &[],
                b"ab",
            )
            .await;
        assert_eq!(status, 409, "{}", String::from_utf8_lossy(&body));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["received"],
            serde_json::json!(2)
        );
    }

    #[tokio::test]
    async fn every_upload_route_refuses_a_device_without_the_app_grant() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 1)], &[]).await;
        assert_eq!(status, 200);
        let id = begun["uploadId"].as_str().unwrap().to_string();

        let device = h.devices.list().into_iter().next().unwrap();
        assert!(h.devices.update(
            &device.id,
            Grant {
                input: false,
                tabs: false,
                app: false,
            }
        ));

        for (method, path, body) in [
            ("POST", "/api/app/upload".to_string(), b"{}".to_vec()),
            (
                "PUT",
                format!("/api/app/upload/{id}?file=0&offset=0"),
                b"x".to_vec(),
            ),
            (
                "PUT",
                format!("/api/app/upload/{id}/batch?files=0"),
                b"x".to_vec(),
            ),
            ("POST", format!("/api/app/upload/{id}/finish"), Vec::new()),
            ("DELETE", format!("/api/app/upload/{id}"), Vec::new()),
        ] {
            let (status, _) = h.call(method, &path, &[], &body).await;
            assert_eq!(status, 403, "{method} {path}");
        }
    }

    #[tokio::test]
    async fn a_missing_client_header_or_a_foreign_origin_is_refused() {
        let h = harness().await;
        let (_, begun) = h.begin(&[("a.txt", 1)], &[]).await;
        let id = begun["uploadId"].as_str().unwrap();
        for extra in [
            vec![("X-Tyller-Remote", "")],
            vec![("Origin", "http://evil.example")],
        ] {
            for path in [
                format!("/api/app/upload/{id}?file=0&offset=0"),
                format!("/api/app/upload/{id}/batch?files=0"),
            ] {
                let (status, _) = h.call("PUT", &path, &extra, b"x").await;
                assert_eq!(status, 403, "{extra:?} {path}");
            }
        }
    }

    #[tokio::test]
    async fn another_devices_upload_is_not_found() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 1)], &[]).await;
        assert_eq!(status, 200);
        let id = begun["uploadId"].as_str().unwrap().to_string();

        let (other, other_token) = h.devices.add("other");
        assert!(h.devices.update(
            &other.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            }
        ));

        let (status, _) = h
            .call_with(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &other_token,
                &[],
                b"x",
            )
            .await;
        assert_eq!(status, 404);
        let (status, _) = h
            .call_with(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0"),
                &other_token,
                &[],
                b"x",
            )
            .await;
        assert_eq!(status, 404);
        let (status, _) = h
            .call_with(
                "DELETE",
                &format!("/api/app/upload/{id}"),
                &other_token,
                &[],
                b"",
            )
            .await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn chunk_requests_never_touch_the_command_limiter() {
        let h = harness().await;
        // A booting page already used up this device's command budget.
        for _ in 0..super::super::audit::RATE_MAX_CALLS {
            assert!(h.rate_limit.check("dev-unused"));
        }
        // Fill the device's own command bucket.
        let device = h.devices.list().into_iter().next().unwrap();
        for _ in 0..super::super::audit::RATE_MAX_CALLS {
            assert!(h.rate_limit.check(&device.id));
        }
        // Uploads still work: they have their own budget.
        let (status, begun) = h.begin(&[("a.txt", 2), ("b.txt", 2)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap();
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &[],
                b"ab",
            )
            .await;
        assert_eq!(status, 200);
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=1"),
                &[],
                b"cd",
            )
            .await;
        assert_eq!(status, 200);

        // ...and the command limiter is still exactly as full as before.
        let invoke =
            serde_json::json!({ "session": h.session, "cmd": "pty_list_shells", "args": {} });
        let (status, _) = h
            .call(
                "POST",
                "/api/app/invoke",
                &[],
                serde_json::to_vec(&invoke).unwrap().as_slice(),
            )
            .await;
        assert_eq!(status, 429);
    }

    #[tokio::test]
    async fn a_batch_writes_several_files_and_finish_imports_them() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        assert_eq!(begun["batchMaxFiles"], serde_json::json!(MAX_BATCH_FILES));
        let id = begun["uploadId"].as_str().unwrap().to_string();
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0,1"),
                &[],
                b"helloend",
            )
            .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value["files"],
            serde_json::json!([
                { "index": 0, "received": 5 },
                { "index": 1, "received": 3 }
            ])
        );
        let (status, body) = h
            .call("POST", &format!("/api/app/upload/{id}/finish"), &[], b"")
            .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert_eq!(
            std::fs::read(h.dest.path().join("a.txt")).unwrap(),
            b"hello"
        );
        assert_eq!(std::fs::read(h.dest.path().join("b.txt")).unwrap(), b"end");
    }

    #[tokio::test]
    async fn a_batch_with_a_wrong_body_length_is_refused_and_writes_nothing() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap().to_string();
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0,1"),
                &[],
                b"hello",
            )
            .await;
        assert_eq!(status, 400, "{}", String::from_utf8_lossy(&body));
        let staged = h.staging.path().join("web-uploads").join(&id);
        assert_eq!(std::fs::metadata(staged.join("a.txt")).unwrap().len(), 0);
        assert_eq!(std::fs::metadata(staged.join("b.txt")).unwrap().len(), 0);
    }

    #[tokio::test]
    async fn a_batch_with_bad_indices_is_refused() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap().to_string();
        for files in ["1,0", "0,0", "5", "x", ""] {
            let (status, body) = h
                .call(
                    "PUT",
                    &format!("/api/app/upload/{id}/batch?files={files}"),
                    &[],
                    b"helloend",
                )
                .await;
            assert_eq!(status, 400, "{files}: {}", String::from_utf8_lossy(&body));
        }
        let too_many: Vec<String> = (0..=MAX_BATCH_FILES).map(|i| i.to_string()).collect();
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files={}", too_many.join(",")),
                &[],
                &[],
            )
            .await;
        assert_eq!(status, 413, "{}", String::from_utf8_lossy(&body));
    }

    #[tokio::test]
    async fn a_batch_with_a_partial_file_returns_409_with_the_file_list() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 4), ("b.txt", 4)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap().to_string();
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &[],
                b"ab",
            )
            .await;
        assert_eq!(status, 200);
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0,1"),
                &[],
                b"abcdefgh",
            )
            .await;
        assert_eq!(status, 409, "{}", String::from_utf8_lossy(&body));
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value["files"],
            serde_json::json!([{ "index": 0, "received": 2 }])
        );
    }

    #[tokio::test]
    async fn a_retried_batch_after_success_rewrites_nothing() {
        let h = harness().await;
        let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap().to_string();
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0,1"),
                &[],
                b"helloend",
            )
            .await;
        assert_eq!(status, 200);
        let staged = h.staging.path().join("web-uploads").join(&id);
        let before = std::fs::read(staged.join("a.txt")).unwrap();
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0,1"),
                &[],
                b"helloend",
            )
            .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["files"][0]["received"], serde_json::json!(5));
        assert_eq!(std::fs::read(staged.join("a.txt")).unwrap(), before);
        assert_eq!(std::fs::read(staged.join("b.txt")).unwrap(), b"end");
    }

    #[tokio::test]
    async fn a_batch_counts_as_one_request_on_the_transfer_limiter() {
        let h = harness().await;
        // Two transfer slots: begin uses one, the batch the other.
        let device = h.devices.list().into_iter().next().unwrap();
        for _ in 0..(super::super::transfers::TRANSFER_RATE_MAX_CALLS - 2) {
            assert!(h.transfers.rate.check(&device.id));
        }
        let (status, begun) = h.begin(&[("a.txt", 2)], &[]).await;
        assert_eq!(status, 200, "{begun}");
        let id = begun["uploadId"].as_str().unwrap().to_string();
        let (status, _) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files=0"),
                &[],
                b"ab",
            )
            .await;
        assert_eq!(status, 200);
        // The next transfer request is too busy.
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}?file=0&offset=0"),
                &[],
                b"a",
            )
            .await;
        assert_eq!(status, 429, "{}", String::from_utf8_lossy(&body));
    }

    #[tokio::test]
    async fn a_missing_session_is_refused_at_begin() {
        let h = harness().await;
        let body = serde_json::json!({
            "session": "not-a-session",
            "destDir": h.dest.path().to_string_lossy(),
            "workspace": { "kind": "local" },
            "files": [{ "path": "a.txt", "size": 1 }],
            "dirs": [],
        });
        let (status, _) = h
            .call(
                "POST",
                "/api/app/upload",
                &[],
                serde_json::to_vec(&body).unwrap().as_slice(),
            )
            .await;
        assert_eq!(status, 404);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::workspace::WorkspaceRegistry;
    use std::sync::Mutex;

    struct TestHost {
        registry: WorkspaceRegistry,
        notes: Mutex<Vec<String>>,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                registry: WorkspaceRegistry::default(),
                notes: Mutex::new(Vec::new()),
            }
        }

        fn authorize(&self, dir: &Path) {
            self.registry.authorize(dir).unwrap();
        }

        fn notes(&self) -> Vec<String> {
            self.notes.lock().unwrap().clone()
        }
    }

    impl TransferHost for TestHost {
        fn resolve_root(&self, workspace: &WorkspaceEnv, dest_dir: &str) -> Result<String, String> {
            let ws = backend_for(workspace);
            resolve_authorized_root(&*ws, dest_dir, &self.registry)
        }

        fn note_changed(&self, _workspace: &WorkspaceEnv, path: &str) {
            self.notes.lock().unwrap().push(path.to_string());
        }
    }

    struct Fixture {
        _staging: tempfile::TempDir,
        dest: tempfile::TempDir,
        host: Arc<TestHost>,
        state: UploadState,
    }

    fn fixture() -> Fixture {
        let staging = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let host = Arc::new(TestHost::new());
        host.authorize(dest.path());
        let state = UploadState::new(staging.path().join("web-uploads"), host.clone());
        Fixture {
            _staging: staging,
            dest,
            host,
            state,
        }
    }

    fn path_string(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn owner() -> Owner {
        Owner {
            device: "dev-1".into(),
            session: "sess-1".into(),
        }
    }

    fn begin_request(dest: &Path, files: &[(&str, u64)], dirs: &[&str]) -> BeginRequest {
        BeginRequest {
            session: "sess-1".into(),
            dest_dir: path_string(dest),
            workspace: WorkspaceEnv::Local,
            conflict: Conflict::Rename,
            files: files
                .iter()
                .map(|(path, size)| BeginFile {
                    path: (*path).into(),
                    size: *size,
                })
                .collect(),
            dirs: dirs.iter().map(|dir| (*dir).to_string()).collect(),
        }
    }

    #[test]
    fn two_files_and_an_empty_folder_land_after_finish() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(
                    fixture.dest.path(),
                    &[("a.txt", 3), ("nested/b.txt", 2)],
                    &["empty/deeper"],
                ),
                owner(),
                now,
            )
            .unwrap();
        assert_eq!(begun.chunk_size, UPLOAD_CHUNK_BYTES);

        let id = &begun.upload_id;
        fixture
            .state
            .write_chunk(id, "dev-1", 0, 0, b"abc", now)
            .unwrap();
        fixture
            .state
            .write_chunk(id, "dev-1", 1, 0, b"de", now)
            .unwrap();
        let entries = fixture.state.finish(id, "dev-1").unwrap();

        assert_eq!(
            std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
            b"abc"
        );
        assert_eq!(
            std::fs::read(fixture.dest.path().join("nested/b.txt")).unwrap(),
            b"de"
        );
        assert!(fixture.dest.path().join("empty/deeper").is_dir());
        assert_eq!(entries.len(), 3);
        assert_eq!(fixture.state.len(), 0);
        assert!(!stored_path_exists(&fixture, id));
        assert_eq!(fixture.host.notes().len(), 3);
    }

    #[test]
    fn bytes_a_failed_write_left_behind_never_reach_the_file() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 6)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        fixture
            .state
            .write_chunk(id, "dev-1", 0, 0, b"abc", now)
            .unwrap();
        // A write that failed halfway left junk past the acknowledged size.
        let staged = fixture
            ._staging
            .path()
            .join("web-uploads")
            .join(id)
            .join("a.txt");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&staged)
            .unwrap()
            .write_all(b"JUNK")
            .unwrap();
        // The retry at the acknowledged offset cuts it off.
        fixture
            .state
            .write_chunk(id, "dev-1", 0, 3, b"def", now)
            .unwrap();
        fixture.state.finish(id, "dev-1").unwrap();
        assert_eq!(
            std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
            b"abcdef"
        );
    }

    #[test]
    fn a_begin_without_a_workspace_means_the_local_one() {
        let request: BeginRequest = serde_json::from_str(
            r#"{"session":"s","destDir":"/tmp","files":[{"path":"a.txt","size":1}]}"#,
        )
        .unwrap();
        assert_eq!(request.workspace, WorkspaceEnv::default());
        assert_eq!(request.conflict, Conflict::Rename);
    }

    fn stored_path_exists(fixture: &Fixture, id: &str) -> bool {
        // The staging folder is gone once finish removed it.
        fixture
            ._staging
            .path()
            .join("web-uploads")
            .join(id)
            .exists()
    }

    #[test]
    fn a_clash_keeps_both_and_leaves_the_original_alone() {
        let fixture = fixture();
        std::fs::write(fixture.dest.path().join("a.txt"), b"original").unwrap();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 3)], &[]),
                owner(),
                now,
            )
            .unwrap();
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"new", now)
            .unwrap();
        let entries = fixture.state.finish(&begun.upload_id, "dev-1").unwrap();

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "a copy.txt");
        assert_eq!(
            std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(fixture.dest.path().join("a copy.txt")).unwrap(),
            b"new"
        );
    }

    #[test]
    fn fail_never_replaces_an_existing_entry() {
        let fixture = fixture();
        std::fs::write(fixture.dest.path().join("a.txt"), b"original").unwrap();
        let now = Instant::now();
        let mut request = begin_request(fixture.dest.path(), &[("a.txt", 3)], &[]);
        request.conflict = Conflict::Fail;
        let begun = fixture.state.begin(request, owner(), now).unwrap();
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"new", now)
            .unwrap();
        assert!(fixture.state.finish(&begun.upload_id, "dev-1").is_err());
        assert_eq!(
            std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn a_chunk_at_the_wrong_offset_reports_what_was_received() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 10)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        assert_eq!(
            fixture.state.write_chunk(id, "dev-1", 0, 0, b"abcde", now),
            Ok(5)
        );
        assert_eq!(
            fixture.state.write_chunk(id, "dev-1", 0, 0, b"abcde", now),
            Err(UploadError::Conflict { received: 5 })
        );
        // A duplicate of an acknowledged chunk leaves the file as it was.
        assert_eq!(
            fixture.state.write_chunk(id, "dev-1", 0, 7, b"xyz", now),
            Err(UploadError::Conflict { received: 5 })
        );
        // Resuming where the host is appends the rest.
        fixture
            .state
            .write_chunk(id, "dev-1", 0, 5, b"fghij", now)
            .unwrap();
    }

    #[test]
    fn a_chunk_past_the_declared_size_is_refused() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 4)], &[]),
                owner(),
                now,
            )
            .unwrap();
        assert!(matches!(
            fixture
                .state
                .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"too long", now),
            Err(UploadError::TooLarge(_))
        ));
    }

    #[test]
    fn an_incomplete_finish_is_refused_and_keeps_the_upload() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 4)], &[]),
                owner(),
                now,
            )
            .unwrap();
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"ab", now)
            .unwrap();
        assert!(matches!(
            fixture.state.finish(&begun.upload_id, "dev-1"),
            Err(UploadError::BadRequest(_))
        ));
        assert_eq!(fixture.state.len(), 1);
        assert!(stored_path_exists(&fixture, &begun.upload_id));
        assert!(!fixture.dest.path().join("a.txt").exists());
    }

    #[test]
    fn abort_and_sweep_remove_the_staging_folder() {
        let fixture = fixture();
        let now = Instant::now();
        let first = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
                owner(),
                now,
            )
            .unwrap();
        fixture.state.abort(&first.upload_id, "dev-1").unwrap();
        assert!(!stored_path_exists(&fixture, &first.upload_id));
        assert!(matches!(
            fixture.state.abort(&first.upload_id, "dev-1"),
            Err(UploadError::NotFound)
        ));

        let second = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("b.txt", 1)], &[]),
                owner(),
                now,
            )
            .unwrap();
        fixture.state.sweep(now + UPLOAD_IDLE_TIMEOUT);
        assert!(!stored_path_exists(&fixture, &second.upload_id));
        assert_eq!(fixture.state.len(), 0);
    }

    #[test]
    fn an_upload_outlives_its_page_session() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
                owner(),
                now,
            )
            .unwrap();
        // The page that began it is gone (another tab replaced its session);
        // only idleness ends an upload.
        fixture.state.sweep(now + Duration::from_secs(60));
        assert_eq!(fixture.state.len(), 1);
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"x", now)
            .unwrap();
        fixture.state.finish(&begun.upload_id, "dev-1").unwrap();
    }

    #[test]
    fn another_device_may_not_write_or_finish_an_upload() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
                owner(),
                now,
            )
            .unwrap();
        assert_eq!(
            fixture
                .state
                .write_chunk(&begun.upload_id, "dev-2", 0, 0, b"x", now),
            Err(UploadError::NotFound)
        );
        assert_eq!(
            fixture.state.finish(&begun.upload_id, "dev-2"),
            Err(UploadError::NotFound)
        );
        assert_eq!(
            fixture.state.abort(&begun.upload_id, "dev-2"),
            Err(UploadError::NotFound)
        );
        // The owner can still use it.
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"x", now)
            .unwrap();
    }

    #[test]
    fn the_file_and_byte_caps_are_refused_at_begin() {
        let fixture = fixture();
        let now = Instant::now();
        let too_many: Vec<BeginFile> = (0..=MAX_UPLOAD_FILES)
            .map(|index| BeginFile {
                path: format!("f{index}.txt"),
                size: 0,
            })
            .collect();
        let mut request = begin_request(fixture.dest.path(), &[], &[]);
        request.files = too_many;
        assert!(matches!(
            fixture.state.begin(request, owner(), now),
            Err(UploadError::TooLarge(_))
        ));

        let two_large = vec![
            BeginFile {
                path: "a.bin".into(),
                size: MAX_UPLOAD_TOTAL_BYTES / 2 + 1,
            },
            BeginFile {
                path: "b.bin".into(),
                size: MAX_UPLOAD_TOTAL_BYTES / 2 + 1,
            },
        ];
        let mut request = begin_request(fixture.dest.path(), &[], &[]);
        request.files = two_large;
        assert!(matches!(
            fixture.state.begin(request, owner(), now),
            Err(UploadError::TooLarge(_))
        ));
        assert_eq!(fixture.state.len(), 0);
    }

    #[test]
    fn bad_paths_are_refused_and_nothing_is_staged() {
        let fixture = fixture();
        for path in ["../escape.txt", "/etc/passwd", "a//b", "a/./b", ""] {
            let request = begin_request(fixture.dest.path(), &[(path, 1)], &[]);
            assert!(
                matches!(
                    fixture.state.begin(request, owner(), Instant::now()),
                    Err(UploadError::BadRequest(_))
                ),
                "{path:?} should be refused"
            );
        }
        let duplicate = begin_request(fixture.dest.path(), &[("a.txt", 1), ("a.txt", 1)], &[]);
        assert!(matches!(
            fixture.state.begin(duplicate, owner(), Instant::now()),
            Err(UploadError::BadRequest(_))
        ));
        let file_and_folder = begin_request(fixture.dest.path(), &[("a/b.txt", 1)], &["a/b.txt"]);
        assert!(matches!(
            fixture
                .state
                .begin(file_and_folder, owner(), Instant::now()),
            Err(UploadError::BadRequest(_))
        ));
    }

    #[test]
    fn an_unauthorized_destination_is_refused() {
        let fixture = fixture();
        let outside = tempfile::tempdir().unwrap();
        let request = begin_request(outside.path(), &[("a.txt", 1)], &[]);
        assert!(matches!(
            fixture.state.begin(request, owner(), Instant::now()),
            Err(UploadError::Forbidden(_))
        ));
        assert_eq!(fixture.state.len(), 0);
    }

    #[test]
    fn clear_all_removes_uploads_and_a_previous_runs_leftovers() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let leftover = fixture._staging.path().join("web-uploads").join("old-run");
        std::fs::create_dir_all(leftover.join("nest")).unwrap();
        std::fs::write(leftover.join("nest/file.txt"), b"x").unwrap();

        fixture.state.clear_all();
        assert_eq!(fixture.state.len(), 0);
        assert!(!stored_path_exists(&fixture, &begun.upload_id));
        assert!(!leftover.exists());
    }
    fn batch_file(index: usize, received: u64) -> BatchFileResult {
        BatchFileResult { index, received }
    }

    fn assert_batch_complete(outcome: BatchOutcome, expected: &[BatchFileResult]) {
        match outcome {
            BatchOutcome::Complete(files) => assert_eq!(files, expected),
            BatchOutcome::Partial(files) => panic!("batch reported partial: {files:?}"),
        }
    }

    #[test]
    fn a_batch_writes_several_files_byte_exact_and_finish_imports_them() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 5), ("b.txt", 3)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        assert_eq!(begun.batch_max_files, MAX_BATCH_FILES);
        let expected = [batch_file(0, 5), batch_file(1, 3)];
        let outcome = fixture
            .state
            .write_batch(id, "dev-1", &[0, 1], b"helloend", now)
            .unwrap();
        assert_batch_complete(outcome, &expected);
        let staged_root = fixture._staging.path().join("web-uploads").join(id);
        assert_eq!(std::fs::read(staged_root.join("a.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read(staged_root.join("b.txt")).unwrap(), b"end");
        // A retried batch is idempotent: it rewrites nothing.
        let before_a = std::fs::read(staged_root.join("a.txt")).unwrap();
        let before_b = std::fs::read(staged_root.join("b.txt")).unwrap();
        let outcome = fixture
            .state
            .write_batch(id, "dev-1", &[0, 1], b"helloend", now)
            .unwrap();
        assert_batch_complete(outcome, &expected);
        assert_eq!(std::fs::read(staged_root.join("a.txt")).unwrap(), before_a);
        assert_eq!(std::fs::read(staged_root.join("b.txt")).unwrap(), before_b);
        // finish imports the files.
        let entries = fixture.state.finish(id, "dev-1").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
            b"hello"
        );
        assert_eq!(
            std::fs::read(fixture.dest.path().join("b.txt")).unwrap(),
            b"end"
        );
    }

    #[test]
    fn a_batch_with_a_wrong_body_length_is_refused_and_writes_nothing() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 5), ("b.txt", 3)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        match fixture
            .state
            .write_batch(id, "dev-1", &[0, 1], b"hello", now)
        {
            Err(UploadError::BadRequest(_)) => {}
            other => panic!("expected BadRequest, got {other:?}"),
        }
        let staged_root = fixture._staging.path().join("web-uploads").join(id);
        assert_eq!(
            std::fs::metadata(staged_root.join("a.txt")).unwrap().len(),
            0
        );
        assert_eq!(
            std::fs::metadata(staged_root.join("b.txt")).unwrap().len(),
            0
        );
    }

    #[test]
    fn a_batch_with_bad_indices_is_refused() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 5), ("b.txt", 3)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        match fixture
            .state
            .write_batch(id, "dev-1", &[1, 0], b"helloend", now)
        {
            Err(UploadError::BadRequest(_)) => {}
            other => panic!("expected BadRequest, got {other:?}"),
        }
        match fixture
            .state
            .write_batch(id, "dev-1", &[0, 0], b"helloend", now)
        {
            Err(UploadError::BadRequest(_)) => {}
            other => panic!("expected BadRequest, got {other:?}"),
        }
        match fixture.state.write_batch(id, "dev-1", &[5], b"hello", now) {
            Err(UploadError::BadRequest(_)) => {}
            other => panic!("expected BadRequest, got {other:?}"),
        }
        let too_many: Vec<usize> = (0..=MAX_BATCH_FILES).collect();
        match fixture.state.write_batch(id, "dev-1", &too_many, &[], now) {
            Err(UploadError::TooLarge(_)) => {}
            other => panic!("expected TooLarge, got {other:?}"),
        }
    }

    #[test]
    fn a_batch_over_the_chunk_cap_is_refused() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(
                    fixture.dest.path(),
                    &[("a.bin", 5 * 1024 * 1024), ("b.bin", 5 * 1024 * 1024)],
                    &[],
                ),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        let bytes = vec![0u8; 10 * 1024 * 1024];
        match fixture.state.write_batch(id, "dev-1", &[0, 1], &bytes, now) {
            Err(UploadError::TooLarge(_)) => {}
            other => panic!("expected TooLarge, got {other:?}"),
        }
        // The cap is checked before the body length: a wrong-length
        // body is still TooLarge when the declared sum exceeds the cap.
        match fixture.state.write_batch(id, "dev-1", &[0, 1], &[], now) {
            Err(UploadError::TooLarge(_)) => {}
            other => panic!("expected TooLarge, got {other:?}"),
        }
    }

    #[test]
    fn a_batch_with_a_partial_file_or_a_writing_file_is_refused_with_the_file_list() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 4), ("b.txt", 4)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        fixture
            .state
            .write_chunk(id, "dev-1", 0, 0, b"ab", now)
            .unwrap();
        match fixture
            .state
            .write_batch(id, "dev-1", &[0, 1], b"abcdefgh", now)
        {
            Err(UploadError::BatchConflict { files }) => {
                assert_eq!(files, vec![batch_file(0, 2)]);
            }
            other => panic!("expected BatchConflict, got {other:?}"),
        }
        {
            let mut guard = fixture.state.uploads.lock().unwrap();
            let upload = guard.get_mut(id).unwrap();
            upload.files[1].writing = true;
        }
        match fixture.state.write_batch(id, "dev-1", &[1], b"abcd", now) {
            Err(UploadError::BatchConflict { files }) => {
                assert_eq!(files, vec![batch_file(1, 0)]);
            }
            other => panic!("expected BatchConflict, got {other:?}"),
        }
    }

    #[test]
    fn another_device_may_not_write_a_batch() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        match fixture.state.write_batch(id, "dev-2", &[0], b"x", now) {
            Err(UploadError::NotFound) => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn a_batch_of_zero_size_files_writes_nothing_and_is_complete() {
        let fixture = fixture();
        let now = Instant::now();
        let begun = fixture
            .state
            .begin(
                begin_request(fixture.dest.path(), &[("empty.txt", 0)], &[]),
                owner(),
                now,
            )
            .unwrap();
        let id = &begun.upload_id;
        let outcome = fixture
            .state
            .write_batch(id, "dev-1", &[0], b"", now)
            .unwrap();
        assert_batch_complete(outcome, &[batch_file(0, 0)]);
    }
}

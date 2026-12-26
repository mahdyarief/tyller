//! Finishing, aborting and expiring an upload.

use super::*;

impl UploadState {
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
}

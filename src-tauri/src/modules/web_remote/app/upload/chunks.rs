//! Writing the bytes of an upload: one chunk, or a batch of files.

use super::*;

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

impl UploadState {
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
}

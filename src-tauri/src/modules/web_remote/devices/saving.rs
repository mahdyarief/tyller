//! Writing the paired devices to disk.

use super::*;

impl DeviceStore {
    pub(super) fn persist_candidate(&self, devices: &[Device]) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = File {
            version: 1,
            devices: devices.to_vec(),
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!("persist_failed: create remote device directory: {error}")
            })?;
        }
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|error| format!("persist_failed: serialize remote devices: {error}"))?;
        write_private_atomic(path, &bytes)
            .map_err(|error| format!("persist_failed: write remote devices: {error}"))
    }
}

/// Commits a private temp file in the target directory before replacing the
/// live store, so a failed write never leaves a truncated device list.
fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

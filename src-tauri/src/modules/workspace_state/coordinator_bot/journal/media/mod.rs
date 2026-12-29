use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    time::Duration,
};
mod format;

pub(in super::super) const MAX_IMAGE: usize = 2 * 1024 * 1024;
const QUOTA: u64 = 200 * 1024 * 1024;
const INVALID: &str = "invalid_image";
const MISSING: &str = "image_unavailable";
const AGE: Duration = Duration::from_secs(86400);

pub struct Image {
    pub mime: &'static str,
    pub data: String,
}

fn owner(c: &Context, nonce: &str) -> Result<String, String> {
    fingerprint((nonce, c.activation, context::principal(c)?))
}

pub(super) fn check_owner(caller: Option<&Context>, ids: &[String]) -> Result<(), String> {
    for id in ids {
        if !valid(id) || owner(caller.ok_or(MISSING)?, &id[..32])? != id[32..96] {
            return Err(MISSING.into());
        }
    }
    Ok(())
}

fn valid(id: &str) -> bool {
    id.len() == 160 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn digest(generation: u64, text: &str, ids: &[String]) -> Result<String, String> {
    if ids.is_empty() {
        return fingerprint((generation, text));
    }
    if ids.len() > 4
        || ids
            .iter()
            .enumerate()
            .any(|(i, id)| !valid(id) || ids[..i].contains(id))
    {
        return Err(INVALID.into());
    }
    fingerprint(("images-v1", generation, text, ids))
}

fn directory(dir: &Path, create: bool) -> Result<PathBuf, String> {
    let path = dir.join("media");
    if create && !path.try_exists().map_err(|_| MISSING)? {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut private = builder;
            private.mode(0o700);
            private
        };
        builder
            .create(&path)
            .and_then(|_| disk::sync(dir))
            .map_err(|_| MISSING)?;
    }
    let meta = path.symlink_metadata().map_err(|_| MISSING)?;
    if !meta.is_dir() {
        return Err(MISSING.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(MISSING.into());
        }
    }
    Ok(path)
}

fn write(dir: &Path, id: &str, bytes: &[u8]) -> Result<(), String> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let path = dir.join(id);
    let mut f = opts.open(&path).map_err(|_| MISSING)?;
    if f.write_all(bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| disk::sync(dir))
        .is_err()
    {
        let _ = fs::remove_file(path);
        return Err(MISSING.into());
    }
    Ok(())
}

fn load(dir: &Path, id: &str, staged: bool) -> Result<Vec<u8>, String> {
    if !valid(id) {
        return Err(INVALID.into());
    }
    let path = directory(dir, false)?.join(id);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(MISSING.into());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).map_err(|_| MISSING)?;
    let meta = file.metadata().map_err(|_| MISSING)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(MISSING.into());
        }
    }
    if !meta.is_file() || meta.len() > MAX_IMAGE as u64 || staged && expired(&meta) {
        return Err(MISSING.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| MISSING)?;
    if format!("{:x}", Sha256::digest(&bytes)) != id[96..] {
        return Err(MISSING.into());
    }
    Ok(bytes)
}

fn expired(meta: &fs::Metadata) -> bool {
    meta.modified()
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > AGE)
}

impl Writer {
    pub(super) fn sweep(&self) {
        if self.read_only {
            return;
        }
        let Ok(dir) = directory(&self.disk.dir, false) else {
            return;
        };
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let id = name.to_string_lossy();
            if valid(&id)
                && !self.index.images.contains_key(id.as_ref())
                && entry.metadata().is_ok_and(|m| m.is_file() && expired(&m))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    pub(super) fn stage(&self, c: &Context, data: &str) -> Result<String, String> {
        if self.read_only || data.len() > MAX_IMAGE.div_ceil(3) * 4 {
            return Err(INVALID.into());
        }
        let bytes = STANDARD.decode(data).map_err(|_| INVALID)?;
        format::mime(&bytes).ok_or(INVALID)?;
        let dir = directory(&self.disk.dir, true)?;
        let mut total = bytes.len() as u64;
        for e in fs::read_dir(&dir).map_err(|_| MISSING)? {
            let meta = e.and_then(|e| e.metadata()).map_err(|_| MISSING)?;
            if !meta.is_file() {
                return Err(INVALID.into());
            }
            total = total.saturating_add(meta.len());
            if total > QUOTA {
                return Err("Chat images have reached the 200 MiB limit.".into());
            }
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| MISSING)?;
        let nonce = format!("{:032x}", u128::from_be_bytes(random));
        let id = format!("{nonce}{}{:x}", owner(c, &nonce)?, Sha256::digest(&bytes));
        write(&dir, &id, &bytes)?;
        Ok(id)
    }

    pub(super) fn images(&self, ids: &[String], turn: Option<&str>) -> Result<Vec<Image>, String> {
        // An empty turn stands for images that are only attached.
        let turn = turn.filter(|turn| !turn.is_empty());
        let mut total = 0;
        let mut result = Vec::new();
        for id in ids {
            if !valid(id) || self.index.images.get(id).map(String::as_str) != turn {
                return Err(MISSING.into());
            }
            let bytes = load(&self.disk.dir, id, turn.is_none())?;
            total += bytes.len();
            if total > 3 * MAX_IMAGE {
                return Err("image_message_too_large".into());
            }
            let mime = format::mime(&bytes).ok_or(INVALID)?;
            if turn.is_some() {
                result.push(Image {
                    mime,
                    data: STANDARD.encode(bytes),
                });
            }
        }
        Ok(result)
    }
}

pub(super) fn archive(src: &Path, dest: &Path, index: &Index) -> Result<(), String> {
    for id in index.images.keys() {
        let bytes = load(src, id, false)?;
        write(&directory(dest, true)?, id, &bytes)?;
    }
    Ok(())
}

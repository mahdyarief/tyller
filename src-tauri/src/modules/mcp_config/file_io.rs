use super::*;
#[cfg(unix)]
use std::ffi::CString;
use std::fs::File;
#[cfg(unix)]
use std::fs::Metadata;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::{
    fs::{MetadataExt, PermissionsExt},
    io::{AsRawFd, FromRawFd},
};

const LINK: &str = "MCP config refuses a symlink, hard link or unsafe directory";
const IO: &str = "MCP config file unavailable";
const STALE: &str = "stale revision: file changed on disk";

fn check_policy(path: &Path) -> Result<(), String> {
    let path = path.to_str().ok_or(IO)?;
    if let Some(reason) = tyller_workspace_core::confined::refusal(path) {
        return Err(reason.into());
    }
    Ok(())
}

pub(super) fn check_root(root: &Path) -> Result<PathBuf, String> {
    check_policy(root)?;
    #[cfg(unix)]
    let root = {
        if !root.is_absolute()
            || root
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(IO.into());
        }
        // Resolve system aliases such as /var before the trusted project boundary.
        // The root itself and every component below it still require O_NOFOLLOW.
        let physical = match (root.parent(), root.file_name()) {
            (Some(parent), Some(name)) => parent.canonicalize().map_err(|_| IO)?.join(name),
            _ => root.to_owned(),
        };
        check_policy(&physical)?;
        physical
    };
    #[cfg(windows)]
    let root = root.to_owned();
    directory(&root, false, false)?;
    Ok(root)
}

pub(super) fn config_path(root: &Path, file: &str) -> Result<PathBuf, String> {
    let path = root.join(file);
    check_policy(&path)?;
    Ok(path)
}

#[cfg(unix)]
fn open_at(dir: &File, name: &CString, flags: i32) -> std::io::Result<File> {
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(unix)]
fn directory(path: &Path, create: bool, private: bool) -> Result<File, String> {
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;
    if !path.is_absolute() {
        return Err(IO.into());
    }
    let mut dir = File::open("/").map_err(|_| IO)?;
    let mut secure = false;
    for component in path.components() {
        let part = match component {
            Component::RootDir => continue,
            Component::Normal(part) => part,
            _ => return Err(IO.into()),
        };
        secure |= private && part == "mcp-backups";
        let name = CString::new(part.as_bytes()).map_err(|_| IO)?;
        let open = || open_at(&dir, &name, libc::O_RDONLY | libc::O_DIRECTORY);
        dir = match open() {
            Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
                if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                    return Err(IO.into());
                }
                open().map_err(|_| LINK)?
            }
            result => result.map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "missing directory"
                } else {
                    LINK
                }
            })?,
        };
        if secure {
            owner_only(&dir.metadata().map_err(|_| IO)?, 0o700)?;
        }
    }
    if private {
        owner_only(&dir.metadata().map_err(|_| IO)?, 0o700)?;
    }
    Ok(dir)
}

#[cfg(unix)]
fn owner_only(meta: &Metadata, mode: u32) -> Result<(), String> {
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o777 != mode {
        return Err("MCP backups require owner-only permissions".into());
    }
    Ok(())
}

#[cfg(unix)]
fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino() && a.mode() == b.mode() && a.uid() == b.uid()
}

#[cfg(unix)]
fn leaf(path: &Path) -> Result<CString, String> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(path.file_name().ok_or(IO)?.as_bytes()).map_err(|_| IO.into())
}

#[cfg(unix)]
fn target(dir: &File, name: &CString, private: bool) -> Result<Option<File>, String> {
    let file = match open_at(dir, name, libc::O_RDONLY) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(LINK.into()),
    };
    let meta = file.metadata().map_err(|_| IO)?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(LINK.into());
    }
    if private {
        owner_only(&meta, 0o600)?;
    }
    Ok(Some(file))
}

#[cfg(unix)]
fn verify(path: &Path, dir: &File, private: bool) -> Result<(), String> {
    let live = directory(path.parent().ok_or(IO)?, false, private)?;
    if !same(
        &live.metadata().map_err(|_| IO)?,
        &dir.metadata().map_err(|_| IO)?,
    ) {
        return Err(STALE.into());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn read_bytes(path: &Path, file: &str) -> Result<Option<Vec<u8>>, String> {
    read_mode(path, file, false)
}
#[cfg(unix)]
fn read_mode(path: &Path, file: &str, private: bool) -> Result<Option<Vec<u8>>, String> {
    let dir = match directory(path.parent().ok_or(IO)?, false, private) {
        Err(e) if e == "missing directory" => return Ok(None),
        result => result?,
    };
    let name = leaf(path)?;
    let Some(opened) = target(&dir, &name, private)? else {
        return Ok(None);
    };
    let meta = opened.metadata().map_err(|_| IO)?;
    let mut bytes = Vec::new();
    opened
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("{file} exceeds the {MAX_BYTES} byte limit"));
    }
    verify(path, &dir, private)?;
    let current = target(&dir, &name, private)?.ok_or(STALE)?;
    if !same(&meta, &current.metadata().map_err(|_| IO)?) {
        return Err(STALE.into());
    }
    Ok(Some(bytes))
}

#[cfg(unix)]
pub(super) struct Stage {
    dir: File,
    path: PathBuf,
    name: CString,
    tmp: CString,
    original: Option<Metadata>,
    staged: File,
    private: bool,
}

#[cfg(unix)]
impl Drop for Stage {
    fn drop(&mut self) {
        unsafe {
            libc::unlinkat(self.dir.as_raw_fd(), self.tmp.as_ptr(), 0);
        }
    }
}

#[cfg(unix)]
impl Stage {
    pub(super) fn publish(self) -> Result<(), String> {
        verify(&self.path, &self.dir, self.private)?;
        let current = target(&self.dir, &self.name, self.private)?
            .map(|file| file.metadata())
            .transpose()
            .map_err(|_| IO)?;
        match (&self.original, current) {
            (None, None) => {}
            (Some(a), Some(b)) if same(a, &b) => {}
            _ => return Err(STALE.into()),
        }
        let staged = target(&self.dir, &self.tmp, self.private)?.ok_or(STALE)?;
        if !same(
            &staged.metadata().map_err(|_| IO)?,
            &self.staged.metadata().map_err(|_| IO)?,
        ) {
            return Err(STALE.into());
        }
        let fd = self.dir.as_raw_fd();
        if unsafe { libc::renameat(fd, self.tmp.as_ptr(), fd, self.name.as_ptr()) } != 0 {
            return Err(IO.into());
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(super) fn stage(path: &Path, bytes: &[u8], private: bool) -> Result<Stage, String> {
    let dir = directory(path.parent().ok_or(IO)?, true, private)?;
    let name = leaf(path)?;
    let original = target(&dir, &name, private)?
        .map(|file| file.metadata())
        .transpose()
        .map_err(|_| IO)?;
    if original
        .as_ref()
        .is_some_and(|meta| meta.permissions().readonly())
    {
        return Err("MCP file is read-only.".into());
    }
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| IO)?;
    let tmp =
        CString::new(format!(".tyller-{:032x}", u128::from_ne_bytes(random))).map_err(|_| IO)?;
    let staged =
        open_at(&dir, &tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL).map_err(|_| IO)?;
    let mut stage = Stage {
        dir,
        path: path.to_owned(),
        name,
        tmp,
        original,
        staged,
        private,
    };
    stage.staged.write_all(bytes).map_err(|_| IO)?;
    let mode = stage
        .original
        .as_ref()
        .map_or(0o600, |meta| meta.mode() & 0o777);
    stage
        .staged
        .set_permissions(std::fs::Permissions::from_mode(mode))
        .map_err(|_| IO)?;
    stage.staged.sync_all().map_err(|_| IO)?;
    Ok(stage)
}

pub(super) fn backup_file(dir: &Path, file: &str) -> PathBuf {
    dir.join(format!("{}.tyller-backup", file.replace('/', "_")))
}

#[cfg(test)]
pub(super) fn write_backup(dir: &Path, file: &str, bytes: &[u8]) -> Result<(), String> {
    stage(&backup_file(dir, file), bytes, true)?.publish()
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    stage(path, bytes, false)?.publish()
}
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::directory;
#[cfg(windows)]
use windows::read_mode;
#[cfg(windows)]
pub(super) use windows::{read_bytes, stage, Stage};

#[cfg(unix)]
pub(super) fn shared(path: &Path) -> Result<bool, String> {
    let dir = directory(path.parent().ok_or(IO)?, false, false)?;
    let file = target(&dir, &leaf(path)?, false)?.ok_or(STALE)?;
    Ok(file.metadata().map_err(|_| IO)?.mode() & 0o044 != 0)
}

#[cfg(windows)]
pub(super) fn shared(_path: &Path) -> Result<bool, String> {
    Ok(false)
}

pub(super) fn is_shared(path: &Path) -> bool {
    shared(path).unwrap_or(false)
}

pub(super) fn read_private(path: &Path, file: &str) -> Result<Vec<u8>, String> {
    read_mode(path, file, true)?.ok_or_else(|| "Backup unavailable".into())
}

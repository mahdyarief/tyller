use super::*;
use crate::modules::workspace::WorkspaceEnv;
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawFd, FromRawFd},
    },
    path::Path,
};

// Resolve each component from the pinned parent. O_PATH | O_NOFOLLOW
// returns a link descriptor on a symlink, so reject those explicitly.
fn open(path: &Path) -> Result<File, String> {
    let mut parent = File::open("/").map_err(|_| DENY)?;
    for part in path.strip_prefix("/").map_err(|_| DENY)?.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(DENY.into());
        };
        let name = CString::new(name.as_bytes()).map_err(|_| DENY)?;
        // SAFETY: parent and terminated name are live for the duration of openat.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(DENY.into());
        }
        // SAFETY: successful openat returned a fresh owned descriptor.
        parent = unsafe { File::from_raw_fd(fd) };
        if parent.metadata().map_err(|_| DENY)?.is_symlink() {
            return Err(DENY.into());
        }
    }
    if std::fs::read_link(format!("/proc/self/fd/{}", parent.as_raw_fd())).map_err(|_| DENY)?
        != path
    {
        return Err(DENY.into());
    }
    Ok(parent)
}

#[derive(Clone, Debug)]
pub(super) struct Target {
    pub path: PathBuf,
    pub dir: bool,
    pin: Arc<File>,
}
fn identity(file: &File) -> Result<(u64, u64), String> {
    let m = file.metadata().map_err(|_| DENY)?;
    if !m.is_dir() && (!m.is_file() || m.nlink() != 1) {
        return Err(DENY.into());
    }
    Ok((m.dev(), m.ino()))
}
impl Target {
    pub fn new(root: &str, rel: &str) -> Result<Self, String> {
        if rel.len() > 512
            || rel != "."
                && rel.split('/').any(|p| {
                    matches!(p, "" | ".." | "." | ".git")
                        || p.starts_with('.')
                        || p.chars().any(char::is_control)
                        || p.contains('\\')
                })
        {
            return Err(DENY.into());
        }
        let mut path = PathBuf::from(root);
        if !path.is_absolute() || path.parent().is_none() {
            return Err(DENY.into());
        }
        if rel != "." {
            path.push(rel)
        }
        fs::readable_in(path.to_str().ok_or(DENY)?, &WorkspaceEnv::Local).map_err(|_| DENY)?;
        if path.canonicalize().map_err(|_| DENY)? != path {
            return Err(DENY.into());
        }
        let pin = Arc::new(open(&path)?);
        identity(&pin)?;
        let dir = pin.metadata().map_err(|_| DENY)?.is_dir();
        Ok(Self { path, dir, pin })
    }
    pub fn checked(&self, flags: i32) -> Result<File, String> {
        let file = open(&self.path)?;
        if identity(&self.pin)? != identity(&file)? {
            return Err(DENY.into());
        }
        if flags == libc::O_PATH {
            return Ok(file);
        }
        // Reopen the checked descriptor, never a replaceable path or device node.
        let access = flags & libc::O_ACCMODE;
        File::options()
            .read(access == libc::O_RDONLY)
            .write(access == libc::O_WRONLY)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | (flags & libc::O_DIRECTORY))
            .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .map_err(|_| DENY.into())
    }
    pub fn current(&self) -> bool {
        self.checked(libc::O_PATH).is_ok()
    }
    pub fn covers(&self, other: &Self) -> bool {
        (self.path == other.path || self.dir && other.path.starts_with(&self.path))
            && self.current()
    }
    pub fn apply(&self, content: Option<&str>) -> Result<String, String> {
        if self.dir {
            return Err(DENY.into());
        }
        if let Some(data) = content {
            let mut f = self.checked(libc::O_WRONLY)?;
            f.write_all(data.as_bytes())
                .and_then(|_| f.set_len(data.len() as u64))
                .and_then(|_| f.sync_data())
                .map_err(|_| "write failed")?;
            Ok(format!("Wrote {} bytes", data.len()))
        } else {
            let mut buf = vec![];
            self.checked(libc::O_RDONLY)?
                .take(TOOL_BYTES as u64)
                .read_to_end(&mut buf)
                .map_err(|_| DENY)?;
            Ok(excerpt(String::from_utf8_lossy(&buf).into_owned()))
        }
    }
}

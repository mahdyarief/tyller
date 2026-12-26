//! The backend for workspaces this process can open directly: the local
//! machine, and WSL distributions through their mapped host paths.

mod platform;

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::confined::{ConfinedError, ConfinedOutcome, ConfinedRead};
use crate::env::{resolve_path, WorkspaceEnv};
use crate::grep::{GlobRequest, GlobResponse, GrepRequest, GrepResponse};
use crate::paths::to_canon;
use crate::workspace::{
    DirEntry, EntryKind, Meta, ReadOutcome, ReadRequest, Workspace, WriteOutcome,
};

pub use platform::{conflict_token, rename_no_replace, replace_file};

pub struct HostWorkspace {
    env: WorkspaceEnv,
}

impl HostWorkspace {
    pub fn new(env: WorkspaceEnv) -> Self {
        Self { env }
    }

    fn host(&self, path: &str) -> PathBuf {
        resolve_path(path, &self.env)
    }
}

/// Opens `path` for reading without ever opening a device or blocking on a
/// FIFO. On Linux the path is pinned with `O_PATH` (which opens nothing) and
/// the same inode is reopened for reading only once it is a regular file.
fn open_pinned(path: &Path) -> Result<fs::File, ConfinedError> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        options.custom_flags(libc::O_PATH);
        #[cfg(not(target_os = "linux"))]
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        // Opening a directory fails with a misleading "Access is denied".
        if fs::metadata(path).is_ok_and(|meta| !meta.is_file()) {
            return Err(ConfinedError::NotAFile);
        }
    }
    let file = options.open(path)?;
    #[cfg(target_os = "linux")]
    {
        reopen_regular(&file)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(file)
    }
}

/// Reopens the inode an `O_PATH` handle pinned, for reading, once it is a
/// regular file; a path replaced in between is not followed.
#[cfg(target_os = "linux")]
fn reopen_regular(pinned: &fs::File) -> Result<fs::File, ConfinedError> {
    use std::os::fd::AsRawFd;
    if !pinned.metadata()?.is_file() {
        return Err(ConfinedError::NotAFile);
    }
    Ok(fs::File::open(format!(
        "/proc/self/fd/{}",
        pinned.as_raw_fd()
    ))?)
}

/// Where the opened file really is, from the OS (not from the path it was
/// opened by). On Windows the lossless verbatim path.
fn opened_path(file: &fs::File) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let mut buffer = [0u8; libc::PATH_MAX as usize];
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let end = buffer
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid file path"))?;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..end])))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
        let mut buffer = vec![0u16; 32768];
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if len == 0 || len >= buffer.len() {
            return Err(io::Error::last_os_error());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
    }
}

pub fn mtime_millis(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn kind_of(file_type: fs::FileType) -> EntryKind {
    if file_type.is_symlink() {
        EntryKind::Symlink
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

fn meta_of(meta: &fs::Metadata) -> Meta {
    Meta {
        kind: kind_of(meta.file_type()),
        len: meta.len(),
        mtime_ms: mtime_millis(meta),
        readonly: meta.permissions().readonly(),
        token: conflict_token(meta),
    }
}

fn not_a_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

impl Workspace for HostWorkspace {
    fn env(&self) -> &WorkspaceEnv {
        &self.env
    }

    fn metadata(&self, path: &str) -> io::Result<Meta> {
        fs::metadata(self.host(path)).map(|m| meta_of(&m))
    }

    fn symlink_metadata(&self, path: &str) -> io::Result<Meta> {
        fs::symlink_metadata(self.host(path)).map(|m| meta_of(&m))
    }

    fn read_link(&self, path: &str) -> io::Result<String> {
        let host = self.host(path);
        match fs::read_link(&host) {
            Ok(target) => Ok(target.to_string_lossy().into_owned()),
            // Windows reports a plain file as "not a reparse point"; say what
            // every backend says.
            Err(error) => match fs::symlink_metadata(&host) {
                Ok(meta) if !meta.file_type().is_symlink() => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a symbolic link",
                )),
                _ => Err(error),
            },
        }
    }

    fn canonicalize(&self, path: &str) -> io::Result<String> {
        let canonical = fs::canonicalize(self.host(path))?;
        // A lossy spelling could equal another, real path's; callers compare
        // canonical paths to authorize, so refuse rather than approximate.
        if canonical.to_str().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "canonical path is not valid Unicode",
            ));
        }
        let canon = to_canon(canonical);
        match &self.env {
            WorkspaceEnv::Local => Ok(canon),
            #[cfg(windows)]
            WorkspaceEnv::Wsl { distro } => {
                crate::paths::canonical_wsl_path(&canon, distro).map_err(io::Error::other)
            }
            #[cfg(not(windows))]
            WorkspaceEnv::Wsl { .. } => Ok(canon),
            WorkspaceEnv::Ssh { .. } => Err(crate::env::not_on_this_machine()),
        }
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        fs::read_dir(self.host(path))?
            .map(|entry| {
                let entry = entry?;
                Ok(DirEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    kind: kind_of(entry.file_type()?),
                })
            })
            .collect()
    }

    fn read(&self, path: &str, request: ReadRequest) -> io::Result<ReadOutcome> {
        let host = self.host(path);
        // Checked before opening: on Windows, opening a directory fails with
        // a misleading "Access is denied".
        if !fs::metadata(&host)?.is_file() {
            return Err(not_a_file());
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // A FIFO swapped in after the check must not block open().
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = options.open(&host)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(not_a_file());
        }
        let size = meta.len();
        let start = request.offset.min(size);
        if start > 0 {
            file.seek(SeekFrom::Start(start))?;
        }
        // Bounded: the file may grow between the stat and the read.
        let mut bytes = Vec::new();
        file.take(request.limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        Ok(ReadOutcome {
            bytes,
            size,
            mtime_ms: mtime_millis(&meta),
        })
    }

    fn read_confined(
        &self,
        path: &str,
        request: &ConfinedRead,
    ) -> Result<ConfinedOutcome, ConfinedError> {
        let file = open_pinned(&self.host(path))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(ConfinedError::NotAFile);
        }
        let opened = opened_path(&file)?;
        // Compared as text below, so it must be spelled exactly.
        if opened.to_str().is_none() {
            return Err(ConfinedError::Inexact);
        }
        let canon = to_canon(&opened);
        let real_path = match &self.env {
            WorkspaceEnv::Local => canon,
            #[cfg(windows)]
            WorkspaceEnv::Wsl { distro } => crate::paths::canonical_wsl_path(&canon, distro)
                .map_err(|_| ConfinedError::Outside)?,
            #[cfg(not(windows))]
            WorkspaceEnv::Wsl { .. } => canon,
            WorkspaceEnv::Ssh { .. } => {
                return Err(ConfinedError::Io(crate::env::not_on_this_machine()))
            }
        };
        if request.secret_policy {
            if let Some(why) = crate::confined::refusal(&real_path) {
                return Err(ConfinedError::Refused(why.to_string()));
            }
        }
        if !crate::confined::allowed(&real_path, &request.roots) {
            return Err(ConfinedError::Outside);
        }
        let size = meta.len();
        let mut file = file;
        let start = request.offset.min(size);
        if start > 0 {
            file.seek(SeekFrom::Start(start))?;
        }
        let mut bytes = Vec::new();
        file.take(request.limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        Ok(ConfinedOutcome {
            real_path,
            bytes,
            size,
            mtime_ms: mtime_millis(&meta),
        })
    }

    fn write_atomic(&self, path: &str, bytes: &[u8]) -> io::Result<WriteOutcome> {
        let target = self.host(path);
        let original = fs::metadata(&target).ok();
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
        // O_EXCL temp file with a random name in the target's directory, then
        // rename: the random suffix is what blocks pre-staged symlink attacks.
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.as_file_mut().write_all(bytes)?;
        tmp.as_file_mut().sync_all()?;
        tmp.persist(&target).map_err(|e| e.error)?;
        if let Some(perms) = original.as_ref().map(|m| m.permissions()) {
            let _ = fs::set_permissions(&target, perms);
        }
        let mtime_ms = fs::metadata(&target).map(|m| mtime_millis(&m)).unwrap_or(0);
        Ok(WriteOutcome {
            created: original.is_none(),
            mtime_ms,
        })
    }

    fn create_file(&self, path: &str) -> io::Result<()> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.host(path))
            .map(drop)
    }

    fn create_dir_all(&self, path: &str) -> io::Result<()> {
        fs::create_dir_all(self.host(path))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        rename_no_replace(&self.host(from), &self.host(to))
    }

    fn replace_file(&self, from: &str, to: &str) -> io::Result<()> {
        replace_file(&self.host(from), &self.host(to))
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        fs::remove_file(self.host(path))
    }

    fn remove_dir_all(&self, path: &str) -> io::Result<()> {
        fs::remove_dir_all(self.host(path))
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        fs::copy(self.host(from), self.host(to))
    }

    fn import(
        &self,
        source: &Path,
        dest_dir: &str,
        rename_on_conflict: bool,
    ) -> io::Result<String> {
        let dest = fs::canonicalize(self.host(dest_dir))?;
        crate::import::import_item(source, &dest, rename_on_conflict)
            .map(|name| name.to_string_lossy().into_owned())
    }

    fn grep(
        &self,
        request: &GrepRequest,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<GrepResponse, String> {
        crate::grep::grep(&self.host(&request.root), &self.env, request, cancel)
    }

    fn glob(&self, request: &GlobRequest) -> Result<GlobResponse, String> {
        crate::grep::glob(&self.host(&request.root), &self.env, request)
    }

    fn list_files(
        &self,
        root: &str,
        show_hidden: bool,
        max_depth: Option<usize>,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<crate::index::FileIndex> {
        crate::index::walk(&self.host(root), show_hidden, max_depth, cancelled)
    }

    fn exec(&self, spec: crate::exec::ExecSpec) -> io::Result<crate::exec::capture::Captured> {
        crate::exec::run_on_host(&self.env, spec)
    }
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(all(test, windows))]
mod windows_tests;

//! Neutral confinement helpers shared by the remote filesystem tests.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use tyller_workspace_core::confined::{Confine, ConfinedError, ConfinedRead};
use tyller_workspace_core::grep::{
    GlobHit, GlobRequest, GlobResponse, GrepHit, GrepPattern, GrepRequest, GrepResponse,
};
use tyller_workspace_core::paths::join;

use super::file::ReadResult;
use super::read_policy::{readable, readable_in};
use super::tree::{DirEntry, EntryKind};
use crate::modules::workspace::{backend_for, WorkspaceEnv, WorkspaceRegistry};

fn path_error(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        "file not found".into()
    } else {
        error.to_string()
    }
}

fn authorized(registry: &WorkspaceRegistry, path: &Path) -> Result<PathBuf, String> {
    readable(path)?;
    let canonical = std::fs::canonicalize(path).map_err(path_error)?;
    readable(&canonical)?;
    if !registry.is_authorized(&canonical) {
        return Err("path is outside the authorized workspace".into());
    }
    Ok(canonical)
}

fn opened_path(file: &File) -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let mut buffer = [0u8; libc::PATH_MAX as usize];
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let end = buffer
            .iter()
            .position(|&b| b == 0)
            .ok_or("invalid file path")?;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..end])))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|e| e.to_string())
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
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
    }
}

#[cfg(target_os = "linux")]
fn reopen_regular(file: &File) -> Result<File, String> {
    use std::os::fd::AsRawFd;
    if !file.metadata().map_err(path_error)?.is_file() {
        return Err("reads require a regular file".into());
    }
    File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(path_error)
}

fn open_read_file(path: &Path) -> Result<File, String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        options.custom_flags(libc::O_PATH);
        #[cfg(not(target_os = "linux"))]
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(path_error)?;
    #[cfg(target_os = "linux")]
    {
        // Pin without opening a device, then reopen that same regular inode for reading.
        reopen_regular(&file)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(file)
    }
}

fn read_file(registry: &WorkspaceRegistry, path: &Path, limit: u64) -> Result<ReadResult, String> {
    let path = authorized(registry, path)?;
    let file = open_read_file(&path)?;
    let actual = opened_path(&file)?;
    readable(&actual)?;
    if !registry.is_authorized(&actual) {
        return Err("opened file is outside the authorized workspace".into());
    }
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("reads require a regular file".into());
    }
    if meta.len() > limit {
        return Ok(ReadResult::TooLarge {
            size: meta.len(),
            limit,
        });
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let size = bytes.len() as u64;
    if size > limit {
        return Ok(ReadResult::TooLarge { size, limit });
    }
    if bytes.contains(&0) {
        return Ok(ReadResult::Binary { size });
    }
    Ok(match String::from_utf8(bytes) {
        Ok(content) => ReadResult::Text {
            content,
            size,
            mtime: 0,
        },
        Err(_) => ReadResult::Binary { size },
    })
}

/// `authorized` for a workspace path (server spelling when SSH).
fn authorized_in(
    registry: &WorkspaceRegistry,
    workspace: &WorkspaceEnv,
    path: &str,
) -> Result<String, String> {
    readable_in(path, workspace)?;
    let canonical = backend_for(workspace)
        .canonicalize(path)
        .map_err(path_error)?;
    readable_in(&canonical, workspace)?;
    if !registry.covers(workspace, &canonical) {
        return Err("path is outside the authorized workspace".into());
    }
    Ok(canonical)
}

/// Reads an authorized file via the confined backend read.
pub(crate) fn read_file_in(
    registry: &WorkspaceRegistry,
    workspace: &WorkspaceEnv,
    path: &str,
    limit: u64,
) -> Result<ReadResult, String> {
    let canonical = authorized_in(registry, workspace, path)?;
    let read = backend_for(workspace)
        .read_confined(
            &canonical,
            &ConfinedRead {
                roots: vec![Confine {
                    path: canonical.clone(),
                    subtree: false,
                }],
                secret_policy: true,
                offset: 0,
                limit,
            },
        )
        .map_err(|error| match error {
            ConfinedError::NotAFile => "reads require a regular file".to_string(),
            ConfinedError::Outside | ConfinedError::Inexact => {
                "opened file is outside the authorized workspace".to_string()
            }
            ConfinedError::Refused(why) => why.to_string(),
            ConfinedError::Io(error) => path_error(error),
        })?;
    readable_in(&read.real_path, workspace)?;
    if !registry.covers(workspace, &read.real_path) {
        return Err("opened file is outside the authorized workspace".into());
    }
    if read.size > limit {
        return Ok(ReadResult::TooLarge {
            size: read.size,
            limit,
        });
    }
    let bytes = read.bytes;
    let size = bytes.len() as u64;
    if size > limit {
        return Ok(ReadResult::TooLarge { size, limit });
    }
    if bytes.contains(&0) {
        return Ok(ReadResult::Binary { size });
    }
    Ok(match String::from_utf8(bytes) {
        Ok(content) => ReadResult::Text {
            content,
            size,
            mtime: read.mtime_ms,
        },
        Err(_) => ReadResult::Binary { size },
    })
}

pub(crate) fn run_read_dir(
    registry: &WorkspaceRegistry,
    workspace: &WorkspaceEnv,
    path: &str,
) -> Result<Vec<DirEntry>, String> {
    let path = authorized_in(registry, workspace, path)?;
    let entries =
        super::tree::read_dir_entries(path.clone(), false, None, Some(workspace.clone()))?;
    Ok(entries
        .into_iter()
        .filter(|entry| {
            let child = join(&path, &entry.name);
            if workspace.is_ssh() && !matches!(entry.kind, EntryKind::Symlink) {
                return readable_in(&child, workspace).is_ok();
            }
            authorized_in(registry, workspace, &child).is_ok()
        })
        .collect())
}

fn shareable(path: &str, workspace: &WorkspaceEnv) -> bool {
    readable_in(path, workspace).is_ok()
}

pub(crate) fn run_glob(
    registry: &WorkspaceRegistry,
    pattern: String,
    root: String,
    max_results: Option<usize>,
    workspace: &WorkspaceEnv,
) -> Result<GlobResponse, String> {
    let root = authorized_in(registry, workspace, &root)?;
    let core_response = backend_for(workspace).glob(&GlobRequest {
        root,
        pattern,
        max_results: Some(max_results.unwrap_or(500).clamp(1, 2000)),
    })?;
    let mut response = GlobResponse {
        hits: core_response
            .hits
            .into_iter()
            .map(|h| GlobHit {
                path: h.path,
                rel: h.rel,
            })
            .collect(),
        truncated: core_response.truncated,
    };
    response.hits.retain(|hit| shareable(&hit.path, workspace));
    Ok(response)
}

pub(crate) fn run_grep(
    registry: &WorkspaceRegistry,
    pattern: String,
    root: String,
    glob: Option<Vec<String>>,
    case_insensitive: Option<bool>,
    max_results: Option<usize>,
    workspace: &WorkspaceEnv,
) -> Result<GrepResponse, String> {
    let root = authorized_in(registry, workspace, &root)?;
    let core_response = backend_for(workspace).grep(
        &GrepRequest {
            root,
            pattern: GrepPattern::Regex {
                pattern,
                case_insensitive: case_insensitive.unwrap_or(false),
            },
            globs: glob.unwrap_or_default(),
            max_results: Some(max_results.unwrap_or(200).clamp(1, 2000)),
        },
        &|| false,
    )?;
    let mut response = GrepResponse {
        hits: core_response
            .hits
            .into_iter()
            .map(|h| GrepHit {
                path: h.path,
                rel: h.rel,
                line: h.line,
                text: h.text,
            })
            .collect(),
        truncated: core_response.truncated,
        files_scanned: core_response.files_scanned,
        cancelled: core_response.cancelled,
    };
    response.hits.retain(|hit| shareable(&hit.path, workspace));
    for hit in &mut response.hits {
        hit.text = clip_line(&hit.text);
    }
    Ok(response)
}

fn walk(registry: &WorkspaceRegistry, root: &Path) -> Result<ignore::Walk, String> {
    let root = authorized(registry, root)?;
    if !root.is_dir() {
        return Err("search root must be a directory".into());
    }
    Ok(WalkBuilder::new(root)
        .hidden(true)
        .follow_links(false)
        .filter_entry(|entry| readable(entry.path()).is_ok())
        .build())
}

fn clip_line(text: &str) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(160).collect();
    let remaining = chars.count();
    if remaining == 0 {
        prefix
    } else {
        format!("{prefix}…[+{remaining}]")
    }
}

#[cfg(target_os = "linux")]
#[test]
fn special_files_are_rejected_without_a_data_open() {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pipe");
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0);
    let mut events = unsafe { File::from_raw_fd(fd) };
    assert!(
        unsafe { libc::inotify_add_watch(events.as_raw_fd(), c_path.as_ptr(), libc::IN_OPEN) } >= 0
    );
    let mut bytes = [0u8; 4096];
    // Positive control: the previous nonblocking read-open activates the FIFO.
    drop(
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap(),
    );
    assert!(events.read(&mut bytes).unwrap() > 0);
    let registry = WorkspaceRegistry::default();
    registry.authorize(dir.path()).unwrap();
    assert!(read_file(&registry, &path, 1024).is_err());
    assert_eq!(
        events.read(&mut bytes).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[cfg(target_os = "linux")]
#[test]
fn reopening_a_pinned_regular_file_does_not_follow_a_replaced_path() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    std::fs::write(&path, "original").unwrap();
    let pinned = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH)
        .open(&path)
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    let replacement = dir.path().join("replacement.txt");
    std::fs::write(&replacement, "replacement").unwrap();
    std::os::unix::fs::symlink(&replacement, &path).unwrap();
    let mut actual = String::new();
    reopen_regular(&pinned)
        .unwrap()
        .read_to_string(&mut actual)
        .unwrap();
    assert_eq!(actual, "original");
}

#[test]
fn only_missing_files_report_the_not_found_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    let registry = WorkspaceRegistry::default();
    assert_eq!(
        read_file(&registry, &path, 1024).err().unwrap(),
        "file not found"
    );
    std::fs::write(&path, "existing").unwrap();
    assert_ne!(
        read_file(&registry, &path, 1024).err().unwrap(),
        "file not found"
    );
    assert_ne!(
        path_error(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        "file not found"
    );
    registry.authorize(dir.path()).unwrap();
    assert!(
        matches!(read_file(&registry, &path, 1024).unwrap(), ReadResult::Text { content, .. } if content == "existing")
    );
}

#[test]
fn native_hit_text_is_bounded() {
    assert_eq!(clip_line("short"), "short");
    let text = "界".repeat(1_000_000);
    assert_eq!(clip_line(&text), format!("{}…[+999840]", "界".repeat(160)));
}

#[test]
fn shared_policy_protects_secrets_and_control_descriptors() {
    for path in [
        "/repo/.env",
        "/repo/file.pem",
        "/repo/.git/config",
        "/Users/me/Library/Caches/tyller/control.json",
        "/home/me/.cache/tyller/control.json",
        "C:/Users/me/AppData/Local/tyller/control.json",
        "//wsl.localhost/Ubuntu/home/me/.ssh/id_rsa",
    ] {
        assert!(readable(Path::new(path)).is_err(), "{path}");
    }
    for path in ["/repo/src/main.ts", "/repo/environment.ts", "/repo/.envoy"] {
        assert!(readable(Path::new(path)).is_ok(), "{path}");
    }
}

#[test]
fn ungranted_files_and_search_roots_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("customer.csv");
    std::fs::write(&path, "SYNTHETIC_PRIVATE_DATA").unwrap();
    let registry = WorkspaceRegistry::default();
    assert!(read_file(&registry, &path, 1024).is_err());
    assert!(walk(&registry, dir.path()).is_err());
    registry.authorize(dir.path()).unwrap();
    assert!(
        matches!(read_file(&registry, &path, 1024).unwrap(), ReadResult::Text { content, .. } if content == "SYNTHETIC_PRIVATE_DATA")
    );
    let secret = dir.path().join("secret.pem");
    std::fs::write(&secret, "SYNTHETIC_SECRET").unwrap();
    assert!(read_file(&registry, &secret, 1024).is_err());
    assert!(!walk(&registry, dir.path())
        .unwrap()
        .flatten()
        .any(|entry| entry.path() == secret));
}

#[cfg(unix)]
#[test]
fn links_cannot_bypass_the_grant_or_secret_policy() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    let registry = WorkspaceRegistry::default();
    registry.authorize(dir.path()).unwrap();
    let link = dir.path().join("innocent.txt");
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    assert!(read_file(&registry, &link, 1024).is_err());
    std::fs::remove_file(&link).unwrap();
    let secret = dir.path().join(".env");
    std::fs::write(&secret, "SYNTHETIC_SECRET").unwrap();
    std::os::unix::fs::symlink(secret, &link).unwrap();
    assert!(read_file(&registry, &link, 1024).is_err());
}

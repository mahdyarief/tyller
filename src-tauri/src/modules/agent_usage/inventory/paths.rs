use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::PROXY_ENV_KEYS;

pub(super) fn home_dir() -> Option<PathBuf> {
    for key in ["HOME", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

/// Known system bin locations and canonical per-user install bin locations.
fn approved_bin_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home {
        dirs.extend([
            home.join(".local").join("bin"),
            home.join(".cargo").join("bin"),
            home.join(".npm-global").join("bin"),
        ]);
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    dirs.iter()
        .filter_map(|path| canonical_dir(path))
        .filter(|path| !is_world_writable(path))
        .collect()
}

/// Install roots a symlink target may resolve into.
fn approved_roots(home: Option<&Path>) -> Vec<PathBuf> {
    let mut seeds: Vec<PathBuf> = [
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/usr/lib",
        "/usr/local",
        "/opt/homebrew",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home {
        seeds.extend([
            home.join(".local"),
            home.join(".cargo"),
            home.join(".npm-global"),
        ]);
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        seeds.push(PathBuf::from(appdata).join("npm"));
    }
    seeds.iter().filter_map(|path| canonical_dir(path)).collect()
}

fn canonical_dir(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().filter(|path| path.is_dir())
}

fn is_world_writable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o002 != 0)
            .unwrap_or(true)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Absolute PATH entry only when it resolves to an approved bin directory and
/// is not world-writable. The working directory plays no part: a folder
/// qualifies only by equalling one of the fixed approved bin locations.
pub(super) fn trusted_paths(env_path: Option<OsString>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let approved = approved_bin_dirs(home);
    let mut push = |candidate: PathBuf| {
        if !candidate.is_absolute() {
            return;
        }
        let Some(resolved) = canonical_dir(&candidate) else {
            return;
        };
        if !approved.iter().any(|dir| dir == &resolved) || is_world_writable(&resolved) {
            return;
        }
        if !dirs.contains(&resolved) {
            dirs.push(resolved);
        }
    };
    if let Some(env_path) = env_path {
        for entry in std::env::split_paths(&env_path) {
            push(entry);
        }
    }
    for path in &approved {
        push(path.clone());
    }
    dirs
}

fn candidate_names(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        vec![format!("{name}.exe"), name.to_string()]
    }
    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

pub(super) fn find_tool(name: &str, dirs: &[PathBuf], home: Option<&Path>) -> Option<PathBuf> {
    let approved = approved_bin_dirs(home);
    let roots = approved_roots(home);
    for dir in dirs {
        let Some(dir) = canonical_dir(dir) else {
            continue;
        };
        if !approved.iter().any(|allowed| allowed == &dir) || is_world_writable(&dir) {
            continue;
        }
        for file_name in candidate_names(name) {
            let candidate = dir.join(&file_name);
            if !is_executable_file(&candidate) {
                continue;
            }
            let Some(resolved) = fs::canonicalize(&candidate).ok() else {
                continue;
            };
            if !is_executable_file(&resolved) {
                continue;
            }
            if symlink_target_trusted(&resolved, &roots) {
                return Some(resolved);
            }
        }
    }
    None
}

fn symlink_target_trusted(resolved: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| resolved.starts_with(root))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Direct spawn (no shell), cleared environment (no PATH injection), safe
/// working directory and a bounded, drained pipe that never blocks the caller.
pub(super) fn cli_command(path: &Path, dirs: &[PathBuf]) -> Option<Command> {
    let path_env = std::env::join_paths(dirs).ok()?;
    let mut cmd = Command::new(path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear()
        .env("PATH", path_env);
    for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"]
        .into_iter()
        .chain(PROXY_ENV_KEYS)
    {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                cmd.env(key, value);
            }
        }
    }
    if let Some(parent) = path.parent() {
        cmd.current_dir(parent);
    }
    Some(cmd)
}

pub(super) fn read_bounded(mut pipe: impl Read, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    while buf.len() < max_bytes {
        let room = (max_bytes - buf.len()).min(chunk.len());
        match pipe.read(&mut chunk[..room]) {
            Ok(0) | Err(_) => break,
            Ok(read) => buf.extend_from_slice(&chunk[..read]),
        }
    }
    buf
}

/// Bounded stdout/stderr capture with a wait timeout and process-group kill,
/// so a descendant holding a pipe cannot pin a drain thread or read forever.

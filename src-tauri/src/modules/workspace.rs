use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tyller_workspace_core::paths::to_canon;

// Short TTL keeps the auth-check TOCTOU window tight while still coalescing the
// burst of canonicalize calls within a single panel refresh (~100ms).
const CANONICAL_TTL: Duration = Duration::from_secs(1);
const CANONICAL_CACHE_CAP: usize = 256;

struct CanonicalEntry {
    canonical: PathBuf,
    inserted_at: Instant,
}

/// How far a chain of derived roots may nest (a worktree of a worktree's repo).
const MAX_DERIVED_DEPTH: usize = 4;

/// One authorized place: the workspace it lives in and its canonical path in
/// that workspace's spelling, `/`-separated (`C:/Users/x` for a local
/// workspace on Windows, `/home/x` inside a WSL distro or on a remote host).
/// Keying grants by workspace keeps a root in one workspace from ever
/// covering the same text in another.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    pub env: WorkspaceEnv,
    pub path: String,
}

impl Location {
    /// The location a host path names: a `\\wsl.localhost\<distro>\...` or
    /// `\\wsl$\<distro>\...` path (verbatim or not) is inside that distro,
    /// anything else is local. `None` when the path is not valid Unicode: its
    /// lossy spelling could equal another, real path's, so it names nothing.
    pub fn of_host(path: &Path) -> Option<Self> {
        path.to_str()?;
        Some(location_of_canon(&to_canon(path), cfg!(windows)))
    }

    /// The location a canonical workspace path names. Inside a WSL distro,
    /// `/mnt/<drive>/...` is the Windows drive itself (drvfs), which the host
    /// reaches as `X:\\...`, so it is local: the same place `of_host` finds.
    pub fn in_workspace(env: &WorkspaceEnv, canonical: &str) -> Self {
        location_in_workspace(env, canonical, cfg!(windows))
    }

    /// True when `other` is this location or lies beneath it.
    pub fn contains(&self, other: &Location) -> bool {
        same_env(&self.env, &other.env) && path_within(&other.path, &self.path)
    }
}

fn inexact() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "path cannot be represented exactly",
    )
}

/// Pure, with `windows` a parameter, so the WSL spellings are tested on every
/// host. `canon` is a `to_canon` string.
fn location_of_canon(canon: &str, windows: bool) -> Location {
    if windows {
        for host in ["//wsl.localhost/", "//wsl$/"] {
            let Some(head) = canon.get(..host.len()) else {
                continue;
            };
            if !head.eq_ignore_ascii_case(host) {
                continue;
            }
            let rest = &canon[host.len()..];
            let (distro, tail) = rest.split_once('/').unwrap_or((rest, ""));
            if !distro.is_empty() {
                return Location {
                    env: WorkspaceEnv::Wsl {
                        distro: distro.to_string(),
                    },
                    path: format!("/{tail}"),
                };
            }
        }
    }
    Location {
        env: WorkspaceEnv::Local,
        path: canon.to_string(),
    }
}

/// Pure, with `windows` a parameter, like `location_of_canon`.
fn location_in_workspace(env: &WorkspaceEnv, canonical: &str, windows: bool) -> Location {
    if windows && matches!(env, WorkspaceEnv::Wsl { .. }) {
        if let Some(path) = drvfs_drive_path(canonical) {
            return Location {
                env: WorkspaceEnv::Local,
                path,
            };
        }
    }
    Location {
        env: env.clone(),
        path: canonical.to_string(),
    }
}

/// `/mnt/c` -> `C:/`, `/mnt/c/x` -> `C:/x`; `None` for anything else.
fn drvfs_drive_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/mnt/")?;
    let (drive, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let mut letters = drive.chars();
    let letter = letters.next().filter(char::is_ascii_alphabetic)?;
    if letters.next().is_some() {
        return None;
    }
    Some(format!("{}:/{tail}", letter.to_ascii_uppercase()))
}

/// True when the canonical workspace path `path` is `root` or lies beneath it.
pub(super) fn workspace_key(workspace: &WorkspaceEnv) -> String {
    match workspace {
        WorkspaceEnv::Local => "local".into(),
        WorkspaceEnv::Wsl { distro } => format!("wsl:{distro}"),
        WorkspaceEnv::Ssh { host } => format!("ssh:{host}"),
    }
}

pub fn within(env: &WorkspaceEnv, path: &str, root: &str) -> bool {
    Location::in_workspace(env, root).contains(&Location::in_workspace(env, path))
}

/// Whether two workspace paths are spelled as the same entry. On this
/// machine (local, WSL) by their host spelling, as before; on a server, where
/// there is no host spelling (every remote path resolves to the same
/// unreachable one), by the path itself.
pub fn same_spelling(env: &WorkspaceEnv, a: &str, b: &str) -> bool {
    if env.is_ssh() {
        a.trim_end_matches('/') == b.trim_end_matches('/')
    } else {
        resolve_path(a, env) == resolve_path(b, env)
    }
}

/// Whether `path` is absolute in its workspace: on a server it starts at
/// `/`, or at a drive (`C:/`) when the server runs Windows.
pub fn is_absolute_in(env: &WorkspaceEnv, path: &str) -> bool {
    if env.is_ssh() {
        let bytes = path.as_bytes();
        path.starts_with('/')
            || (bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\'))
    } else {
        resolve_path(path, env).is_absolute()
    }
}

/// WSL distro names are case-insensitive to `wsl.exe` and the UNC provider.
fn same_env(a: &WorkspaceEnv, b: &WorkspaceEnv) -> bool {
    match (a, b) {
        (WorkspaceEnv::Wsl { distro: a }, WorkspaceEnv::Wsl { distro: b }) => {
            a.eq_ignore_ascii_case(b)
        }
        _ => a == b,
    }
}

/// Component-wise prefix on `/`-separated paths: `/a/b` is within `/a`, but
/// `/a/bc` is not. A trailing separator on either side is ignored.
fn path_within(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    let path = path.trim_end_matches('/');
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Default)]
pub struct WorkspaceRegistry {
    roots: Mutex<HashSet<Location>>,
    /// Roots that exist only because another authorized root vouches for them
    /// (a linked worktree and its parent repository): child -> parent. They
    /// stop counting the moment they are revoked or the parent is no longer
    /// authorized.
    derived: Mutex<HashMap<Location, Location>>,
    canonical_cache: Mutex<HashMap<PathBuf, CanonicalEntry>>,
    /// The same short-lived cache for canonical workspace paths.
    workspace_cache: Mutex<HashMap<(WorkspaceEnv, String), (String, Instant)>>,
}

/// `path` canonicalized when it exists, otherwise its deepest existing ancestor
/// canonicalized with the missing tail re-attached: the form a grant on it was
/// stored under, even though the directory itself is gone.
pub(crate) fn canonical_or_resolved(path: &Path) -> PathBuf {
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cursor = path;
    loop {
        if let Ok(mut found) = std::fs::canonicalize(cursor) {
            for name in tail.iter().rev() {
                found.push(name);
            }
            return found;
        }
        match (cursor.file_name(), cursor.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cursor = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// A comparison key for a location: on Windows the verbatim prefix is dropped,
/// both separators are one, and case does not matter (all three are properties
/// of the file system there); elsewhere only a trailing separator is ignored.
/// Pure, with `windows` a parameter, so it is tested on every host.
/// How a grant is matched when revoking: local paths on Windows compare like
/// that file system does; paths inside a distro are Linux paths.
fn location_key(location: &Location) -> String {
    let windows = cfg!(windows) && location.env == WorkspaceEnv::Local;
    normalize_location(&location.path, windows)
}

fn normalize_location(path: &str, windows: bool) -> String {
    if !windows {
        return path.trim_end_matches('/').to_string();
    }
    let stripped = if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    };
    stripped
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn covered(
    target: &Location,
    roots: &HashSet<Location>,
    derived: &HashMap<Location, Location>,
    depth: usize,
) -> bool {
    if roots.iter().any(|root| root.contains(target)) {
        return true;
    }
    if depth >= MAX_DERIVED_DEPTH {
        return false;
    }
    derived
        .iter()
        .any(|(child, parent)| child.contains(target) && covered(parent, roots, derived, depth + 1))
}

impl WorkspaceRegistry {
    pub fn authorize<P: AsRef<Path>>(&self, path: P) -> std::io::Result<PathBuf> {
        let canonical = std::fs::canonicalize(path.as_ref())?;
        let location = Location::of_host(&canonical).ok_or_else(inexact)?;
        let mut set = self.roots.lock().expect("workspace registry poisoned");
        set.insert(location);
        Ok(canonical)
    }

    /// Authorizes `path` in `env` and returns its canonical workspace path.
    /// Local and WSL paths are resolved on this machine, as `authorize`
    /// does. A server's folder is resolved on the server (it must be a
    /// directory), and the host's agent is then confined to every root
    /// authorized on it, now and after each reconnect.
    pub fn authorize_in(&self, env: &WorkspaceEnv, path: &str) -> std::io::Result<String> {
        let WorkspaceEnv::Ssh { host } = env else {
            let canonical = self.authorize(resolve_path(path, env))?;
            return Ok(crate::modules::fs::to_canon(&canonical));
        };
        let registry = crate::modules::remote::registry::global()
            .ok_or_else(|| crate::modules::remote::registry::not_connected(host))?;
        let canonical = registry.canonical_dir(host, path)?;
        let roots = {
            let mut set = self.roots.lock().expect("workspace registry poisoned");
            set.insert(Location {
                env: env.clone(),
                path: canonical.clone(),
            });
            let mut roots: Vec<String> = set
                .iter()
                .filter(|root| root.env == *env)
                .map(|root| root.path.clone())
                .collect();
            roots.sort();
            roots
        };
        registry.set_roots(host, roots)?;
        Ok(canonical)
    }

    pub fn is_authorized(&self, target: &Path) -> bool {
        let set = self.roots.lock().expect("workspace registry poisoned");
        let derived = self.derived.lock().expect("workspace registry poisoned");
        Location::of_host(target).is_some_and(|target| covered(&target, &set, &derived, 0))
    }

    /// Authorizes `child` on the strength of `parent`, which must itself be
    /// authorized. Revoking the child (or losing the parent) removes the grant.
    ///
    /// A child that is already authorized, by a root or by a live grant, keeps
    /// what it has: replacing `task -> main` by `task -> task`, as listing the
    /// worktrees from inside the task itself would, leaves a grant whose parent
    /// covers nothing. The checks and the insertion share one critical section.
    pub fn authorize_derived(&self, child: &Path, parent: &Path) -> std::io::Result<PathBuf> {
        let child = std::fs::canonicalize(child)?;
        let parent = Location::of_host(&std::fs::canonicalize(parent)?).ok_or_else(inexact)?;
        let child_location = Location::of_host(&child).ok_or_else(inexact)?;
        let roots = self.roots.lock().expect("workspace registry poisoned");
        let mut derived = self.derived.lock().expect("workspace registry poisoned");
        if !covered(&parent, &roots, &derived, 0) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "parent is not an authorized root",
            ));
        }
        if !covered(&child_location, &roots, &derived, 0) {
            derived.insert(child_location, parent);
        }
        Ok(child)
    }

    /// Drops a derived grant. The path need not exist any more, and may be
    /// spelled differently from the canonical form the grant was stored under
    /// (git prints `C:/Users/x/wt`; the registry holds `\\?\C:\Users\x\wt`).
    pub fn revoke_derived(&self, child: &Path) -> bool {
        let wanted: Vec<(WorkspaceEnv, String)> = [
            Location::of_host(child),
            Location::of_host(&canonical_or_resolved(child)),
        ]
        .into_iter()
        .flatten()
        .map(|location| {
            let key = location_key(&location);
            (location.env, key)
        })
        .collect();
        let mut derived = self.derived.lock().expect("workspace registry poisoned");
        let before = derived.len();
        derived.retain(|key, _| {
            let spelled = location_key(key);
            !wanted
                .iter()
                .any(|(env, path)| same_env(env, &key.env) && *path == spelled)
        });
        derived.len() != before
    }

    /// Whether the canonical workspace path `canonical` in `env` lies inside
    /// an authorized root.
    pub fn covers(&self, env: &WorkspaceEnv, canonical: &str) -> bool {
        let set = self.roots.lock().expect("workspace registry poisoned");
        let derived = self.derived.lock().expect("workspace registry poisoned");
        covered(&Location::in_workspace(env, canonical), &set, &derived, 0)
    }

    /// `ws.canonicalize(path)`, coalesced over the same short window as
    /// `canonicalize_cached`.
    pub fn canonicalize_in(
        &self,
        ws: &dyn tyller_workspace_core::workspace::Workspace,
        path: &str,
    ) -> std::io::Result<String> {
        let key = (ws.env().clone(), path.to_string());
        {
            let cache = self
                .workspace_cache
                .lock()
                .expect("canonical cache poisoned");
            if let Some((canonical, at)) = cache.get(&key) {
                if at.elapsed() < CANONICAL_TTL {
                    return Ok(canonical.clone());
                }
            }
        }
        let canonical = ws.canonicalize(path)?;
        let mut cache = self
            .workspace_cache
            .lock()
            .expect("canonical cache poisoned");
        if cache.len() >= CANONICAL_CACHE_CAP {
            cache.retain(|_, (_, at)| at.elapsed() < CANONICAL_TTL);
            if cache.len() >= CANONICAL_CACHE_CAP {
                cache.clear();
            }
        }
        cache.insert(key, (canonical.clone(), Instant::now()));
        Ok(canonical)
    }

    pub fn canonicalize_cached<P: AsRef<Path>>(&self, path: P) -> std::io::Result<PathBuf> {
        let key = path.as_ref().to_path_buf();
        {
            let cache = self
                .canonical_cache
                .lock()
                .expect("canonical cache poisoned");
            if let Some(entry) = cache.get(&key) {
                if entry.inserted_at.elapsed() < CANONICAL_TTL {
                    return Ok(entry.canonical.clone());
                }
            }
        }
        let canonical = std::fs::canonicalize(&key)?;
        let mut cache = self
            .canonical_cache
            .lock()
            .expect("canonical cache poisoned");
        if cache.len() >= CANONICAL_CACHE_CAP {
            cache.retain(|_, entry| entry.inserted_at.elapsed() < CANONICAL_TTL);
            if cache.len() >= CANONICAL_CACHE_CAP {
                cache.clear();
            }
        }
        cache.insert(
            key,
            CanonicalEntry {
                canonical: canonical.clone(),
                inserted_at: Instant::now(),
            },
        );
        Ok(canonical)
    }
}

mod launch;
pub use launch::*;

// The AppImage environment is undone where the shell command is built.
pub use tyller_pty_core::appimage::appimage_env_overrides;
#[cfg(target_os = "linux")]
pub use tyller_pty_core::appimage::compute_appimage_env_overrides;

// The environment model and its path mapping live in the Tauri-free core so
// the remote agent can share them.
pub use tyller_workspace_core::env::{resolve_path, WorkspaceEnv};

// specta::Type for WorkspaceEnv/SshHost is derived in tyller-workspace-core (feature "specta").

#[cfg(windows)]
pub use tyller_workspace_core::env::{
    validate_wsl_distro_name, wsl_drvfs_to_windows, wsl_path_to_host, wsl_path_to_unc,
};

/// Bridge between the Tauri-free core env (used by commands) and the
/// persisted state env (used by workspace_state). Both carry the same wire
/// shapes, so conversion goes through JSON to stay exact.
pub(crate) fn core_env(
    env: &tyller_state::workspace::WorkspaceEnv,
) -> tyller_workspace_core::env::WorkspaceEnv {
    serde_json::from_value(serde_json::to_value(env).expect("env is serializable"))
        .expect("core and state env wire shapes match")
}

pub fn backend_for(
    env: &WorkspaceEnv,
) -> std::sync::Arc<dyn tyller_workspace_core::workspace::Workspace> {
    match env {
        // The host's live connection; anything else is `NotConnected`,
        // never this machine.
        WorkspaceEnv::Ssh { host } => match crate::modules::remote::registry::global()
            .and_then(|registry| registry.workspace(host))
        {
            Some(workspace) => workspace,
            None => std::sync::Arc::new(tyller_workspace_core::unavailable::Unavailable::new(
                env.clone(),
                format!("not connected to {host}"),
            )),
        },
        _ => std::sync::Arc::new(tyller_workspace_core::host::HostWorkspace::new(env.clone())),
    }
}

mod distros;
pub use distros::*;

/// IPC entry points whose names are fixed by the frontend but whose blocking
/// counterparts are also called synchronously from the PTY spawn path.
pub mod ipc {
    #[tauri::command]
    #[specta::specta]
    pub async fn wsl_home(distro: String) -> Result<String, String> {
        crate::modules::fs::blocking(move || super::wsl_home(distro)).await
    }
}

#[cfg(all(test, windows))]
mod tests;

#[cfg(test)]
mod auth_tests;

#[cfg(all(test, target_os = "linux"))]
mod appimage_tests;

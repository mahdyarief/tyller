//! Linked worktrees for tasks: listing, creating (with a collision-safe
//! default location under the app's data directory and optional copying of
//! ignored files such as `.env`), removing with an explicit dirty / unmerged
//! report, and pruning. Every worktree root that git hands back is authorized
//! only as a root derived from its parent repository.

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::modules::git::checkpoint::{ChangedPath, Skipped};
use crate::modules::git::diff::FileStatus;
use crate::modules::git::errors::{GitError, Result};
use crate::modules::git::plumbing::{
    branch_exists, check_branch_name, common_dir, head_commit_opt, open_worktree, os_args,
    resolve_commit, run, run_ok, stdout_text,
};
use crate::modules::git::process::{ensure_success, run_git, run_git_capped};
use crate::modules::git::refs;
use crate::modules::git::types::{DEFAULT_TIMEOUT_SECS, NETWORK_TIMEOUT_SECS};
use crate::modules::git::utils::{canonical_dir, ResolvedGitDirectory};
use crate::modules::workspace::{resolve_path, WorkspaceEnv, WorkspaceRegistry};

const MAX_INCLUDE_PATTERNS: usize = 64;
const MAX_INCLUDE_FILES: usize = 200;
const MAX_INCLUDE_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_INCLUDE_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INCLUDE_WALK_ENTRIES: usize = 100_000;
const MAX_DIRTY_REPORTED: usize = 50;

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeEntry {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub prunable: bool,
    pub prunable_reason: Option<String>,
    pub is_main: bool,
    pub exists: bool,
}

/// Parses `git worktree list --porcelain`: blank-line separated blocks of
/// `key value` lines.
pub fn parse_worktree_list(text: &str) -> Vec<WorktreeEntry> {
    let mut entries: Vec<WorktreeEntry> = Vec::new();
    let mut current: Option<WorktreeEntry> = None;
    let flush = |entries: &mut Vec<WorktreeEntry>, current: &mut Option<WorktreeEntry>| {
        if let Some(entry) = current.take() {
            entries.push(entry);
        }
    };
    for line in text.lines() {
        if line.is_empty() {
            flush(&mut entries, &mut current);
            continue;
        }
        let (key, value) = match line.split_once(' ') {
            Some((key, value)) => (key, Some(value)),
            None => (line, None),
        };
        if key == "worktree" {
            flush(&mut entries, &mut current);
            current = Some(WorktreeEntry {
                path: value.unwrap_or_default().to_string(),
                branch: None,
                head: None,
                detached: false,
                bare: false,
                locked: false,
                lock_reason: None,
                prunable: false,
                prunable_reason: None,
                is_main: entries.is_empty(),
                exists: true,
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        match key {
            "HEAD" => entry.head = value.map(str::to_string),
            "branch" => {
                entry.branch =
                    value.map(|v| v.strip_prefix("refs/heads/").unwrap_or(v).to_string());
            }
            "detached" => entry.detached = true,
            "bare" => entry.bare = true,
            "locked" => {
                entry.locked = true;
                entry.lock_reason = value.filter(|v| !v.is_empty()).map(str::to_string);
            }
            "prunable" => {
                entry.prunable = true;
                entry.prunable_reason = value.filter(|v| !v.is_empty()).map(str::to_string);
            }
            _ => {}
        }
    }
    flush(&mut entries, &mut current);
    entries
}

fn list_entries(repo: &ResolvedGitDirectory) -> Result<Vec<WorktreeEntry>> {
    let output = run_ok(
        repo,
        os_args(["worktree", "list", "--porcelain"]),
        "git worktree list failed",
    )?;
    let mut entries = parse_worktree_list(&String::from_utf8_lossy(&output.stdout));
    for entry in &mut entries {
        entry.exists = entry_exists(&repo.workspace, &entry.path);
    }
    Ok(entries)
}

/// Whether a path git printed exists. Git prints paths in its own environment
/// (Linux paths inside WSL), so they are mapped to the host before being
/// looked up.
fn entry_exists(workspace: &WorkspaceEnv, path: &str) -> bool {
    if workspace.is_ssh() {
        return crate::modules::workspace::backend_for(workspace)
            .metadata(path)
            .map(|m| m.kind == tyller_workspace_core::workspace::EntryKind::Dir)
            .unwrap_or(false);
    }
    resolve_path(path, workspace).is_dir()
}

const WSL_WORKTREES_UNSUPPORTED: &str =
    "creating and removing worktrees is not supported in WSL workspaces yet";

/// A linked worktree is trusted only if its `.git` file points back into this
/// repository's `worktrees/` administrative area.
fn backlinks_to(worktree: &Path, common: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(worktree.join(".git")) else {
        return false;
    };
    let Some(target) = text.trim().strip_prefix("gitdir:") else {
        return false;
    };
    let target = PathBuf::from(target.trim());
    let target = std::fs::canonicalize(&target).unwrap_or(target);
    target.starts_with(common.join("worktrees"))
}

fn authorize_linked(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    common: &Path,
    entry: &WorktreeEntry,
) {
    if entry.is_main || entry.bare || !entry.exists {
        return;
    }
    let path = Path::new(&entry.path);
    if backlinks_to(path, common) {
        let _ = registry.authorize_derived(path, &repo.local_path);
    }
}

pub fn list(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    workspace: &WorkspaceEnv,
) -> Result<Vec<WorktreeEntry>> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    let entries = list_entries(&repo)?;
    if !workspace.is_wsl() {
        let common = common_dir(&repo)?;
        for entry in &entries {
            authorize_linked(registry, &repo, &common, entry);
        }
    }
    Ok(entries)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum WorktreeBranch {
    NewBranch { name: String },
    ExistingBranch { name: String },
    Detach,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAddRequest {
    /// Absolute location. Omitted: `<worktrees dir>/<project>/<task>`.
    pub path: Option<String>,
    /// Names the default location; ignored when `path` is given.
    pub task_slug: Option<String>,
    pub branch: WorktreeBranch,
    /// Start point for a new branch or a detached HEAD (default `HEAD`).
    pub base: Option<String>,
    /// Glob patterns (relative to the repository root) of files to copy into
    /// the new worktree even though git ignores them, e.g. `.env`.
    #[serde(default)]
    pub include: Vec<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAdded {
    pub path: String,
    pub branch: Option<String>,
    pub head: String,
    pub detached: bool,
    pub copied: Vec<String>,
    pub skipped: Vec<Skipped>,
    /// A copy budget (files, bytes or directory entries) ran out.
    pub include_truncated: bool,
}

fn has_glob_meta(pattern: &str) -> bool {
    pattern.contains(['*', '?', '[', '{'])
}

/// A pattern may only name something inside the repository: relative, no `..`,
/// not a negation, not git's own directory.
pub fn validate_include_pattern(pattern: &str) -> std::result::Result<(), String> {
    if pattern.is_empty() || pattern.len() > 256 {
        return Err("empty or oversized pattern".into());
    }
    if pattern.contains('\0') || pattern.chars().any(|c| c.is_control()) {
        return Err("control characters".into());
    }
    if pattern.starts_with('!') || pattern.starts_with('/') || pattern.starts_with('\\') {
        return Err("must be relative".into());
    }
    let bytes = pattern.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err("drive paths are not allowed".into());
    }
    if pattern.contains('\\') {
        return Err("use forward slashes".into());
    }
    let mut parts = pattern.split('/').peekable();
    while let Some(part) = parts.next() {
        if part == ".." || part == "." {
            return Err("path traversal".into());
        }
        if part.eq_ignore_ascii_case(".git") {
            return Err("git internals".into());
        }
        if part.is_empty() && parts.peek().is_some() {
            return Err("empty path component".into());
        }
    }
    Ok(())
}

/// The leading directory components of `pattern` that contain no wildcard: the
/// only subtree that needs walking.
pub fn static_prefix(pattern: &str) -> String {
    let parts: Vec<&str> = pattern.split('/').collect();
    let mut prefix: Vec<&str> = Vec::new();
    for part in &parts[..parts.len().saturating_sub(1)] {
        if has_glob_meta(part) {
            break;
        }
        prefix.push(part);
    }
    prefix.join("/")
}

fn default_location_slug(repo_path: &Path) -> String {
    let name = repo_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in repo_path.to_string_lossy().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{}-{:06x}", refs::slugify(&name, 40), hash & 0x00ff_ffff)
}

/// Atomically claims `<parent>/<name>` (or `<name>-2`, `-3`, ...) by creating
/// it; two tasks racing for one name get different directories.
pub fn claim_directory(parent: &Path, name: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    for attempt in 1..=1000u32 {
        let candidate = if attempt == 1 {
            parent.join(name)
        } else {
            parent.join(format!("{name}-{attempt}"))
        };
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free worktree directory name",
    ))
}

/// The deepest existing ancestor of `path`, canonicalized.
fn existing_ancestor(path: &Path) -> io::Result<PathBuf> {
    let mut cursor = path;
    loop {
        match std::fs::canonicalize(cursor) {
            Ok(found) => return Ok(found),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                cursor = cursor.parent().ok_or(e)?;
            }
            Err(e) => return Err(e),
        }
    }
}

struct Target {
    path: PathBuf,
    /// We created the directory and must remove it again if git fails.
    claimed: bool,
}

fn choose_target(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    main_path: &Path,
    worktrees_dir: &Path,
    request: &WorktreeAddRequest,
) -> Result<Target> {
    match request.path.as_deref().filter(|p| !p.is_empty()) {
        Some(raw) => {
            let path = PathBuf::from(raw);
            if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
                return Err(GitError::InvalidPath(raw.to_string()));
            }
            let ancestor = existing_ancestor(&path)?;
            if !registry.is_authorized(&ancestor) {
                return Err(GitError::PathOutsideWorkspace(ancestor));
            }
            let resolved = ancestor.join(
                path.strip_prefix(existing_prefix(&path))
                    .unwrap_or(Path::new("")),
            );
            if resolved.starts_with(&repo.local_path) || repo.local_path.starts_with(&resolved) {
                return Err(GitError::InvalidPath(format!(
                    "{raw} overlaps the repository"
                )));
            }
            if path.exists() && std::fs::read_dir(&path)?.next().is_some() {
                return Err(GitError::InvalidPath(format!("{raw} is not empty")));
            }
            Ok(Target {
                path,
                claimed: false,
            })
        }
        None => {
            let task = refs::slugify(request.task_slug.as_deref().unwrap_or("task"), 48);
            let parent = worktrees_dir.join(default_location_slug(main_path));
            let claimed = claim_directory(&parent, &task)?;
            Ok(Target {
                path: claimed,
                claimed: true,
            })
        }
    }
}

/// The longest prefix of `path` that exists on disk.
fn existing_prefix(path: &Path) -> PathBuf {
    let mut cursor = path;
    while !cursor.exists() {
        match cursor.parent() {
            Some(parent) => cursor = parent,
            None => break,
        }
    }
    cursor.to_path_buf()
}

mod add;
pub(crate) use add::add_claimed;
use add::open_new;
pub use add::*;

mod includes;
pub(crate) use includes::copy_ignored_included;
pub(crate) use includes::create_dirs_confined;
pub use includes::*;

mod ignored;
pub(crate) use ignored::probe_conclusive;
#[cfg(test)]
use ignored::MAX_IGNORED_SAMPLE;
use ignored::REGENERABLE;
pub use ignored::*;

mod remove;
pub(crate) use remove::inspect_removal;
pub use remove::*;

#[cfg(test)]
#[path = "tests/worktree.rs"]
mod tests;

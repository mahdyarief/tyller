//! Per-agent-turn checkpoints. A checkpoint is a commit object reachable only
//! from `refs/tyller/checkpoints/<task>/<turn>`, built from a private copy of
//! the index, so the user's index, HEAD, branches and working files are never
//! touched by creating one. Restoring does write the working tree (and syncs the
//! index entries of the files it changed), but only the paths that differ.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::modules::git::diff::{parse_raw_numstat_z, DiffFileSummary, FileStatus};
use crate::modules::git::errors::{GitError, Result};
use crate::modules::git::plumbing::{
    git_dir, head_commit_opt, lock_for_repo, open_worktree, os_args, run, run_ok, stdout_text,
    verify_tree,
};
use crate::modules::git::process::{ensure_success, run_git_with, RunOptions};
use crate::modules::git::refs;
use crate::modules::git::types::{GitOutput, MAX_OUTPUT_BYTES, NETWORK_TIMEOUT_SECS};
use crate::modules::git::utils::ResolvedGitDirectory;
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};

/// Snapshot passes before giving up on a quiet moment. Each extra pass costs a
/// stat walk, not a rehash, because the private index already knows every file.
const MAX_PASSES: u32 = 3;
/// Extra attempts per pass on top of one per excluded file.
const ADD_ATTEMPTS: u32 = 3;
const MAX_VANISHED_FILES: usize = 50;
const MAX_UNSTABLE_REPORTED: usize = 50;
const INDEX_SYNC_CHUNK: usize = 100;
const MAX_DIRTY_REPORTED: usize = 200;
const SNAPSHOT_TIMEOUT_SECS: u64 = NETWORK_TIMEOUT_SECS;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) const WORKTREE_ID_FILE: &str = "tyller-worktree-id";
/// The id file and the refs of a worktree that Terax made checkpoints in.
const OLD_WORKTREE_ID_FILE: &str = "terax-worktree-id";
const OLD_REFS: &str = "refs/terax/";
const LAST_RESTORE_FILE: &str = "tyller-last-restore";
const NO_HOOKS_DIR: &str = "tyller-no-hooks";

static ID_LOCK: Mutex<()> = Mutex::new(());

/// A worktree's private git directory (`.git`, or `.git/worktrees/<name>`) and
/// what checkpoints keep in it: an empty hooks directory, the worktree's random
/// id and the marker of the last restore. It moves with the worktree, so
/// renaming or moving the directory does not orphan anything.
pub(super) struct Admin {
    dir: PathBuf,
    hooks: PathBuf,
}

/// Once per worktree: its id and the repository's refs from before the rename
/// are copied to the new names, so earlier checkpoints stay listed. The old
/// ones are left as they are.
fn carry_old_name(repo: &ResolvedGitDirectory, dir: &Path) {
    let (new, old) = (dir.join(WORKTREE_ID_FILE), dir.join(OLD_WORKTREE_ID_FILE));
    if new.exists() || !old.exists() {
        return;
    }
    let listed = run_ok(
        repo,
        os_args([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            OLD_REFS,
        ]),
        "git for-each-ref failed",
    );
    if let Ok(output) = listed {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some((name, commit)) = line.split_once(' ') else {
                continue;
            };
            let renamed = name.replacen(OLD_REFS, "refs/tyller/", 1);
            // The empty old value creates the ref only where there is none.
            let _ = run_ok(
                repo,
                os_args(["update-ref", renamed.as_str(), commit, ""]),
                "git update-ref failed",
            );
        }
    }
    // Last: the new id file is the mark that this is done.
    let _ = std::fs::copy(&old, &new);
}

pub(super) fn is_valid_worktree_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Admin {
    pub(super) fn new(repo: &ResolvedGitDirectory) -> Result<Self> {
        let dir = git_dir(repo)?;
        carry_old_name(repo, &dir);
        let hooks = dir.join(NO_HOOKS_DIR);
        Ok(Self { dir, hooks })
    }

    /// `args` behind the plumbing config (see `plumbing_config`); makes sure the
    /// empty hooks directory exists.
    pub(super) fn plumb(&self, args: Vec<OsString>) -> Result<Vec<OsString>> {
        std::fs::create_dir_all(&self.hooks)?;
        Ok(with_plumbing_config(&self.hooks, args))
    }

    /// The id, if this worktree ever made a checkpoint. Reading never writes.
    pub(super) fn existing_worktree_id(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join(WORKTREE_ID_FILE))
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| is_valid_worktree_id(t))
    }

    /// The id every checkpoint of this worktree is stamped with, created once
    /// from the system's random source and kept in the git directory.
    pub(super) fn worktree_id(&self) -> Result<String> {
        let read = || self.existing_worktree_id();
        if let Some(id) = read() {
            return Ok(id);
        }
        let _guard = ID_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = read() {
            return Ok(id);
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)
            .map_err(|e| GitError::command("git checkpoint", format!("no random source: {e}")))?;
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        publish_worktree_id(&self.dir, &id, &|from, to| std::fs::hard_link(from, to))?;
        read()
            .ok_or_else(|| GitError::command("git checkpoint", "could not record the worktree id"))
    }
}

/// Writes `id` to the worktree-id file without ever replacing an existing one.
/// The preferred way is to write the id whole under a temporary name and hard
/// link it into place, so a reader never sees half an id. File systems without
/// hard links (FAT32, exFAT, some network mounts) fall back to creating the
/// final file exclusively; a reader that catches it half written rejects it,
/// because a valid id is exactly 32 hex digits, and a lost race is not an error
/// either way.
fn publish_worktree_id(
    dir: &Path,
    id: &str,
    link: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io::Write;
    let path = dir.join(WORKTREE_ID_FILE);
    let staging = dir.join(format!("{WORKTREE_ID_FILE}.{id}"));
    std::fs::write(&staging, id)?;
    let linked = link(&staging, &path);
    let _ = std::fs::remove_file(&staging);
    match linked {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => file.write_all(id.as_bytes()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e),
        },
    }
}

/// Gives the private copy of the index the real one's modification time.
///
/// Git trusts an entry's cached stat data only if the entry is older than the
/// index file itself ("racy git"): a file rewritten within the timestamp
/// granularity of the moment it was indexed, with the same size, looks unchanged
/// otherwise. A plain copy carries a fresh mtime and would hide exactly those
/// edits. The copy of a read-only index is read-only too, so it is made
/// owner-writable first (only that bit: never group or world).
fn keep_modification_time(real: &Path, copy: &Path) -> std::io::Result<()> {
    let modified = std::fs::metadata(real)?.modified()?;
    make_owner_writable(copy)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(copy)?
        .set_modified(modified)
}

#[cfg(unix)]
fn make_owner_writable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    std::fs::set_permissions(path, permissions)
}

#[cfg(windows)]
#[allow(
    clippy::permissions_set_readonly_false,
    reason = "on Windows this only clears FILE_ATTRIBUTE_READONLY of our own private copy"
)]
fn make_owner_writable(path: &Path) -> std::io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions)
}

#[cfg(not(any(unix, windows)))]
fn make_owner_writable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// A throwaway index file inside the git directory, removed on drop.
pub(super) struct TempIndex {
    path: PathBuf,
    hooks: PathBuf,
    pub(super) timeout_secs: u64,
}

impl TempIndex {
    /// Seeds the copy from the real index when there is one, so unchanged files
    /// are recognized by their cached stat data and never rehashed.
    pub(super) fn seeded(repo: &ResolvedGitDirectory) -> Result<Self> {
        let admin = Admin::new(repo)?;
        std::fs::create_dir_all(&admin.hooks)?;
        let dir = admin.dir;
        let unique = format!(
            "tyller-snapshot-{}-{}-{}.index",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        // Built before anything can fail, so `Drop` removes the copy on every path.
        let temp = Self {
            path: dir.join(unique),
            hooks: admin.hooks,
            timeout_secs: SNAPSHOT_TIMEOUT_SECS,
        };
        let real = dir.join("index");
        if real.is_file() {
            std::fs::copy(&real, &temp.path)?;
            if keep_modification_time(&real, &temp.path).is_err() {
                // A copy that cannot be dated like the original would hide edits
                // (see `keep_modification_time`). An index that knows nothing is
                // slower, since every file is read again, but exact.
                let _ = std::fs::remove_file(&temp.path);
            }
        }
        Ok(temp)
    }

    pub(super) fn empty(repo: &ResolvedGitDirectory) -> Result<Self> {
        let temp = Self::seeded(repo)?;
        let _ = std::fs::remove_file(&temp.path);
        Ok(temp)
    }

    fn options(&self, stdin: Option<Vec<u8>>) -> RunOptions {
        RunOptions {
            env: vec![(
                OsString::from("GIT_INDEX_FILE"),
                crate::modules::git::utils::git_arg(&self.path),
            )],
            stdin,
            stdout_cap: 0,
        }
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let mut lock = self.path.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

/// Config for every plumbing call a checkpoint makes: no filesystem-monitor
/// daemon is started or consulted, no hook of the user's can run (`hooks` is a
/// real, empty directory, which every platform resolves the same way), and a
/// file with mixed line endings is snapshotted instead of failing
/// `core.safecrlf`.
pub fn plumbing_config(hooks: &Path) -> Vec<OsString> {
    let mut hooks_arg = OsString::from("core.hooksPath=");
    hooks_arg.push(crate::modules::git::utils::git_arg(hooks));
    let mut args = os_args(["-c", "core.fsmonitor=false", "-c"]);
    args.push(hooks_arg);
    args.extend(os_args(["-c", "core.safecrlf=false"]));
    args
}

fn with_plumbing_config(hooks: &Path, args: Vec<OsString>) -> Vec<OsString> {
    let mut full = plumbing_config(hooks);
    full.extend(args);
    full
}

/// The modification time of a freshly seeded private index (test hook).
#[cfg(test)]
pub(crate) fn seeded_index_mtime_for_tests(
    repo: &ResolvedGitDirectory,
) -> Result<std::time::SystemTime> {
    let temp = TempIndex::seeded(repo)?;
    Ok(std::fs::metadata(&temp.path)?.modified()?)
}

pub(super) fn run_indexed(
    repo: &ResolvedGitDirectory,
    temp: &TempIndex,
    args: Vec<OsString>,
    stdin: Option<Vec<u8>>,
) -> Result<GitOutput> {
    run_git_with(
        &repo.workspace,
        Some(&repo.git_path),
        with_plumbing_config(&temp.hooks, args),
        temp.timeout_secs,
        temp.options(stdin),
    )
}
mod snapshot;
pub(super) use snapshot::ensure_supported;
pub(super) use snapshot::is_under;
use snapshot::reported;
pub(super) use snapshot::review_snapshot;
pub(super) use snapshot::snapshot_index;
use snapshot::write_tree;
pub use snapshot::*;

mod create;
pub(crate) use create::task_snapshot;
use create::write_commit;
#[cfg(test)]
use create::LIMITS;
pub use create::*;

mod listing;
use listing::clear_last_restore;
use listing::left_out_lines;
pub(super) use listing::left_out_of;
use listing::list_for;
use listing::list_records;
use listing::read_last_restore;
use listing::write_last_restore;
use listing::WORKTREE_MARK;
pub use listing::*;

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangedPath {
    pub path: String,
    pub status: FileStatus,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RestoreRefusal {
    /// Files changed since the latest checkpoint, or since the last restore
    /// when that is newer; restoring would lose them.
    ChangedSinceLatest,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReport {
    pub restored: bool,
    pub refusal: Option<RestoreRefusal>,
    pub latest_ref: Option<String>,
    /// What the working tree was compared against: the last restore's target
    /// when a restore happened after the latest checkpoint, else `latest_ref`.
    pub baseline_ref: Option<String>,
    /// Files that differ between the working tree and the baseline (capped at
    /// `MAX_DIRTY_REPORTED`).
    pub dirty: Vec<ChangedPath>,
    pub dirty_total: u32,
    pub written: u32,
    pub removed: u32,
    pub skipped: Vec<Skipped>,
    /// HEAD is not where it was when the checkpoint was taken (the agent
    /// committed, or switched branches). Commits are left alone.
    pub head_moved: bool,
    /// Index entries of the touched paths were reset to HEAD.
    pub index_synced: bool,
    pub consistent: bool,
    /// Files that kept changing under the pre-restore snapshot and were left
    /// out of it.
    pub unstable_paths: Vec<String>,
    /// The working tree as it was before this restore, kept under a ref so the
    /// restore can be undone by restoring this ref. Present whenever the
    /// restore could drop work that no checkpoint holds.
    pub safety: Option<SafetySnapshot>,
    pub atomic: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SafetySnapshot {
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub commit: String,
    pub tree: String,
}

mod restore;
pub(super) use restore::diff_trees;
pub(super) use restore::remove_tracked_path;
pub(super) use restore::sync_index_to_head;
pub(super) use restore::way_is_clear;
pub use restore::*;

#[cfg(test)]
#[path = "tests/checkpoint.rs"]
mod tests;

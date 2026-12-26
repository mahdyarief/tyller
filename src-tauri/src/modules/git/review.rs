//! Review-view backend: diff scopes, per-file summaries and structured hunks,
//! and per-hunk stage / unstage / revert. The parsing and patch building live
//! in `diff.rs` and `patch.rs`; this file only decides which git commands to run
//! and enforces the caps and the refusals.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::modules::git::checkpoint;
use crate::modules::git::diff::{
    self, count_lines, looks_binary, parse_unified, DiffFileSummary, DiffHunk, DiffTotals,
    FileStatus, ParsedFileDiff,
};
use crate::modules::git::errors::{GitError, Result};
use crate::modules::git::patch::{build_patch, Anchor, HunkPick, PatchError};
use crate::modules::git::plumbing::{
    empty_tree, forward_slashes, git_dir, head_commit_opt, lock_for_repo, open_worktree, os_args,
    relative_spec, resolve_commit, resolve_commit_opt, run, run_ok, stdout_text, verify_tree,
};
use crate::modules::git::process::{
    decode_text, ensure_success, run_git_capped, run_git_with, RunOptions,
};
use crate::modules::git::types::{GitOutput, TextSource, DEFAULT_TIMEOUT_SECS, MAX_OUTPUT_BYTES};
use crate::modules::git::utils::ResolvedGitDirectory;
use crate::modules::workspace::{backend_for, resolve_path, WorkspaceEnv, WorkspaceRegistry};
use tyller_workspace_core::workspace::{EntryKind, Meta, ReadRequest};

const SUMMARY_CAP_BYTES: usize = 4 * 1024 * 1024;
const PATCH_CAP_BYTES: usize = MAX_OUTPUT_BYTES;
const CONTENT_CAP_BYTES: u64 = 1024 * 1024;
const UNTRACKED_LIST_CAP_BYTES: usize = 1024 * 1024;
const MAX_UNTRACKED_FILES: usize = 2000;
const UNTRACKED_COUNT_FILES: usize = 300;
const UNTRACKED_COUNT_FILE_MAX: u64 = 1024 * 1024;
const UNTRACKED_COUNT_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
/// Lines of one file's diff sent over IPC (each costs about 100 bytes of JSON),
/// for synthesized and git-produced diffs alike.
pub(super) const MAX_DIFF_LINES: usize = 20_000;
const MAX_SYNTH_LINES: usize = MAX_DIFF_LINES;

pub use tyller_state::review::{
    ApplyMode, ApplySelection, CheckpointEndpoint, DiffSide, GitDiffScope, HunkSelection,
};
#[derive(Debug, Clone)]
pub struct ResolvedScope {
    pub diff_args: Vec<OsString>,
    pub from: DiffSide,
    pub to: DiffSide,
    pub untracked: bool,
    pub merge_base: Option<String>,
    /// What one of two compared snapshots does not hold.
    pub(super) left_out: Vec<String>,
}

pub fn resolve_scope(repo: &ResolvedGitDirectory, scope: &GitDiffScope) -> Result<ResolvedScope> {
    let rev = |id: String| DiffSide::Rev { id };
    match scope {
        GitDiffScope::Uncommitted => {
            let base = head_or_empty(repo)?;
            Ok(ResolvedScope {
                diff_args: os_args([base.as_str()]),
                from: rev(base),
                to: DiffSide::Worktree { tree: None },
                untracked: true,
                merge_base: None,
                left_out: Vec::new(),
            })
        }
        GitDiffScope::Staged => {
            let base = head_or_empty(repo)?;
            Ok(ResolvedScope {
                diff_args: os_args(["--cached", base.as_str()]),
                from: rev(base),
                to: DiffSide::Index,
                untracked: false,
                merge_base: None,
                left_out: Vec::new(),
            })
        }
        GitDiffScope::Unstaged => Ok(ResolvedScope {
            diff_args: Vec::new(),
            from: DiffSide::Index,
            to: DiffSide::Worktree { tree: None },
            untracked: true,
            merge_base: None,
            left_out: Vec::new(),
        }),
        GitDiffScope::Range { base, head } => {
            let base_id = resolve_commit(repo, base)?;
            let head_id = resolve_commit(repo, head)?;
            let mb = merge_base_of(repo, &base_id, &head_id)?.ok_or_else(|| {
                GitError::command(
                    "git merge-base",
                    format!("{base} and {head} share no history"),
                )
            })?;
            Ok(ResolvedScope {
                diff_args: os_args([mb.as_str(), head_id.as_str()]),
                from: rev(mb.clone()),
                to: rev(head_id),
                untracked: false,
                merge_base: Some(mb),
                left_out: Vec::new(),
            })
        }
        GitDiffScope::Commit { sha } => {
            let id = resolve_commit(repo, sha)?;
            let parent = resolve_commit_opt(repo, &format!("{id}^1"))?;
            let base = match parent {
                Some(parent) => parent,
                None => {
                    let object = run(repo, os_args(["cat-file", "commit", &id]))?;
                    let mut lines = object.stdout.split(|b| *b == b'\n');
                    if object.exit_code != Some(0)
                        || object.timed_out
                        || !lines.next().is_some_and(|line| line.starts_with(b"tree "))
                        || !lines
                            .next()
                            .is_some_and(|line| line.starts_with(b"author "))
                    {
                        return Err(GitError::Unsupported(
                            "The parent commit is unavailable. Check the repository history.",
                        ));
                    }
                    empty_tree(repo)?
                }
            };
            Ok(ResolvedScope {
                diff_args: os_args([base.as_str(), id.as_str()]),
                from: rev(base),
                to: rev(id),
                untracked: false,
                merge_base: None,
                left_out: Vec::new(),
            })
        }
        GitDiffScope::Checkpoint { from, to } => {
            if matches!(from, CheckpointEndpoint::Worktree { .. })
                && matches!(to, CheckpointEndpoint::Worktree { .. })
            {
                return Err(GitError::command(
                    "git diff",
                    "both ends of the checkpoint range are the working tree",
                ));
            }
            let (from_arg, from_side, mut left_out) = resolve_endpoint(repo, from)?;
            let (to_arg, to_side, more) = resolve_endpoint(repo, to)?;
            left_out.extend(more);
            left_out.sort_unstable();
            left_out.dedup();
            Ok(ResolvedScope {
                diff_args: os_args([from_arg.as_str(), to_arg.as_str()]),
                from: from_side,
                to: to_side,
                untracked: false,
                merge_base: None,
                left_out,
            })
        }
    }
}

const TREES_REMEMBERED: usize = 32;

/// What the newest snapshots of a worktree left out, by tree. A tree cannot say
/// it, and a comparison that is pinned to one must not call those files deleted.
static LEFT_OUT: Mutex<VecDeque<(String, Vec<String>)>> = Mutex::new(VecDeque::new());

fn remember_left_out(snapshot: &checkpoint::Snapshot) {
    let mut trees = LEFT_OUT.lock().unwrap_or_else(|e| e.into_inner());
    trees.retain(|(tree, _)| *tree != snapshot.tree);
    if !snapshot.unstable_paths.is_empty() {
        trees.truncate(TREES_REMEMBERED - 1);
        trees.push_front((snapshot.tree.clone(), snapshot.unstable_paths.clone()));
    }
}

fn left_out_of_tree(tree: &str) -> Vec<String> {
    let trees = LEFT_OUT.lock().unwrap_or_else(|e| e.into_inner());
    trees
        .iter()
        .find(|(known, _)| known == tree)
        .map(|(_, paths)| paths.clone())
        .unwrap_or_default()
}

/// What to compare, how to name it, and the paths it does not hold.
fn resolve_endpoint(
    repo: &ResolvedGitDirectory,
    endpoint: &CheckpointEndpoint,
) -> Result<(String, DiffSide, Vec<String>)> {
    match endpoint {
        CheckpointEndpoint::Ref { name } => {
            let id = resolve_commit(repo, name)?;
            let left_out = checkpoint::left_out_of(repo, &id)?;
            Ok((id.clone(), DiffSide::Rev { id }, left_out))
        }
        CheckpointEndpoint::Worktree { tree } => {
            let (tree, left_out) = match tree {
                Some(pinned) => {
                    verify_tree(repo, pinned)?;
                    (pinned.clone(), left_out_of_tree(pinned))
                }
                None => {
                    let snapshot = checkpoint::review_snapshot(repo)?;
                    if !snapshot.warnings.is_empty() && snapshot.unstable_paths.is_empty() {
                        return Err(GitError::command(
                            "Git could not capture a complete working tree snapshot",
                            snapshot.warnings.join(", "),
                        ));
                    }
                    remember_left_out(&snapshot);
                    (snapshot.tree, snapshot.unstable_paths)
                }
            };
            let side = DiffSide::Worktree {
                tree: Some(tree.clone()),
            };
            Ok((tree, side, left_out))
        }
    }
}

pub(super) fn head_or_empty(repo: &ResolvedGitDirectory) -> Result<String> {
    match head_commit_opt(repo)? {
        Some(head) => Ok(head),
        None => empty_tree(repo),
    }
}

pub(super) fn merge_base_of(
    repo: &ResolvedGitDirectory,
    a: &str,
    b: &str,
) -> Result<Option<String>> {
    let output = run(repo, os_args(["merge-base", a, b]))?;
    if output.timed_out {
        return Err(GitError::TimedOut("git merge-base"));
    }
    match output.exit_code {
        Some(0) => {
            let id = stdout_text(&output);
            Ok((!id.is_empty()).then_some(id))
        }
        Some(1) => Ok(None),
        _ => {
            ensure_success(&output, "git merge-base failed")?;
            Ok(None)
        }
    }
}

pub fn merge_base(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    a: &str,
    b: &str,
    workspace: &WorkspaceEnv,
) -> Result<Option<String>> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    let a = resolve_commit(&repo, a)?;
    let b = resolve_commit(&repo, b)?;
    merge_base_of(&repo, &a, &b)
}

pub(super) fn diff_command(
    flags: &[&str],
    scope: &ResolvedScope,
    pathspecs: &[String],
) -> Vec<OsString> {
    let mut args = os_args([
        "--literal-pathspecs",
        "-c",
        "core.quotepath=false",
        // The header parser reads `a/` and `b/`; a user's `diff.mnemonicPrefix`
        // (`i/`, `w/`, `c/`) or `diff.noprefix` must not change what git prints.
        "-c",
        "diff.mnemonicPrefix=false",
        "-c",
        "diff.noprefix=false",
        "-c",
        "diff.autoRefreshIndex=false",
        "diff",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=dirty",
        "--submodule=short",
        "-M",
    ]);
    args.extend(os_args(flags));
    args.extend(scope.diff_args.iter().cloned());
    args.push("--".into());
    args.extend(os_args(pathspecs));
    args
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffSummary {
    pub files: Vec<DiffFileSummary>,
    pub totals: DiffTotals,
    /// The tracked listing hit its output cap; files past it are missing.
    pub truncated: bool,
    /// More untracked files exist than are listed.
    pub untracked_truncated: bool,
    pub from: DiffSide,
    pub to: DiffSide,
    pub merge_base: Option<String>,
    /// Paths a compared snapshot could not record, such as a nested repository
    /// without a commit. Nothing in them is listed, changed or not.
    pub left_out: Vec<String>,
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    inode: u64,
}

/// The file in the project, on the machine the project is on.
fn file_meta(repo: &ResolvedGitDirectory, path: &Path) -> Result<Option<Meta>> {
    let path = forward_slashes(&path.to_string_lossy());
    match backend_for(&repo.workspace).symlink_metadata(&path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(PartialEq, Eq)]
enum Stamp {
    Host(Option<FileStamp>),
    Server(Option<String>),
}

fn stamp_in(repo: &ResolvedGitDirectory, path: &Path) -> Result<Stamp> {
    Ok(if repo.workspace.is_ssh() {
        Stamp::Server(file_meta(repo, path)?.map(|meta| meta.token))
    } else {
        Stamp::Host(file_stamp(path)?)
    })
}

fn file_stamp(path: &Path) -> Result<Option<FileStamp>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None)
        }
        Err(e) => return Err(e.into()),
    };
    Ok(Some(stamp(&meta)?))
}

fn stamp(meta: &std::fs::Metadata) -> std::io::Result<FileStamp> {
    Ok(FileStamp {
        len: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        inode: std::os::unix::fs::MetadataExt::ino(meta),
    })
}

fn index_path(repo: &ResolvedGitDirectory) -> Result<PathBuf> {
    let dot_git = repo.local_path.join(".git");
    let dir = if !repo.workspace.is_ssh() && dot_git.is_dir() {
        dot_git
    } else if repo.workspace.is_wsl() {
        // A linked worktree's git directory is printed in the distro's namespace.
        let output = run_ok(
            repo,
            os_args(["rev-parse", "--absolute-git-dir"]),
            "git rev-parse failed",
        )?;
        resolve_path(&stdout_text(&output), &repo.workspace)
    } else {
        git_dir(repo)?
    };
    Ok(dir.join("index"))
}

// Staging between diff and ls-files can otherwise hide a path from both.
struct ReviewRead<'a> {
    repo: &'a ResolvedGitDirectory,
    head: Option<String>,
    files: Vec<(PathBuf, Stamp)>,
}

impl<'a> ReviewRead<'a> {
    fn start<'p>(
        repo: &'a ResolvedGitDirectory,
        scope: &ResolvedScope,
        paths: impl IntoIterator<Item = &'p str>,
    ) -> Result<Self> {
        let mut files = Vec::new();
        let mut watch = |file: PathBuf| -> Result<()> {
            let before = stamp_in(repo, &file)?;
            files.push((file, before));
            Ok(())
        };
        let mut head = None;
        if scope.untracked || scope.to == DiffSide::Index {
            let index = index_path(repo)?;
            let dot_git = repo.local_path.join(".git");
            if index.parent() != Some(dot_git.as_path()) {
                watch(dot_git)?;
            }
            watch(index.with_file_name("HEAD"))?;
            watch(index)?;
            head = Some(match &scope.from {
                DiffSide::Rev { id } => id.clone(),
                _ => head_or_empty(repo)?,
            });
        }
        if scope.untracked {
            for path in paths {
                watch(repo.local_path.join(path))?;
            }
        }
        Ok(Self { repo, head, files })
    }

    fn finish<T>(self, result: T) -> Result<T> {
        if let Some(head) = self.head {
            if head_or_empty(self.repo)? != head {
                return Err(incomplete_diff());
            }
        }
        for (path, before) in self.files {
            if stamp_in(self.repo, &path)? != before {
                return Err(incomplete_diff());
            }
        }
        Ok(result)
    }
}

mod summary;
#[cfg(test)]
use summary::list_untracked;
use summary::read_review_file;
use summary::read_untracked;
use summary::separate_scopes;
#[cfg(test)]
use summary::summarize_untracked;
use summary::tracked_summary;
use summary::untracked_entry;
use summary::UntrackedRead;
pub use summary::*;

mod file;
use file::fetch_parsed;
use file::file_facts;
use file::incomplete_diff;
#[cfg(test)]
use file::load_contents;
#[cfg(test)]
use file::read_rev_side;
#[cfg(test)]
use file::review_facts;
#[cfg(test)]
use file::review_patch;
use file::FileFacts;
#[cfg(test)]
use file::SideContent;
pub use file::*;

mod apply;
pub use apply::*;

#[cfg(test)]
#[path = "tests/hunk_eligibility.rs"]
mod hunk_eligibility;

#[cfg(test)]
#[path = "tests/review_reads.rs"]
mod review_reads;

//! Undo: one hunk, one file, or everything since a turn began. The files as
//! they are now are saved first, and nothing is written when something could be
//! lost that the save does not hold.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;

use serde::{Deserialize, Serialize};

use super::checkpoint::{
    diff_trees, plan_restore, remove_tracked_path, run_indexed, sync_index_to_head, way_is_clear,
    Admin, ChangedPath, Skipped, TempIndex,
};
use super::diff::{parse_unified, DiffFileSummary, FileStatus};
use super::errors::{GitError, Result};
use super::patch::{build_patch, Anchor, HunkPick};
use super::plumbing::{
    head_commit_opt, lock_for_repo, open_worktree, os_args, relative_spec, run, run_ok,
};
use super::process::{ensure_success, run_git_with, RunOptions};
use super::review_page::{self, ObjectId};
use super::turn_marks::{self, freeze, Freeze, GaveUp, Safety, Snap, LIMITS};
use super::types::DEFAULT_TIMEOUT_SECS;
use super::utils::ResolvedGitDirectory;
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};

const MAX_LISTED: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RestoreTo {
    /// The files as they were when this turn began.
    BeforeTurn { id: u64 },
    /// The files as they were before an undo.
    Undo { id: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum UndoRefusal {
    /// The files are no longer what the person was shown.
    Changed {
        paths: Vec<String>,
    },
    /// Staged content that exists nowhere else would be lost.
    Staged {
        paths: Vec<String>,
    },
    Conflict {
        paths: Vec<String>,
    },
    AgentsWorking {
        names: Vec<String>,
    },
    /// The mark is no longer kept.
    Gone,
    WholeFileOnly,
    Unsupported,
    GaveUp {
        reason: GaveUp,
    },
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreview {
    /// The files as they are now. Hand it back to restore exactly what was shown.
    pub tree: String,
    /// `added` comes back, `deleted` goes away.
    pub changes: Vec<ChangedPath>,
    pub total: u32,
    pub skipped: Vec<Skipped>,
    /// The agent committed or changed branches since. Commits stay.
    pub head_moved: bool,
    /// Agents here whose work cannot be seen. They may be writing now.
    pub unseen: Vec<String>,
    pub refusal: Option<UndoRefusal>,
}

#[derive(Debug, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UndoOutcome {
    pub done: bool,
    pub refusal: Option<UndoRefusal>,
    pub paths: Vec<String>,
    pub skipped: Vec<Skipped>,
    /// Undoes this undo.
    pub undo: Option<u64>,
    /// A staged version of the file was left alone.
    pub staged_kept: bool,
}

impl UndoOutcome {
    fn refused(refusal: UndoRefusal) -> Self {
        Self {
            refusal: Some(refusal),
            ..Self::default()
        }
    }
}

mod transaction;
use transaction::check_index;
use transaction::plan;
use transaction::put;
use transaction::read_index;
use transaction::save;
use transaction::settle;
use transaction::tree_entries;
use transaction::Staged;

fn differing(
    repo: &ResolvedGitDirectory,
    a: &str,
    b: &str,
    only: &[String],
) -> Result<Vec<String>> {
    if a == b {
        return Ok(Vec::new());
    }
    Ok(diff_trees(repo, a, b)?
        .into_iter()
        .map(|c| c.path)
        .filter(|path| only.contains(path))
        .collect())
}

/// The files to go back to, the safety copy they come from, and its commit.
type Destination = (Snap, Option<Safety>, Option<String>);

fn source_of(repo: &ResolvedGitDirectory, to: RestoreTo) -> Result<Option<Destination>> {
    let book = turn_marks::read(repo)?;
    Ok(match to {
        RestoreTo::BeforeTurn { id } => book
            .turn(id)
            .map(|t| (t.start.clone(), None, t.head.clone())),
        RestoreTo::Undo { id } => book
            .safety
            .into_iter()
            .find(|s| s.id == id)
            .map(|s| (s.snap.clone(), Some(s), None)),
    })
}

/// What going back would do, and whether it may. Changes nothing.
pub fn preview(
    registry: &WorkspaceRegistry,
    root: &str,
    to: RestoreTo,
    working: Vec<String>,
    unseen: Vec<String>,
) -> Result<RestorePreview> {
    let repo = open_worktree(registry, root, &WorkspaceEnv::Local)?;
    let mut preview = RestorePreview {
        tree: String::new(),
        changes: Vec::new(),
        total: 0,
        skipped: Vec::new(),
        head_moved: false,
        unseen,
        refusal: None,
    };
    let Some((source, safety, head)) = source_of(&repo, to)? else {
        preview.refusal = Some(UndoRefusal::Gone);
        return Ok(preview);
    };
    let current = match freeze(&repo, LIMITS)? {
        Freeze::Taken { snap, .. } => snap,
        Freeze::GaveUp(reason) => {
            preview.refusal = Some(UndoRefusal::GaveUp { reason });
            return Ok(preview);
        }
    };
    let only = safety.as_ref().map(|s| s.paths.as_slice());
    let plan = plan(&repo, &current, &source, only)?;
    preview.total = plan.changes.len() as u32;
    preview.head_moved =
        matches!(to, RestoreTo::BeforeTurn { .. }) && head_commit_opt(&repo)? != head;
    preview.refusal = if working.is_empty() {
        match check_index(&repo, &current.tree, &source.tree, &plan.paths())? {
            Staged::Sync(_) => None,
            Staged::Refuse(refusal) => Some(refusal),
        }
    } else {
        Some(UndoRefusal::AgentsWorking { names: working })
    };
    preview.tree = current.tree;
    preview.changes = plan.changes.into_iter().take(MAX_LISTED).collect();
    preview.skipped = plan.skipped;
    Ok(preview)
}

/// Goes back. `expected` is the tree a preview showed; an undo of an undo
/// carries its own expectation instead.
pub fn restore(
    registry: &WorkspaceRegistry,
    root: &str,
    to: RestoreTo,
    expected: Option<&str>,
    working: Vec<String>,
) -> Result<UndoOutcome> {
    let repo = open_worktree(registry, root, &WorkspaceEnv::Local)?;
    let lock = lock_for_repo(&repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(to, RestoreTo::BeforeTurn { .. }) && !working.is_empty() {
        return Ok(UndoOutcome::refused(UndoRefusal::AgentsWorking {
            names: working,
        }));
    }
    let Some((source, safety, _)) = source_of(&repo, to)? else {
        return Ok(UndoOutcome::refused(UndoRefusal::Gone));
    };
    let current = match freeze(&repo, LIMITS)? {
        Freeze::Taken { snap, .. } => snap,
        Freeze::GaveUp(reason) => {
            return Ok(UndoOutcome::refused(UndoRefusal::GaveUp { reason }));
        }
    };
    let changed = match (&safety, expected) {
        (Some(safety), _) => differing(&repo, &safety.after, &current.tree, &safety.paths)?,
        (None, Some(expected)) if expected == current.tree => Vec::new(),
        (None, Some(expected)) => {
            super::plumbing::verify_tree(&repo, expected)?;
            diff_trees(&repo, expected, &current.tree)?
                .into_iter()
                .map(|c| c.path)
                .take(MAX_LISTED)
                .collect()
        }
        (None, None) => return Ok(UndoOutcome::refused(UndoRefusal::Unsupported)),
    };
    if !changed.is_empty() {
        return Ok(UndoOutcome::refused(UndoRefusal::Changed {
            paths: changed,
        }));
    }
    let only = safety.as_ref().map(|s| s.paths.as_slice());
    put(&repo, &current, &source, only)
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UndoRequest {
    /// The two sides the page showed, as it returned them.
    pub from: String,
    pub to: String,
    pub path: String,
    pub old_path: Option<String>,
    /// One hunk by its id. Without it, the whole file.
    pub hunk: Option<String>,
}

pub fn undo(
    registry: &WorkspaceRegistry,
    root: &str,
    request: &UndoRequest,
) -> Result<UndoOutcome> {
    let repo = open_worktree(registry, root, &WorkspaceEnv::Local)?;
    let from = review_page::object(&repo, &request.from)?;
    let to = review_page::object(&repo, &request.to)?;
    let path = relative_spec(&repo, &request.path)?;
    let old = request
        .old_path
        .as_deref()
        .map(|old| relative_spec(&repo, old))
        .transpose()?;
    let mut paths = vec![path.clone()];
    paths.extend(old.clone());

    let lock = lock_for_repo(&repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let current = match freeze(&repo, LIMITS)? {
        Freeze::Taken { snap, .. } => snap,
        Freeze::GaveUp(reason) => {
            return Ok(UndoOutcome::refused(UndoRefusal::GaveUp { reason }));
        }
    };
    if paths.iter().any(|p| current.lacks(p)) {
        return Ok(UndoOutcome::refused(UndoRefusal::Unsupported));
    }
    // Tyller's own undos of these files may lie in between, a person's edit not.
    let mut last = to.clone();
    for undo in turn_marks::read(&repo)?.safety {
        if !undo.after.is_empty() && differing(&repo, &last, &undo.snap.tree, &paths)?.is_empty() {
            last = undo.after;
        }
    }
    let changed = differing(&repo, &last, &current.tree, &paths)?;
    if !changed.is_empty() {
        return Ok(UndoOutcome::refused(UndoRefusal::Changed {
            paths: changed,
        }));
    }
    let Some(hunk) = &request.hunk else {
        let source = Snap {
            tree: from,
            ..Snap::default()
        };
        return put(&repo, &current, &source, Some(&paths));
    };
    undo_hunk(&repo, &current, &from, &to, &path, hunk)
}

fn undo_hunk(
    repo: &ResolvedGitDirectory,
    current: &Snap,
    from: &str,
    to: &str,
    path: &str,
    hunk: &str,
) -> Result<UndoOutcome> {
    let paths = [path.to_string()];
    let output = run_ok(
        repo,
        review_page::patch_command(from, to, &paths, true),
        "git diff failed",
    )?;
    let sections = parse_unified(&output.stdout);
    let [section] = sections.as_slice() else {
        return Ok(UndoOutcome::refused(UndoRefusal::WholeFileOnly));
    };
    let header = String::from_utf8_lossy(&section.header);
    if header.lines().any(|line| {
        ["new ", "deleted ", "old mode", "similarity ", "Binary "]
            .iter()
            .any(|kind| line.starts_with(kind))
            || line.ends_with(" 120000")
    }) {
        return Ok(UndoOutcome::refused(UndoRefusal::WholeFileOnly));
    }
    let Some(found) = section.hunks.iter().find(|h| h.id == hunk) else {
        return Ok(UndoOutcome::refused(UndoRefusal::Changed {
            paths: paths.to_vec(),
        }));
    };
    let pick = HunkPick {
        hunk: found,
        lines: None,
    };
    let Ok(patch) = build_patch(path, &[pick], Anchor::New) else {
        return Ok(UndoOutcome::refused(UndoRefusal::WholeFileOnly));
    };
    let index = read_index(repo)?;
    if index.unmerged.contains(path) {
        return Ok(UndoOutcome::refused(UndoRefusal::Conflict {
            paths: paths.to_vec(),
        }));
    }
    let wanted = HashSet::from([path]);
    let now = tree_entries(repo, &current.tree, &wanted)?;
    let staged = index.entries.get(path);
    // Staged as it is: undo it there too, or the next commit would bring it back.
    let both = staged.is_some() && staged == now.get(path);
    let staged_kept = !both
        && match head_commit_opt(repo)? {
            Some(head) => staged != tree_entries(repo, &head, &wanted)?.get(path),
            None => staged.is_some(),
        };
    let apply = |check: bool| {
        let mut args: Vec<OsString> =
            os_args(["apply", "--reverse", "--recount", "--whitespace=nowarn"]);
        args.extend(both.then(|| "--index".into()));
        args.extend(check.then(|| "--check".into()));
        args.push("-".into());
        run_git_with(
            &repo.workspace,
            Some(&repo.git_path),
            args,
            DEFAULT_TIMEOUT_SECS,
            RunOptions {
                stdin: Some(patch.clone()),
                ..Default::default()
            },
        )
    };
    if both {
        // `--index` compares cached file times. A touched but equal file is fine.
        run(repo, os_args(["update-index", "-q", "--refresh"]))?;
    }
    if apply(true)?.exit_code != Some(0) {
        return Ok(UndoOutcome::refused(UndoRefusal::WholeFileOnly));
    }
    let id = save(repo, current, &paths)?;
    let applied = apply(false)?;
    ensure_success(&applied, "git apply failed")?;
    let settled = settle(repo, id).unwrap_or(false);
    Ok(UndoOutcome {
        done: true,
        paths: paths.to_vec(),
        undo: settled.then_some(id),
        staged_kept,
        ..Default::default()
    })
}

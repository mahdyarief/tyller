use super::*;
use crate::modules::git::{plumbing, task_state::lock_operation};
use crate::modules::workspace::backend_for;

#[path = "eligibility.rs"]
mod eligibility;
#[path = "manual.rs"]
mod manual;
pub use eligibility::{Publication, RemovalTarget, Usage};
pub use manual::ManualRemoval;
pub(crate) use manual::{host_usage, remove_manual};

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveReport {
    pub removed: bool,
    pub path: String,
    pub branch: Option<String>,
    pub blockers: Vec<RemoveBlocker>,
    /// Changed tracked files (capped); untracked files are only counted.
    pub dirty_files: Vec<ChangedPath>,
    pub dirty_total: u32,
    pub untracked_count: u32,
    /// Commits not contained in the integration destination.
    pub unmerged_commits: u32,
    /// Ignored files that are not regenerable (a sample, and the count).
    pub ignored_files: Vec<String>,
    pub ignored_total: u32,
    /// Ignored cache entries kept without explicit disposal approval.
    pub ignored_regenerable: u32,
    /// Identical ignored entries kept without explicit disposal approval.
    pub ignored_identical: u32,
    /// Missing evidence or incomplete probes that prevent removal.
    pub inconclusive: Vec<String>,
    pub lock_reason: Option<String>,
}

impl WorktreeRemoveReport {
    pub fn removable(&self) -> bool {
        !self.removed && self.blockers.is_empty() && self.inconclusive.is_empty()
    }
}

/// Parses `git status --porcelain=v1 -z` into changed tracked files and a count
/// of untracked ones.
pub fn parse_status_v1(bytes: &[u8]) -> (Vec<ChangedPath>, u32) {
    let mut changed = Vec::new();
    let mut untracked = 0u32;
    let mut tokens = bytes.split(|b| *b == 0).filter(|t| !t.is_empty());
    while let Some(token) = tokens.next() {
        if token.len() < 4 {
            continue;
        }
        let (code, path) = (
            &token[..2],
            String::from_utf8_lossy(&token[3..]).into_owned(),
        );
        if code == b"??" {
            untracked += 1;
            continue;
        }
        if code == b"!!" {
            continue;
        }
        let status = match (code[0], code[1]) {
            (b'R', _) | (_, b'R') => {
                tokens.next();
                FileStatus::Renamed
            }
            (b'C', _) | (_, b'C') => {
                tokens.next();
                FileStatus::Copied
            }
            (b'A', _) | (_, b'A') => FileStatus::Added,
            (b'D', _) | (_, b'D') => FileStatus::Deleted,
            (b'U', _) | (_, b'U') => FileStatus::Unmerged,
            (b'T', _) | (_, b'T') => FileStatus::TypeChanged,
            _ => FileStatus::Modified,
        };
        changed.push(ChangedPath { path, status });
    }
    (changed, untracked)
}

fn same_path(a: &str, b: &Path) -> bool {
    let a_canon = std::fs::canonicalize(a).unwrap_or_else(|_| PathBuf::from(a));
    let b_canon = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    a_canon == b_canon
}

pub fn remove(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    force: bool,
    workspace: &WorkspaceEnv,
) -> Result<WorktreeRemoveReport> {
    remove_with_limits(
        registry,
        repo_root,
        path,
        force,
        workspace,
        RemoveLimits::default(),
    )
}

pub fn remove_with_limits(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    _force: bool,
    workspace: &WorkspaceEnv,
    limits: RemoveLimits,
) -> Result<WorktreeRemoveReport> {
    check_local(workspace)?;
    let repo = open_worktree(registry, repo_root, workspace)?;
    let entries = list_entries(&repo)?;
    let entry = entries
        .iter()
        .find(|e| same_path(&e.path, Path::new(path)))
        .ok_or_else(|| {
            GitError::command("git worktree remove", "not a worktree of this repository")
        })?;
    let target = legacy_target(
        &repo,
        entry.branch.as_deref().unwrap_or_default(),
        entry.head.as_deref().unwrap_or_default(),
        "",
    );
    // Failed materialization can already hold the operation lock. Legacy
    // callers have no release proof, so this path can only return a preview.
    inspect(registry, &repo, path, limits, &[], target)
}

/// Inspect an authorized checkout without changing grants, refs or snapshots.
pub fn preview_removal(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    workspace: &WorkspaceEnv,
    target: RemovalTarget<'_>,
) -> Result<WorktreeRemoveReport> {
    check_local(workspace)?;
    let repo = open_worktree(registry, repo_root, workspace)?;
    inspect_removal(registry, &repo, path, &[], target)
}

pub(crate) fn inspect_removal(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    path: &str,
    excluded: &[String],
    target: RemovalTarget<'_>,
) -> Result<WorktreeRemoveReport> {
    check_local(&repo.workspace)?;
    inspect(
        registry,
        repo,
        path,
        RemoveLimits::default(),
        excluded,
        target,
    )
}

fn exclude_pathspecs(
    mut args: Vec<std::ffi::OsString>,
    excluded: &[String],
) -> Vec<std::ffi::OsString> {
    if !excluded.is_empty() {
        args.extend(os_args(["--", "."]));
        args.extend(
            excluded
                .iter()
                .map(|p| format!(":(exclude,literal){p}").into()),
        );
    }
    args
}

fn check_local(workspace: &WorkspaceEnv) -> Result<()> {
    if workspace.is_wsl() {
        return Err(GitError::Unsupported(WSL_WORKTREES_UNSUPPORTED));
    }
    if workspace.is_ssh() {
        return Err(GitError::Unsupported(
            "creating and removing worktrees is only supported in local workspaces",
        ));
    }
    Ok(())
}

fn inspect(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    path: &str,
    limits: RemoveLimits,
    excluded: &[String],
    policy: RemovalTarget<'_>,
) -> Result<WorktreeRemoveReport> {
    let workspace = &repo.workspace;
    let target = PathBuf::from(path);
    let entries = list_entries(repo)?;
    let Some(entry) = entries
        .iter()
        .find(|e| same_path(&e.path, &target))
        .cloned()
    else {
        return Err(GitError::command(
            "git worktree remove",
            "not a worktree of this repository",
        ));
    };
    if entry.is_main {
        return Err(GitError::command(
            "git worktree remove",
            "the main worktree cannot be removed",
        ));
    }
    let main_path = entries
        .first()
        .map(|e| e.path.clone())
        .unwrap_or_else(|| repo.git_path.clone());
    let main = open_new(registry, Path::new(&main_path), workspace)?;

    let mut report = WorktreeRemoveReport {
        removed: false,
        path: entry.path.clone(),
        branch: entry.branch.clone(),
        blockers: Vec::new(),
        dirty_files: Vec::new(),
        dirty_total: 0,
        untracked_count: 0,
        unmerged_commits: 0,
        ignored_files: Vec::new(),
        ignored_total: 0,
        ignored_regenerable: 0,
        ignored_identical: 0,
        inconclusive: Vec::new(),
        lock_reason: entry.lock_reason.clone(),
    };
    if entry.locked {
        report.blockers.push(RemoveBlocker::Locked);
        return Ok(report);
    }

    if !entry.exists || entry.prunable {
        report.inconclusive.push("missing-worktree".into());
        report.blockers.push(RemoveBlocker::Inconclusive);
        return Ok(report);
    }
    {
        let common = common_dir(repo)?;
        let worktree = open_worktree(registry, &entry.path, workspace)?;
        let admin = plumbing::git_dir(&worktree)?;
        eligibility::verify_checkout(&entry.path, &worktree, &admin, &common)?;
        if admin.join("index.lock").try_exists().unwrap_or(true) {
            report.blockers.push(RemoveBlocker::Locked);
        }
        eligibility::index_evidence(&worktree, &mut report);
        let status = run(
            &worktree,
            exclude_pathspecs(
                os_args([
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=all",
                ]),
                excluded,
            ),
        )?;
        if !probe_conclusive(&status) {
            report.inconclusive.push("status".into());
        }
        let (changed, untracked) = parse_status_v1(&status.stdout);
        report.dirty_total = changed.len() as u32;
        report.dirty_files = changed.into_iter().take(MAX_DIRTY_REPORTED).collect();
        report.untracked_count = untracked;
        if report.dirty_total > 0 || untracked > 0 {
            report.blockers.push(RemoveBlocker::Dirty);
        }

        eligibility::status_evidence(&status.stdout, &mut report);

        // Ignored files are invisible to `status`, yet `git worktree remove`
        // deletes them like everything else: `.env` files, local databases.
        let ignored = run_git_capped(
            &worktree.workspace,
            Some(&worktree.git_path),
            exclude_pathspecs(
                os_args([
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "--directory",
                    "-z",
                ]),
                excluded,
            ),
            DEFAULT_TIMEOUT_SECS,
            limits.ignored_listing_bytes,
        )?;
        if !probe_conclusive(&ignored) {
            // What was listed may be only a part of the ignored files.
            report.inconclusive.push("ignored-files".to_string());
        }
        let summary = summarize_ignored(&ignored.stdout, |entry| {
            identical_to_main(&main.local_path, &worktree.local_path, entry)
        });
        report.ignored_files = summary.sample;
        report.ignored_total = summary.total;
        report.ignored_regenerable = summary.regenerable;
        report.ignored_identical = summary.identical;
        if summary.total + summary.regenerable + summary.identical > 0 {
            report.blockers.push(RemoveBlocker::Ignored);
        }
    }

    eligibility::assess(repo, &entry, policy, &mut report);
    if !report.inconclusive.is_empty() {
        report.blockers.push(RemoveBlocker::Inconclusive);
    }
    Ok(report)
}

pub(crate) fn legacy_target<'a>(
    repo: &ResolvedGitDirectory,
    branch: &'a str,
    expected_tip: &'a str,
    integration_ref: &'a str,
) -> RemovalTarget<'a> {
    let local_only =
        run(repo, os_args(["remote"])).is_ok_and(|o| probe_conclusive(&o) && o.stdout.is_empty());
    RemovalTarget {
        branch,
        expected_tip,
        initial_tip: None,
        integration_ref,
        publication: if local_only {
            Publication::LocalOnly
        } else {
            Publication::Unknown
        },
        created_by_tyller: false,
        // A legacy IPC request carries no PTY or tab evidence. Neither a
        // button click nor the historical force bit proves release.
        usage: Usage::Unknown,
    }
}

/// Host-only execution. Re-read the assignment and usage inside the lock.
/// A Released result requires the host to exclude writers and ref changes
/// through return. Without that guarantee supply Unknown. The second return
/// value is true only when Git also confirmed safe local branch deletion.
pub fn remove_verified<'a>(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    workspace: &WorkspaceEnv,
    recheck: impl FnOnce() -> Result<RemovalTarget<'a>>,
) -> Result<(WorktreeRemoveReport, bool)> {
    check_local(workspace)?;
    let repo = open_worktree(registry, repo_root, workspace)?;
    let _operation = lock_operation(&repo)?;
    let active = open_worktree(registry, path, workspace)?;
    let lock = plumbing::lock_for_repo(&active);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let target = recheck()?;
    let report = remove_locked(
        registry,
        &repo,
        path,
        RemoveLimits::default(),
        target,
        || target.usage,
    )?;
    let deleted = report.removed && eligibility::delete_owned_branch(&repo, target);
    Ok((report, deleted))
}

/// Called only under the common operation lock and the checkout mutex.
pub(crate) fn remove_locked(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    path: &str,
    limits: RemoveLimits,
    target: RemovalTarget<'_>,
    usage: impl FnOnce() -> Usage,
) -> Result<WorktreeRemoveReport> {
    let mut report = inspect(registry, repo, path, limits, &[], target)?;
    if !report.removable() {
        return Ok(report);
    }
    let entries = list_entries(repo)?;
    if !entries.iter().any(|e| {
        e.path == report.path
            && e.exists
            && !e.locked
            && !e.prunable
            && !e.is_main
            && e.branch.as_deref() == Some(target.branch)
            && e.head.as_deref() == Some(target.expected_tip)
    }) {
        report.blockers.push(RemoveBlocker::ChangedTip);
        return Ok(report);
    }
    let main = open_worktree(registry, &entries[0].path, &repo.workspace)?;
    let path = Path::new(&report.path);
    if !registry.is_authorized(path) || !backlinks_to(path, &common_dir(&main)?) {
        return Err(GitError::PathOutsideWorkspace(path.to_owned()));
    }
    eligibility::check_usage(usage(), &mut report);
    if !report.removable() {
        return Ok(report);
    }
    let output = run_git(
        &main.workspace,
        Some(&main.git_path),
        os_args(["worktree", "remove", "--", report.path.as_str()]),
        NETWORK_TIMEOUT_SECS,
    )?;
    ensure_success(&output, "git worktree remove failed")?;
    if !matches!(backend_for(&repo.workspace).symlink_metadata(&report.path), Err(e) if e.kind() == io::ErrorKind::NotFound)
        || list_entries(&main)?.iter().any(|e| e.path == report.path)
    {
        return Err(GitError::command(
            "git worktree remove",
            "removal not confirmed",
        ));
    }
    registry.revoke_derived(Path::new(&report.path));
    report.removed = true;
    Ok(report)
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    pub pruned: Vec<String>,
}

pub fn prune(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    workspace: &WorkspaceEnv,
) -> Result<PruneReport> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    let before: Vec<String> = list_entries(&repo)?
        .into_iter()
        .filter(|e| e.prunable)
        .map(|e| e.path)
        .collect();
    let output = run(&repo, os_args(["worktree", "prune"]))?;
    if output.timed_out {
        return Err(GitError::TimedOut("git worktree prune"));
    }
    ensure_success(&output, "git worktree prune failed")?;
    let after: HashSet<String> = list_entries(&repo)?.into_iter().map(|e| e.path).collect();
    let pruned: Vec<String> = before.into_iter().filter(|p| !after.contains(p)).collect();
    for path in &pruned {
        registry.revoke_derived(Path::new(path));
    }
    Ok(PruneReport { pruned })
}

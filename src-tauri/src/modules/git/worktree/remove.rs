use super::*;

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
    /// Commits on the worktree's HEAD that no other branch, remote ref or tag
    /// contains: work that exists nowhere else.
    pub unmerged_commits: u32,
    /// Ignored files that are not regenerable (a sample, and the count).
    pub ignored_files: Vec<String>,
    pub ignored_total: u32,
    /// Ignored dependency / cache entries (not blockers).
    pub ignored_regenerable: u32,
    /// Ignored entries byte-identical to the main checkout's copy (not
    /// blockers): what `include` copied in and nobody changed.
    pub ignored_identical: u32,
    /// Checks that could not finish (`ignored-files`, `unmerged-commits`);
    /// each also raises the `inconclusive` blocker.
    pub inconclusive: Vec<String>,
    pub lock_reason: Option<String>,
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
    force: bool,
    workspace: &WorkspaceEnv,
    limits: RemoveLimits,
) -> Result<WorktreeRemoveReport> {
    remove_inner(registry, repo_root, path, force, workspace, limits, None)
}

pub(crate) fn inspect_removal(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    workspace: &WorkspaceEnv,
    excluded: &[String],
) -> Result<WorktreeRemoveReport> {
    remove_inner(
        registry,
        repo_root,
        path,
        false,
        workspace,
        RemoveLimits::default(),
        Some(excluded),
    )
}

fn exclude_pathspecs(
    mut args: Vec<std::ffi::OsString>,
    excluded: Option<&[String]>,
) -> Vec<std::ffi::OsString> {
    if let Some(paths) = excluded.filter(|p| !p.is_empty()) {
        args.extend(os_args(["--", "."]));
        args.extend(
            paths
                .iter()
                .map(|p| format!(":(exclude,literal){p}").into()),
        );
    }
    args
}

fn remove_inner(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    force: bool,
    workspace: &WorkspaceEnv,
    limits: RemoveLimits,
    inspect: Option<&[String]>,
) -> Result<WorktreeRemoveReport> {
    if workspace.is_wsl() {
        return Err(GitError::Unsupported(WSL_WORKTREES_UNSUPPORTED));
    }
    if workspace.is_ssh() {
        return Err(GitError::Unsupported(
            "creating and removing worktrees is only supported in local workspaces",
        ));
    }
    let repo = open_worktree(registry, repo_root, workspace)?;
    let target = PathBuf::from(path);
    let entries = list_entries(&repo)?;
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

    if entry.exists {
        if !workspace.is_wsl() {
            // After a restart nothing has listed this worktree yet.
            authorize_linked(registry, &repo, &common_dir(&repo)?, &entry);
        }
        let worktree = open_new(registry, Path::new(&entry.path), workspace)?;
        if !registry.is_authorized(&worktree.local_path) {
            return Err(GitError::PathOutsideWorkspace(worktree.local_path));
        }
        let status = run_ok(
            &worktree,
            exclude_pathspecs(
                os_args(["status", "--porcelain=v1", "-z", "--untracked-files=normal"]),
                inspect,
            ),
            "git status failed",
        )?;
        let (changed, untracked) = parse_status_v1(&status.stdout);
        report.dirty_total = changed.len() as u32;
        report.dirty_files = changed.into_iter().take(MAX_DIRTY_REPORTED).collect();
        report.untracked_count = untracked;
        if report.dirty_total > 0 || untracked > 0 {
            report.blockers.push(RemoveBlocker::Dirty);
        }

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
                inspect,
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
        if summary.total > 0 {
            report.blockers.push(RemoveBlocker::Ignored);
        }
    }

    if let Some(head) = entry.head.as_deref() {
        let mut args = os_args(["rev-list", "--count", head, "--not"]);
        if let Some(branch) = entry.branch.as_deref() {
            args.push(format!("--exclude={branch}").into());
        }
        args.extend(os_args(["--branches", "--remotes", "--tags"]));
        let counted = run(&main, args)?;
        match stdout_text(&counted).parse::<u32>() {
            Ok(count) if probe_conclusive(&counted) => report.unmerged_commits = count,
            _ => report.inconclusive.push("unmerged-commits".to_string()),
        }
        if report.unmerged_commits > 0 {
            report.blockers.push(RemoveBlocker::Unmerged);
        }
    }

    // Fail closed: a check that could not finish proves nothing, and `force`
    // is how the caller overrides it.
    if !report.inconclusive.is_empty() {
        report.blockers.push(RemoveBlocker::Inconclusive);
    }

    if inspect.is_some() || (!force && !report.blockers.is_empty()) {
        return Ok(report);
    }

    if entry.exists {
        let mut args = os_args(["worktree", "remove"]);
        if force {
            args.push("--force".into());
        }
        args.push(entry.path.clone().into());
        let output = run_git(
            &main.workspace,
            Some(&main.git_path),
            args,
            NETWORK_TIMEOUT_SECS,
        )?;
        ensure_success(&output, "git worktree remove failed")?;
    } else {
        // The directory is already gone (unmounted, deleted): drop this one
        // administrative entry. A repository-wide prune would also forget every
        // other stale worktree, such as one on a volume that is merely offline.
        let output = run_git(
            &main.workspace,
            Some(&main.git_path),
            os_args(["worktree", "remove", "--force", entry.path.as_str()]),
            NETWORK_TIMEOUT_SECS,
        )?;
        ensure_success(&output, "git worktree remove failed")?;
    }
    registry.revoke_derived(Path::new(&entry.path));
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

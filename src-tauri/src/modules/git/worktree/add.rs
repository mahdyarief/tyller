use super::*;

pub fn add(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    request: &WorktreeAddRequest,
    worktrees_dir: &Path,
    workspace: &WorkspaceEnv,
) -> Result<WorktreeAdded> {
    add_inner(registry, repo_root, request, worktrees_dir, workspace, None)
}

pub(crate) fn add_claimed(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    request: &WorktreeAddRequest,
    path: PathBuf,
    workspace: &WorkspaceEnv,
) -> Result<WorktreeAdded> {
    add_inner(
        registry,
        repo_root,
        request,
        Path::new(""),
        workspace,
        Some(Target {
            path,
            claimed: true,
        }),
    )
}

fn add_inner(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    request: &WorktreeAddRequest,
    worktrees_dir: &Path,
    workspace: &WorkspaceEnv,
    claimed: Option<Target>,
) -> Result<WorktreeAdded> {
    if workspace.is_wsl() {
        return Err(GitError::Unsupported(WSL_WORKTREES_UNSUPPORTED));
    }
    let repo = open_worktree(registry, repo_root, workspace)?;
    if request.include.len() > MAX_INCLUDE_PATTERNS {
        return Err(GitError::InvalidPath("too many include patterns".into()));
    }
    for pattern in &request.include {
        validate_include_pattern(pattern)
            .map_err(|why| GitError::InvalidPath(format!("{pattern}: {why}")))?;
    }

    let base_id = match head_commit_opt(&repo)? {
        None => {
            return Err(GitError::command(
                "git worktree add",
                "the repository has no commits yet",
            ))
        }
        Some(head) => match request.base.as_deref().filter(|b| !b.is_empty()) {
            Some(base) => resolve_commit(&repo, base)?,
            None => head,
        },
    };

    let mut git_args = if claimed.is_some() {
        let hooks = super::super::plumbing::git_dir(&repo)?.join("tyller-task-hooks");
        std::fs::create_dir_all(&hooks)?;
        super::super::checkpoint::plumbing_config(&hooks)
    } else {
        Vec::new()
    };
    git_args.extend(os_args(["worktree", "add"]));
    let branch_name = match &request.branch {
        WorktreeBranch::NewBranch { name } => {
            check_branch_name(&repo, name)?;
            if branch_exists(&repo, name)? {
                return Err(GitError::command(
                    "git worktree add",
                    format!("branch {name} already exists"),
                ));
            }
            git_args.extend(os_args(["-b", name.as_str()]));
            Some(name.clone())
        }
        WorktreeBranch::ExistingBranch { name } => {
            check_branch_name(&repo, name)?;
            if !branch_exists(&repo, name)? {
                return Err(GitError::command(
                    "git worktree add",
                    format!("branch {name} does not exist"),
                ));
            }
            Some(name.clone())
        }
        WorktreeBranch::Detach => {
            git_args.push("--detach".into());
            None
        }
    };

    let entries = list_entries(&repo)?;
    let main_path = entries
        .first()
        .map(|e| PathBuf::from(&e.path))
        .unwrap_or_else(|| repo.local_path.clone());
    let target = match claimed {
        Some(target) => target,
        None => choose_target(registry, &repo, &main_path, worktrees_dir, request)?,
    };
    let target_arg = crate::modules::git::utils::git_arg(&target.path);

    git_args.push("--".into());
    git_args.push(target_arg);
    match &request.branch {
        WorktreeBranch::NewBranch { .. } | WorktreeBranch::Detach => {
            git_args.push(base_id.clone().into())
        }
        WorktreeBranch::ExistingBranch { name } => git_args.push(name.clone().into()),
    }
    let output = run_git(
        &repo.workspace,
        Some(&repo.git_path),
        git_args,
        NETWORK_TIMEOUT_SECS,
    )?;
    if let Err(err) = ensure_success(&output, "git worktree add failed") {
        if target.claimed {
            let _ = std::fs::remove_dir(&target.path);
        }
        return Err(err);
    }

    let local = std::fs::canonicalize(&target.path)?;
    registry.authorize_derived(&local, &repo.local_path)?;

    let (copied, skipped, include_truncated) = if request.include.is_empty() {
        (Vec::new(), Vec::new(), false)
    } else {
        let report = copy_included(&repo.local_path, &local, &request.include);
        (report.copied, report.skipped, report.truncated)
    };

    let new_head = run_ok(
        &open_new(registry, &local, workspace)?,
        os_args(["rev-parse", "HEAD"]),
        "git rev-parse failed",
    )
    .map(|o| stdout_text(&o))
    .unwrap_or(base_id);
    Ok(WorktreeAdded {
        path: crate::modules::fs::to_canon(&local),
        detached: branch_name.is_none(),
        branch: branch_name,
        head: new_head,
        copied,
        skipped,
        include_truncated,
    })
}

pub(super) fn open_new(
    registry: &WorkspaceRegistry,
    path: &Path,
    workspace: &WorkspaceEnv,
) -> Result<ResolvedGitDirectory> {
    canonical_dir(registry, &path.to_string_lossy(), workspace)
}

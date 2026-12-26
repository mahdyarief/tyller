use super::*;

pub(super) fn active_repo(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    task: &TaskRecord,
) -> Result<ResolvedGitDirectory> {
    let entries = worktree::list(registry, &task.root, &repo.workspace)?;
    let expected = std::fs::canonicalize(&task.path)?;
    if !entries
        .iter()
        .any(|e| !e.is_main && std::fs::canonicalize(&e.path).is_ok_and(|p| p == expected))
    {
        return Err(GitError::command(
            "task",
            "task path is not a linked worktree of this repository",
        ));
    }
    let active = open_worktree(registry, &task.path, &repo.workspace)?;
    if super::super::plumbing::common_dir(&active)? != super::super::plumbing::common_dir(repo)? {
        return Err(GitError::command(
            "task",
            "worktree belongs to a different repository",
        ));
    }
    Ok(active)
}

fn managed_links(repo: &ResolvedGitDirectory, task: &TaskRecord) -> Result<Vec<String>> {
    let mut links: Vec<String> = task
        .shared_links
        .iter()
        .filter_map(|(relative, target)| {
            if worktree::validate_include_pattern(relative).is_err()
                || Path::new(relative)
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return None;
            }
            let mut parent = repo.local_path.clone();
            let parts: Vec<_> = Path::new(relative).components().collect();
            for part in parts.iter().take(parts.len().saturating_sub(1)) {
                parent.push(part);
                if !std::fs::symlink_metadata(&parent)
                    .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
                {
                    return None;
                }
            }
            let path = repo.local_path.join(relative);
            (std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
                && std::fs::read_link(&path).is_ok_and(|p| to_canon(p) == *target))
            .then(|| relative.clone())
        })
        .collect();
    if !links.is_empty() {
        let mut args = os_args(["--literal-pathspecs", "ls-files", "-z", "--"]);
        args.extend(links.iter().map(Into::into));
        let output = run_ok(repo, args, "task shared links index check failed")?;
        if output.truncated {
            return Err(GitError::command(
                "task shared links",
                "index check was truncated",
            ));
        }
        links.retain(|p| !output.stdout.split(|b| *b == 0).any(|b| b == p.as_bytes()));
    }
    Ok(links)
}

pub(crate) fn remove_with_shared(
    task: &TaskRecord,
    links: &[String],
    remove: impl FnOnce() -> Result<WorktreeRemoveReport>,
) -> (Result<WorktreeRemoveReport>, Vec<Skipped>) {
    let mut detached = Vec::new();
    let result = (|| {
        for relative in links {
            let path = Path::new(&task.path).join(relative);
            if !std::fs::read_link(&path)
                .is_ok_and(|p| task.shared_links.get(relative) == Some(&to_canon(p)))
            {
                return Err(GitError::command(
                    "task archive",
                    "a shared link changed; retry",
                ));
            }
            #[cfg(windows)]
            let directory = {
                use std::os::windows::fs::FileTypeExt;
                std::fs::symlink_metadata(&path)?
                    .file_type()
                    .is_symlink_dir()
            };
            #[cfg(not(windows))]
            let directory = false;
            if directory {
                std::fs::remove_dir(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
            detached.push((relative.clone(), directory));
        }
        remove()
    })();
    let mut failures = Vec::new();
    if !result.as_ref().is_ok_and(|r| r.removed) {
        // Restore only links removed by this attempt, never replace a user-created path.
        for (relative, directory) in detached {
            let path = Path::new(&task.path).join(&relative);
            let restored = match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    symlink(Path::new(&task.shared_links[&relative]), &path, directory)
                }
                Err(error) => Err(error),
                Ok(_) => Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "path was replaced; left unchanged",
                )),
            };
            if let Err(error) = restored {
                failures.push(Skipped {
                    path: relative,
                    reason: error.to_string(),
                });
            }
        }
    }
    (result, failures)
}

/// Read-only host preview for a trusted task record. No Store::open, snapshot,
/// derived grant or shared-link detachment. Missing access is never repaired here.
pub fn preview_archive(
    registry: &WorkspaceRegistry,
    task: &TaskRecord,
    workspace: &WorkspaceEnv,
    target: worktree::RemovalTarget<'_>,
) -> Result<WorktreeRemoveReport> {
    let repo = open(registry, &task.root, workspace)?;
    let active = open_worktree(registry, &task.path, workspace)?;
    if task.status != TaskStatus::Active
        || target.branch != task.branch
        || super::super::plumbing::common_dir(&active)?
            != super::super::plumbing::common_dir(&repo)?
    {
        return Err(GitError::command("task", "inconsistent task checkout"));
    }
    let links = managed_links(&active, task)?;
    worktree::inspect_removal(registry, &repo, &task.path, &links, target)
}

fn inspect_archive(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    active: &ResolvedGitDirectory,
    task: &TaskRecord,
    snapshot: &TaskSnapshot,
    excluded: &[String],
    target: worktree::RemovalTarget<'_>,
) -> Result<WorktreeRemoveReport> {
    let mut report = worktree::inspect_removal(registry, repo, &task.path, excluded, target)?;
    if !report.blockers.contains(&worktree::RemoveBlocker::Dirty) {
        let output = run_ok(
            active,
            os_args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--raw",
                "--numstat",
                "-z",
                &snapshot.parent,
                &snapshot.commit,
                "--",
            ]),
            "task snapshot diff failed",
        )?;
        if output.truncated {
            return Err(GitError::command(
                "task archive",
                "snapshot diff was truncated",
            ));
        }
        let changed = super::super::diff::parse_raw_numstat_z(&output.stdout);
        if !changed.is_empty() {
            report.blockers.push(worktree::RemoveBlocker::Dirty);
            report.dirty_total = changed.len() as u32;
            report.dirty_files = changed
                .into_iter()
                .take(50)
                .map(|file| checkpoint::ChangedPath {
                    path: file.path,
                    status: file.status,
                })
                .collect();
        }
    }
    Ok(report)
}

pub fn prepare_archive(
    registry: &WorkspaceRegistry,
    root: &str,
    id: &str,
    workspace: &WorkspaceEnv,
    home: &Path,
) -> Result<TaskArchive> {
    let repo = open(registry, root, workspace)?;
    let _operation = lock_operation(&repo)?;
    let mut task = Store::open(home)?.task(&to_canon(&repo.local_path), id)?;
    if task.status == TaskStatus::Archived {
        return Err(GitError::command("task archive", "already archived"));
    }
    let active = active_repo(registry, &repo, &task)?;
    let lock = lock_for_repo(&active);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let links = managed_links(&active, &task)?;
    let snapshot = checkpoint::task_snapshot(&active, id, &links)?;
    task.snapshot = Some(snapshot.clone());
    Store::open(home)?.put(task.clone())?;
    let integration =
        worktree::manual_integration(&worktree::list(registry, &task.root, workspace)?);
    let target = worktree::legacy_target(&repo, &task.branch, &snapshot.parent, &integration);
    let removal = inspect_archive(registry, &repo, &active, &task, &snapshot, &links, target)?;
    Ok(TaskArchive {
        archive_script: task.archive_script.clone(),
        task,
        snapshot,
        removal,
        shared_restore_failures: vec![],
    })
}

pub fn archive(
    registry: &WorkspaceRegistry,
    root: &str,
    id: &str,
    _force: bool,
    workspace: &WorkspaceEnv,
    home: &Path,
) -> Result<TaskArchive> {
    archive_verified(registry, root, id, workspace, home, |_| Ok(None))
}

/// Supply trusted assignment evidence under the repository lock. The host
/// must hold release proof until return. A legacy request supplies None.
pub fn archive_verified<'a>(
    registry: &WorkspaceRegistry,
    root: &str,
    id: &str,
    workspace: &WorkspaceEnv,
    home: &Path,
    recheck: impl FnOnce(&TaskRecord) -> Result<Option<worktree::RemovalTarget<'a>>>,
) -> Result<TaskArchive> {
    let repo = open(registry, root, workspace)?;
    let _operation = lock_operation(&repo)?;
    let mut task = Store::open(home)?.task(&to_canon(&repo.local_path), id)?;
    if task.status != TaskStatus::Active {
        return Err(GitError::command("task archive", "task is not active"));
    }
    if !registry.is_authorized(Path::new(&task.path)) {
        return Err(GitError::PathOutsideWorkspace(PathBuf::from(&task.path)));
    }
    let active = active_repo(registry, &repo, &task)?;
    let lock = lock_for_repo(&active);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let links = managed_links(&active, &task)?;
    let snapshot = checkpoint::task_snapshot(&active, id, &links)?;
    task.snapshot = Some(snapshot.clone());
    let integration;
    let target = match recheck(&task)? {
        Some(target) if target.branch == task.branch && target.expected_tip == snapshot.parent => {
            target
        }
        Some(_) => {
            return Err(GitError::command(
                "task archive",
                "task branch or tip changed",
            ))
        }
        None => {
            integration =
                worktree::manual_integration(&worktree::list(registry, &task.root, workspace)?);
            worktree::legacy_target(&repo, &task.branch, &snapshot.parent, &integration)
        }
    };
    let removal = inspect_archive(registry, &repo, &active, &task, &snapshot, &links, target)?;
    if !removal.removable() {
        task.status = TaskStatus::Active;
        Store::open(home)?.put(task.clone())?;
        return Ok(TaskArchive {
            archive_script: task.archive_script.clone(),
            task,
            snapshot,
            removal,
            shared_restore_failures: vec![],
        });
    }
    task.status = TaskStatus::Archiving;
    Store::open(home)?.put(task.clone())?;
    let attempt = remove_with_shared(&task, &links, || {
        worktree::remove_locked(
            registry,
            &repo,
            &task.path,
            worktree::RemoveLimits::default(),
            target,
        )
    });
    complete_archive(registry, &repo, task, snapshot, attempt, home)
}

pub(crate) fn complete_archive(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    mut task: TaskRecord,
    snapshot: TaskSnapshot,
    attempt: (Result<WorktreeRemoveReport>, Vec<Skipped>),
    home: &Path,
) -> Result<TaskArchive> {
    let (removal, failures) = attempt;
    match removal {
        Ok(removal) => {
            task.status = if removal.removed {
                TaskStatus::Archived
            } else {
                TaskStatus::Active
            };
            recover_removed(registry, repo, &mut task, home)?;
            Store::open(home)?.put(task.clone())?;
            Ok(TaskArchive {
                archive_script: task.archive_script.clone(),
                task,
                snapshot,
                removal,
                shared_restore_failures: failures,
            })
        }
        Err(error) => {
            // A failed git remove can be partial. Keep Archiving unless the directory is gone.
            let recovery = recover_removed(registry, repo, &mut task, home);
            let mut detail = format!("removal failed: {error}");
            for failure in failures {
                detail.push_str(&format!("; restoring {}: {}", failure.path, failure.reason));
            }
            if let Err(error) = recovery {
                detail.push_str(&format!("; recovery failed: {error}"));
            }
            Err(GitError::command("task archive", detail))
        }
    }
}

fn recover_removed(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    task: &mut TaskRecord,
    home: &Path,
) -> Result<()> {
    if task.status == TaskStatus::Archived || task.snapshot.is_none() {
        return Ok(());
    }
    match std::fs::symlink_metadata(&task.path) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let key = |path: &str| {
        let path = super::super::plumbing::forward_slashes(&to_canon(Path::new(path)));
        if cfg!(windows) {
            path.to_lowercase()
        } else {
            path
        }
    };
    if worktree::list(registry, &task.root, &repo.workspace)?
        .iter()
        .any(|e| !e.is_main && key(&e.path) == key(&task.path))
    {
        return Err(GitError::command(
            "task recovery",
            "missing worktree may be offline; retained its registration",
        ));
    }
    task.status = TaskStatus::Archived;
    Store::open(home)?.put(task.clone())
}

pub fn restore(
    registry: &WorkspaceRegistry,
    root: &str,
    id: &str,
    reference: Option<&str>,
    workspace: &WorkspaceEnv,
    home: &Path,
) -> Result<TaskCreated> {
    let repo = open(registry, root, workspace)?;
    let _operation = lock_operation(&repo)?;
    let mut task = Store::open(home)?.task(&to_canon(&repo.local_path), id)?;
    recover_removed(registry, &repo, &mut task, home)?;
    if task.status != TaskStatus::Archived {
        return Err(GitError::command("task restore", "task is not archived"));
    }
    let mut snapshot = task
        .snapshot
        .clone()
        .ok_or_else(|| GitError::command("task restore", "no archive snapshot"))?;
    if resolve_commit(&repo, &snapshot.reference)? != snapshot.commit {
        return Err(GitError::command(
            "task restore",
            "snapshot ref has changed",
        ));
    }
    if let Some(reference) = reference {
        let prefix = format!("refs/tyller/tasks/{id}/archive/");
        let suffix = reference
            .strip_prefix(&prefix)
            .ok_or_else(|| GitError::InvalidRef(reference.into()))?;
        if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GitError::InvalidRef(reference.into()));
        }
        let commit = resolve_commit(&repo, reference)?;
        let parent = resolve_commit(&repo, &format!("{commit}^"))?;
        snapshot = TaskSnapshot {
            reference: reference.into(),
            commit,
            parent,
            captures_ignored_files: false,
        };
        task.snapshot = Some(snapshot.clone());
    }
    let config = project_config::read(registry, root, workspace)?;
    let reusable =
        super::super::plumbing::resolve_commit_opt(&repo, &format!("refs/heads/{}", task.branch))?
            .as_deref()
            == Some(snapshot.parent.as_str())
            && !worktree::list(registry, root, workspace)?
                .iter()
                .any(|e| e.branch.as_deref() == Some(task.branch.as_str()));
    let branch = if reusable {
        WorktreeBranch::ExistingBranch {
            name: task.branch.clone(),
        }
    } else {
        task.branch = choose_branch(&repo, &task.branch)?;
        WorktreeBranch::NewBranch {
            name: task.branch.clone(),
        }
    };
    let target = project_config::location(&config.worktree, &repo.local_path, home, &task.name)?;
    let mut store = Store::open(home)?;
    task.port = store.allocate(
        &Ports {
            base: config.ports.base,
            per_task: task.port_count,
        },
        Some(task.port),
    )?;
    task.path = to_canon(claim(&target, &repo.local_path, home)?);
    task.status = TaskStatus::Creating;
    if let Err(error) = store.put(task.clone()) {
        let _ = std::fs::remove_dir(&task.path);
        return Err(error);
    }
    drop(store);
    let add = WorktreeAddRequest {
        path: None,
        task_slug: None,
        branch,
        base: Some(snapshot.parent.clone()),
        include: vec![],
    };
    materialize(
        registry,
        &repo,
        home,
        task,
        add,
        Some(&snapshot),
        &config.scripts.setup,
    )
}

use super::*;

pub(super) fn materialize(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    home: &Path,
    mut task: TaskRecord,
    request: WorktreeAddRequest,
    snapshot: Option<&TaskSnapshot>,
    setup: &str,
) -> Result<TaskCreated> {
    if let Err(err) = worktree::add_claimed(
        registry,
        &task.root,
        &request,
        PathBuf::from(&task.path),
        &repo.workspace,
    ) {
        let _ = std::fs::remove_dir(&task.path);
        // A process interrupted after git succeeded remains visible and keeps its ports.
        if !Path::new(&task.path).join(".git").exists() {
            if snapshot.is_some() {
                task.status = TaskStatus::Archived;
                Store::open(home)?.put(task)?;
            } else {
                Store::open(home)?.forget(&task.id)?;
            }
        }
        return Err(err);
    }
    let result = (|| {
        let target = std::fs::canonicalize(&task.path)?;
        if let Some(snapshot) = snapshot {
            let restored = open_worktree(registry, &task.path, &repo.workspace)?;
            let hooks = super::super::plumbing::git_dir(&restored)?.join("tyller-empty-hooks");
            std::fs::create_dir_all(&hooks)?;
            let mut args = checkpoint::plumbing_config(&hooks);
            args.extend(os_args([
                "restore",
                "--source",
                &snapshot.commit,
                "--worktree",
                "--",
                ".",
            ]));
            run_ok(&restored, args, "task snapshot restore failed")?;
        }
        let copy = worktree::copy_ignored_included(repo, &target, &task.include)?;
        let (shared, mut skipped) = share(&repo.local_path, &target, &task.shared)?;
        skipped.extend(copy.skipped);
        task.shared_links = shared
            .iter()
            .map(|entry| {
                let relative = entry.trim_end_matches('/').to_string();
                std::fs::read_link(target.join(&relative))
                    .map(|target| (relative, to_canon(target)))
            })
            .collect::<std::io::Result<_>>()?;
        task.status = TaskStatus::Active;
        Store::open(home)?.put(task.clone())?;
        Ok(TaskCreated {
            env: environment(&task),
            task: task.clone(),
            setup_script: setup.into(),
            copied: copy.copied,
            shared,
            skipped,
            include_truncated: copy.truncated,
        })
    })();
    if result.is_err() {
        // Keep the recorded task and port reservation if cleanup cannot complete.
        if worktree::remove(registry, &task.root, &task.path, true, &repo.workspace)
            .is_ok_and(|r| r.removed)
        {
            if snapshot.is_some() {
                task.status = TaskStatus::Archived;
                Store::open(home)?.put(task)?;
            } else {
                Store::open(home)?.forget(&task.id)?;
            }
        }
    }
    result
}

pub(crate) fn link_privilege_missing(error: &std::io::Error, windows: bool) -> bool {
    windows && error.raw_os_error() == Some(1314)
}

pub(super) fn symlink(source: &Path, destination: &Path, directory: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        if directory {
            std::os::windows::fs::symlink_dir(source, destination)
        } else {
            std::os::windows::fs::symlink_file(source, destination)
        }
    }
    #[cfg(unix)]
    {
        let _ = directory;
        std::os::unix::fs::symlink(source, destination)
    }
}

fn share(root: &Path, target: &Path, entries: &[String]) -> Result<(Vec<String>, Vec<Skipped>)> {
    let mut shared = Vec::new();
    let mut skipped = Vec::new();
    for entry in entries {
        worktree::validate_include_pattern(entry).map_err(GitError::InvalidPath)?;
        let relative = entry.trim_end_matches('/');
        let src = root.join(relative);
        let canonical = match std::fs::canonicalize(&src) {
            Ok(path) => path,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if !canonical.starts_with(root) || canonical.starts_with(root.join(".git")) {
            return Err(GitError::PathOutsideWorkspace(canonical));
        }
        let dst = target.join(relative);
        if std::fs::symlink_metadata(&dst).is_ok() {
            skipped.push(Skipped {
                path: entry.clone(),
                reason: "already-exists".into(),
            });
            continue;
        }
        worktree::create_dirs_confined(target, relative)
            .map_err(|e| GitError::InvalidPath(e.into()))?;
        let linked = symlink(&canonical, &dst, canonical.is_dir());
        if let Err(error) = linked {
            if link_privilege_missing(&error, cfg!(windows)) {
                skipped.push(Skipped {
                    path: entry.clone(),
                    reason: "symlink-privilege-required".into(),
                });
                continue;
            }
            return Err(error.into());
        }
        shared.push(entry.clone());
    }
    Ok((shared, skipped))
}

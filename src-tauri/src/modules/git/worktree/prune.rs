//! Manual maintenance only. Never expire unrelated registrations as a side
//! effect of cleanup of one assignment.
use super::*;
use tyller_workspace_core::workspace::ReadRequest;

pub fn prune(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    workspace: &WorkspaceEnv,
) -> Result<PruneReport> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    let empty = || Ok(PruneReport { pruned: Vec::new() });
    let entries = list_entries(&repo)?;
    let before: HashSet<_> = entries
        .iter()
        .filter(|e| e.prunable && !e.locked && !e.is_main && !e.exists)
        .map(|e| PathBuf::from(&e.path))
        .collect();
    if before.is_empty() {
        return empty();
    }
    check_local(workspace)?;
    let _lock = lock_operation(&repo)?;
    let output = run_ok(
        &repo,
        os_args(["worktree", "prune", "--dry-run", "--verbose"]),
        "git worktree prune preview",
    )?;
    let admin = common_dir(&repo)?.join("worktrees");
    let mut seen = HashSet::new();
    for bytes in [&output.stdout, &output.stderr] {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return empty();
        };
        for line in text.lines() {
            let Some((id, _)) = line
                .strip_prefix("Removing worktrees/")
                .and_then(|v| v.split_once(": "))
            else {
                return empty();
            };
            if !matches!(
                Path::new(id).components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_)]
            ) {
                return empty();
            }
            let file = admin.join(id).join("gitdir");
            if file.canonicalize().ok().as_ref() != Some(&file) {
                return empty();
            }
            let data = backend_for(workspace).read(
                &file.to_string_lossy(),
                ReadRequest {
                    offset: 0,
                    limit: 16384,
                },
            )?;
            let Ok(value) = std::str::from_utf8(&data.bytes) else {
                return empty();
            };
            let git = Path::new(value.trim_end());
            let Some(path) = git.parent() else {
                return empty();
            };
            if data.size > 16384
                || !git.ends_with(".git")
                || !before.contains(path)
                || !registry.is_authorized(path)
                || !matches!(path.try_exists(), Ok(false))
                || !path.parent().is_some_and(|parent| parent.is_dir())
            {
                return empty();
            }
            seen.insert(path.to_owned());
        }
    }
    if seen != before || output.truncated || list_entries(&repo)? != entries {
        return empty();
    }
    run_ok(
        &repo,
        os_args(["worktree", "prune"]),
        "git worktree prune failed",
    )?;
    let after: HashSet<_> = list_entries(&repo)?
        .into_iter()
        .map(|e| PathBuf::from(e.path))
        .collect();
    let mut pruned = Vec::new();
    for path in before.difference(&after) {
        registry.revoke_derived(path);
        pruned.push(path.to_string_lossy().into_owned());
    }
    Ok(PruneReport { pruned })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::git::testutil::{scratch, TestRepo};
    #[test]
    fn unrelated_missing_registration_blocks_repo_wide_prune() {
        let repo = TestRepo::new();
        let (_dir, dir) = scratch();
        let ours = dir.join("ours");
        let other = dir.join("other");
        for path in [&ours, &other] {
            repo.git(&["worktree", "add", "--detach", path.to_str().unwrap()]);
            std::fs::remove_dir_all(path).unwrap();
        }
        repo.registry.authorize(&dir).unwrap();
        // A missing parent could be an offline disk.
        let moved = dir.with_extension("offline");
        std::fs::rename(&dir, &moved).unwrap();
        let outcome = prune(&repo.registry, &repo.path(), &repo.ws);
        std::fs::rename(&moved, &dir).unwrap();
        assert!(outcome.unwrap().pruned.is_empty());
        assert_eq!(
            repo.git(&["worktree", "list", "--porcelain"])
                .matches("prunable")
                .count(),
            2
        );
    }
}

use super::*;

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointInfo {
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub task_id: String,
    pub turn: u32,
    pub commit: String,
    pub tree: String,
    /// HEAD when the checkpoint was taken; `None` for an unborn branch.
    pub parent: Option<String>,
    pub created_at_secs: i64,
    /// The worktree that made it (not sent to the frontend).
    #[serde(skip)]
    pub worktree_id: Option<String>,
}

/// What a checkpoint does and does not capture, stated in the result so the UI
/// never has to assume.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointLimits {
    /// The snapshot is not atomic: files written while it runs may be mixed.
    pub atomic: bool,
    pub captures_ignored_files: bool,
    /// Submodules are recorded as their commit pointer only.
    pub captures_submodule_contents: bool,
    /// Restoring puts files back; what was staged is not recorded.
    pub captures_index_state: bool,
}

pub(super) const LIMITS: CheckpointLimits = CheckpointLimits {
    atomic: false,
    captures_ignored_files: false,
    captures_submodule_contents: false,
    captures_index_state: false,
};

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointCreated {
    #[serde(flatten)]
    pub info: CheckpointInfo,
    /// Two consecutive snapshot passes produced the same tree.
    pub consistent: bool,
    pub passes: u32,
    pub warnings: Vec<String>,
    pub unstable_paths: Vec<String>,
    pub limits: CheckpointLimits,
    pub duration_ms: u64,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A commit object for `tree` (no ref, no HEAD movement, never signed, a fixed
/// identity so a missing `user.name` cannot fail it).
pub(super) fn write_commit(
    repo: &ResolvedGitDirectory,
    admin: &Admin,
    tree: &str,
    parent: Option<&str>,
    message: &str,
) -> Result<String> {
    let mut args = os_args(["-c", "commit.gpgsign=false", "commit-tree", tree]);
    if let Some(parent) = parent {
        args.extend(os_args(["-p", parent]));
    }
    args.extend(os_args(["-F", "-"]));
    let output = run_git_with(
        &repo.workspace,
        Some(&repo.git_path),
        admin.plumb(args)?,
        crate::modules::git::types::DEFAULT_TIMEOUT_SECS,
        RunOptions {
            env: ["AUTHOR", "COMMITTER"]
                .iter()
                .flat_map(|who| {
                    [
                        (
                            OsString::from(format!("GIT_{who}_NAME")),
                            OsString::from("Tyller"),
                        ),
                        (
                            OsString::from(format!("GIT_{who}_EMAIL")),
                            OsString::from("tyller@localhost"),
                        ),
                    ]
                })
                .collect(),
            stdin: Some(format!("{message}\n").into_bytes()),
            ..Default::default()
        },
    )?;
    ensure_success(&output, "git commit-tree failed")?;
    Ok(stdout_text(&output))
}

fn prepare_archive_index(repo: &ResolvedGitDirectory, temp: &TempIndex) -> Result<()> {
    let listing = run_indexed(
        repo,
        temp,
        os_args(["ls-files", "--stage", "-v", "-z"]),
        None,
    )?;
    ensure_success(&listing, "task archive index scan failed")?;
    if listing.truncated {
        return Err(GitError::command(
            "task archive",
            "index scan was truncated",
        ));
    }
    let mut assumed = Vec::new();
    for record in listing.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let path = record
            .splitn(2, |b| *b == b'\t')
            .nth(1)
            .ok_or_else(|| GitError::command("task archive", "invalid index record"))?;
        if matches!(record.first(), Some(b'S' | b's')) {
            return Err(GitError::command(
                "task archive",
                "skip-worktree entries must be materialized before archiving",
            ));
        }
        if record.get(2..8) == Some(b"160000") {
            let relative = std::str::from_utf8(path)
                .map_err(|_| GitError::command("task archive", "non-UTF-8 submodule path"))?;
            let directory = super::super::utils::resolve_within_repo(&repo.local_path, relative)?;
            if directory.is_dir() && std::fs::read_dir(&directory)?.next().is_some() {
                return Err(GitError::command("task archive", format!("submodule {relative} contains data that the task snapshot cannot preserve; deinitialize it after saving its work")));
            }
        }
        if record.first().is_some_and(u8::is_ascii_lowercase) {
            assumed.extend_from_slice(path);
            assumed.push(0);
        }
    }
    if !assumed.is_empty() {
        let output = run_indexed(
            repo,
            temp,
            os_args(["update-index", "--no-assume-unchanged", "-z", "--stdin"]),
            Some(assumed),
        )?;
        ensure_success(&output, "task archive index flags failed")?;
    }
    Ok(())
}

pub(crate) fn task_snapshot(
    repo: &ResolvedGitDirectory,
    id: &str,
    excluded: &[String],
) -> Result<super::super::task_state::TaskSnapshot> {
    let temp = TempIndex::seeded(repo)?;
    prepare_archive_index(repo, &temp)?;
    let mut excluded = excluded.to_vec();
    if !excluded.is_empty() {
        let input = excluded
            .iter()
            .flat_map(|p| p.bytes().chain(std::iter::once(0)))
            .collect();
        let ignored = run_indexed(
            repo,
            &temp,
            os_args(["check-ignore", "--stdin", "-z"]),
            Some(input),
        )?;
        if ignored.timed_out || ignored.truncated || !matches!(ignored.exit_code, Some(0 | 1)) {
            return Err(GitError::command(
                "task archive",
                "shared-link ignore check failed",
            ));
        }
        // An exclusion below an ignored directory makes git add treat that directory as explicit.
        excluded.retain(|p| !ignored.stdout.split(|b| *b == 0).any(|b| b == p.as_bytes()));
    }
    let snapshot = snapshot_index(repo, true, &temp, &excluded)?;
    prepare_archive_index(repo, &temp)?;
    if !snapshot.consistent || !snapshot.unstable_paths.is_empty() || !snapshot.warnings.is_empty()
    {
        return Err(GitError::command(
            "task archive",
            "could not capture a complete, stable snapshot; stop writers and retry",
        ));
    }
    let parent = super::super::plumbing::resolve_commit(repo, "HEAD")?;
    let admin = Admin::new(repo)?;
    let commit = write_commit(
        repo,
        &admin,
        &snapshot.tree,
        Some(&parent),
        "task archive snapshot",
    )?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| GitError::command("task snapshot", e.to_string()))?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let reference = format!("refs/tyller/tasks/{id}/archive/{suffix}");
    run_ok(
        repo,
        admin.plumb(os_args(["update-ref", &reference, &commit, ""]))?,
        "git update-ref failed",
    )?;
    Ok(super::super::task_state::TaskSnapshot {
        reference,
        commit,
        parent,
        captures_ignored_files: false,
    })
}

pub fn create(
    registry: &WorkspaceRegistry,
    worktree: &str,
    task_id: &str,
    turn: u32,
    workspace: &WorkspaceEnv,
) -> Result<CheckpointCreated> {
    if !refs::is_valid_task_id(task_id) {
        return Err(GitError::InvalidRef(task_id.to_string()));
    }
    let started = Instant::now();
    let repo = open_worktree(registry, worktree, workspace)?;
    ensure_supported(&repo)?;
    let admin = Admin::new(&repo)?;
    let lock = lock_for_repo(&repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let name = refs::checkpoint_ref(task_id, turn);
    let mine = admin.worktree_id()?;
    // A task id reused by another worktree must not overwrite its checkpoints.
    let taken = list_records(&repo, task_id)?
        .into_iter()
        .any(|r| r.name == name && r.worktree_id.as_deref() != Some(mine.as_str()));
    if taken {
        return Err(GitError::command(
            "git checkpoint create",
            "that checkpoint belongs to another worktree",
        ));
    }

    let snapshot = snapshot_tree(&repo, true)?;
    let parent = head_commit_opt(&repo)?;
    let message = format!(
        "tyller checkpoint {task_id}/{turn}{WORKTREE_MARK}{mine}{}",
        left_out_lines(&snapshot.unstable_paths)
    );
    let commit = write_commit(&repo, &admin, &snapshot.tree, parent.as_deref(), &message)?;
    run_ok(
        &repo,
        admin.plumb(os_args(["update-ref", name.as_str(), commit.as_str()]))?,
        "git update-ref failed",
    )?;
    // The newest checkpoint is now what the worktree is measured against.
    clear_last_restore(&admin);

    Ok(CheckpointCreated {
        info: CheckpointInfo {
            ref_name: name,
            task_id: task_id.to_string(),
            turn,
            commit,
            tree: snapshot.tree,
            parent,
            created_at_secs: now_secs(),
            worktree_id: None,
        },
        consistent: snapshot.consistent,
        passes: snapshot.passes,
        warnings: snapshot.warnings,
        unstable_paths: reported(&snapshot.unstable_paths),
        limits: LIMITS,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

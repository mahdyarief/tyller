use super::*;

const LIST_FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(tree)%00%(parent)%00%(committerdate:unix)%00%(contents:subject)";

/// Every checkpoint ref's commit message ends with the id of the worktree that
/// made it, because refs live in the repository shared by all its worktrees:
/// only the owner may list, restore or prune them.
pub(super) const WORKTREE_MARK: &str = " wt:";

/// One line in the body of a checkpoint's message for every path its tree does
/// not hold. Lists read the subject only, so older versions skip these.
const LEFT_OUT_MARK: &str = "left-out: ";

pub(super) fn left_out_lines(paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let mut lines = String::from("\n");
    for path in paths {
        lines.push('\n');
        lines.push_str(LEFT_OUT_MARK);
        // As JSON, because a name may contain a line break.
        lines.push_str(&serde_json::Value::from(path.as_str()).to_string());
    }
    lines
}

/// What the tree of a checkpoint or safety snapshot does not hold. Empty for
/// any other commit and for checkpoints made before this was recorded.
pub(in crate::modules::git) fn left_out_of(
    repo: &ResolvedGitDirectory,
    commit: &str,
) -> Result<Vec<String>> {
    let output = run_ok(
        repo,
        os_args(["cat-file", "commit", commit]),
        "git cat-file failed",
    )?;
    let text = String::from_utf8_lossy(&output.stdout);
    let Some((_, message)) = text.split_once("\n\n") else {
        return Ok(Vec::new());
    };
    let subject = message.split('\n').next().unwrap_or_default();
    if !(subject.starts_with("tyller ") || subject.starts_with("terax "))
        || subject_worktree_id(subject).is_none()
    {
        return Ok(Vec::new());
    }
    if output.truncated {
        return Err(GitError::command("git cat-file", "the message is too long"));
    }
    Ok(message
        .split('\n')
        .filter_map(|line| line.strip_prefix(LEFT_OUT_MARK))
        .map(|path| serde_json::from_str(path).unwrap_or_else(|_| path.to_string()))
        .collect())
}

/// What the worktree is expected to look like right after a restore: the
/// restored checkpoint's tree. Kept in the worktree's git directory until the
/// next checkpoint is made (which replaces it as the baseline).
pub(super) struct LastRestore {
    pub(super) task_id: String,
    pub(super) ref_name: String,
    pub(super) tree: String,
}

pub(super) fn read_last_restore(admin: &Admin) -> Option<LastRestore> {
    let text = std::fs::read_to_string(admin.dir.join(LAST_RESTORE_FILE)).ok()?;
    let mut lines = text.lines();
    let task_id = lines.next()?.to_string();
    let ref_name = lines.next()?.to_string();
    let tree = lines.next()?.to_string();
    (refs::is_valid_task_id(&task_id) && refs::parse_restore_source(&ref_name).is_some()).then_some(
        LastRestore {
            task_id,
            ref_name,
            tree,
        },
    )
}

pub(super) fn write_last_restore(admin: &Admin, task_id: &str, ref_name: &str, tree: &str) {
    let _ = std::fs::write(
        admin.dir.join(LAST_RESTORE_FILE),
        format!("{task_id}\n{ref_name}\n{tree}\n"),
    );
}

pub(super) fn clear_last_restore(admin: &Admin) {
    let _ = std::fs::remove_file(admin.dir.join(LAST_RESTORE_FILE));
}

/// The worktree id a checkpoint commit subject ends with.
pub fn subject_worktree_id(subject: &str) -> Option<&str> {
    let id = subject.rsplit_once(WORKTREE_MARK)?.1.trim();
    (!id.is_empty()).then_some(id)
}

/// One line of `for-each-ref` output in `LIST_FORMAT`.
pub(super) struct RefRecord {
    pub(super) name: String,
    pub(super) commit: String,
    tree: String,
    pub(super) parent: Option<String>,
    created_at_secs: i64,
    pub(super) worktree_id: Option<String>,
}

fn parse_ref_records(output: &[u8]) -> Vec<RefRecord> {
    String::from_utf8_lossy(output)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\0');
            let name = fields.next()?.to_string();
            let commit = fields.next()?.to_string();
            let tree = fields.next()?.to_string();
            let parent = fields.next()?.split_whitespace().next().map(str::to_string);
            let created_at_secs = fields.next()?.parse().unwrap_or(0);
            let subject = fields.next().unwrap_or("");
            Some(RefRecord {
                name,
                commit,
                tree,
                parent,
                created_at_secs,
                worktree_id: subject_worktree_id(subject).map(str::to_string),
            })
        })
        .collect()
}

fn info_of(record: RefRecord) -> Option<CheckpointInfo> {
    let (task, turn) = refs::parse_checkpoint_ref(&record.name)?;
    Some(CheckpointInfo {
        task_id: task.to_string(),
        turn,
        ref_name: record.name,
        commit: record.commit,
        tree: record.tree,
        parent: record.parent,
        created_at_secs: record.created_at_secs,
        worktree_id: record.worktree_id,
    })
}

/// Parses `for-each-ref` output in `LIST_FORMAT`: the turn checkpoints, ordered
/// by turn (safety snapshots are not turns and are left out).
pub fn parse_checkpoint_list(output: &[u8]) -> Vec<CheckpointInfo> {
    let mut infos: Vec<CheckpointInfo> = parse_ref_records(output)
        .into_iter()
        .filter_map(info_of)
        .collect();
    infos.sort_by_key(|info| info.turn);
    infos
}

pub(super) fn list_records(repo: &ResolvedGitDirectory, task_id: &str) -> Result<Vec<RefRecord>> {
    let prefix = refs::checkpoint_task_prefix(task_id);
    let output = run_ok(
        repo,
        os_args(["for-each-ref", LIST_FORMAT, prefix.as_str()]),
        "git for-each-ref failed",
    )?;
    Ok(parse_ref_records(&output.stdout))
}

/// This worktree's turn checkpoints of `task_id`, ordered by turn.
pub(super) fn list_for(
    repo: &ResolvedGitDirectory,
    admin: &Admin,
    task_id: &str,
) -> Result<Vec<CheckpointInfo>> {
    // A worktree that never made a checkpoint has no id and owns nothing.
    let Some(mine) = admin.existing_worktree_id() else {
        return Ok(Vec::new());
    };
    let mut infos: Vec<CheckpointInfo> = list_records(repo, task_id)?
        .into_iter()
        .filter(|r| r.worktree_id.as_deref() == Some(mine.as_str()))
        .filter_map(info_of)
        .collect();
    infos.sort_by_key(|info| info.turn);
    Ok(infos)
}

pub fn list(
    registry: &WorkspaceRegistry,
    worktree: &str,
    task_id: &str,
    workspace: &WorkspaceEnv,
) -> Result<Vec<CheckpointInfo>> {
    if !refs::is_valid_task_id(task_id) {
        return Err(GitError::InvalidRef(task_id.to_string()));
    }
    let repo = open_worktree(registry, worktree, workspace)?;
    list_for(&repo, &Admin::new(&repo)?, task_id)
}

pub fn prune(
    registry: &WorkspaceRegistry,
    worktree: &str,
    task_id: &str,
    workspace: &WorkspaceEnv,
) -> Result<u32> {
    if !refs::is_valid_task_id(task_id) {
        return Err(GitError::InvalidRef(task_id.to_string()));
    }
    let repo = open_worktree(registry, worktree, workspace)?;
    let admin = Admin::new(&repo)?;
    let lock = lock_for_repo(&repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    // Turn checkpoints and the safety snapshots of restores, this worktree's
    // only: another worktree may use the same task id.
    let Some(mine) = admin.existing_worktree_id() else {
        return Ok(0);
    };
    let names: Vec<String> = list_records(&repo, task_id)?
        .into_iter()
        .filter(|r| r.worktree_id.as_deref() == Some(mine.as_str()))
        .map(|r| r.name)
        .collect();
    if names.is_empty() {
        return Ok(0);
    }
    let mut script = String::new();
    for name in &names {
        script.push_str("delete ");
        script.push_str(name);
        script.push('\n');
    }
    let output = run_git_with(
        &repo.workspace,
        Some(&repo.git_path),
        admin.plumb(os_args(["update-ref", "--stdin"]))?,
        crate::modules::git::types::DEFAULT_TIMEOUT_SECS,
        RunOptions {
            stdin: Some(script.into_bytes()),
            ..Default::default()
        },
    )?;
    ensure_success(&output, "git update-ref failed")?;
    clear_last_restore(&admin);
    Ok(names.len() as u32)
}

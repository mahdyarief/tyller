//! Reconcile an owned assignment with the live Git checkout. Only the host
//! may supply lifecycle evidence. Never infer release from a missing PTY.
use super::*;
use crate::modules::git::plumbing::{common_dir, stdout_text};
use worktree::{RemoveBlocker, Usage};

#[derive(Clone, Copy)]
pub(crate) struct Evidence {
    pub enabled: bool,
    pub hold: Option<&'static str>,
    pub usage: Usage,
}

// A replacement at the same path with the same branch must not inherit
// permission to remove the previous checkout. Bind to its .git file too.
pub(super) fn registration(path: &Path) -> Result<String> {
    let file = path.join(".git");
    let meta = file.symlink_metadata()?;
    if !meta.is_file() {
        return Err(stale());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    {
        Ok(format!("{:?}:{:?}", meta.created()?, meta.modified()?))
    }
}

fn stale() -> GitError {
    GitError::command("worker cleanup", "assignment changed")
}

pub(super) fn reason(report: &WorktreeRemoveReport) -> String {
    use RemoveBlocker::*;
    let has = |b| report.blockers.contains(&b);
    if report.untracked_count > 0 {
        return format!(
            "Kept worktree. Untracked files: {}.",
            report.untracked_count
        );
    }
    for (b, text) in [
        (LiveProcess, "A process is still using it."),
        (OpenTab, "A terminal tab or editor is open."),
        (Locked, "Git locked this checkout."),
        (Conflicts, "Resolve merge conflicts first."),
        (DirtyIndex, "There are staged changes."),
        (Edits, "There are uncommitted edits."),
        (Dirty, "The checkout has local changes."),
        (Ignored, "Ignored files remain."),
        (Submodule, "A submodule needs review."),
        (ChangedTip, "The branch tip changed."),
        (Unmerged, "The destination does not contain these commits."),
        (
            Unpublished,
            "Commits have not reached the remote destination.",
        ),
        (
            StaleTrackingRef,
            "Remote publication could not be verified.",
        ),
    ] {
        if has(b) {
            return format!("Kept worktree. {text}");
        }
    }
    if report.inconclusive.contains(&"publication".to_owned()) {
        return "Kept worktree. No confirmed publication destination.".into();
    }
    "Kept worktree. A safety check was incomplete.".into()
}

pub(crate) fn set_pin(
    home: &Path,
    root: &str,
    space: &str,
    id: &str,
    run: &str,
    pinned: bool,
) -> Result<()> {
    let mut store = Store::open(home)?;
    let mut task = store.by_id(root, id)?;
    let a = task.assignment.as_mut().ok_or_else(stale)?;
    let state = a.cleanup.as_mut().ok_or_else(stale)?;
    if a.space_id != space || a.run_id != run || state.removing || task.status != TaskStatus::Active
    {
        return Err(stale());
    }
    state.pinned = pinned;
    store.put(task)
}

fn current(store: &Store, task: &TaskRecord) -> Result<()> {
    let latest = store.by_id(&task.root, &task.id)?;
    if latest.path != task.path
        || latest.branch != task.branch
        || latest.status != task.status
        || latest.assignment != task.assignment
    {
        return Err(stale());
    }
    Ok(())
}

fn record(
    home: &Path,
    task: &TaskRecord,
    receipt: CleanupReceipt,
    interrupted: bool,
) -> Result<CleanupReceipt> {
    let mut store = Store::open(home)?;
    current(&store, task)?;
    let mut next = task.clone();
    let state = next
        .assignment
        .as_mut()
        .and_then(|a| a.cleanup.as_mut())
        .ok_or_else(stale)?;
    if let Some(last) = state.history.last() {
        if last.reason == receipt.reason
            && last.tip == receipt.tip
            && last.run_id == receipt.run_id
            && last.removed == receipt.removed
            && last.branch_kept == receipt.branch_kept
            && state.removing == interrupted
        {
            return Ok(last.clone());
        }
    }
    state.removing = interrupted;
    if receipt.removed {
        next.status = TaskStatus::Archived;
    }
    state.history.push(receipt.clone());
    store.put(next)?;
    Ok(receipt)
}

// Store only the fingerprint, never a remote URL that may contain credentials.
pub(super) fn remote_identity(
    repo: &ResolvedGitDirectory,
    publication: &Publication,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let Publication::Remote { remote, .. } = publication else {
        return None;
    };
    check_branch_name(repo, remote).ok()?;
    let url =
        stdout_text(&run_ok(repo, os_args(["remote", "get-url", remote]), "destination").ok()?);
    (!url.is_empty()).then(|| format!("{:x}", Sha256::digest(url.as_bytes())))
}

// Never trust a cached tracking ref alone. Reject implicit destinations and
// helpers. No fetch, ref updates or prompts. The stage-1 check requires the
// exact fresh SHA to match the recorded local tracking ref as well.
fn publication_tip(repo: &ResolvedGitDirectory, a: &WorktreeAssignment) -> Option<String> {
    let Publication::Remote {
        remote,
        destination,
    } = &a.publication
    else {
        return None;
    };
    if a.expected_tip == a.base_commit {
        return None;
    }
    check_branch_name(repo, remote).ok()?;
    check_branch_name(repo, destination.strip_prefix("refs/heads/")?).ok()?;
    let url =
        stdout_text(&run_ok(repo, os_args(["remote", "get-url", remote]), "destination").ok()?);
    if a.cleanup.as_ref()?.remote_identity.as_ref()? != &remote_identity(repo, &a.publication)? {
        return None;
    }
    if !url.starts_with("https://") && !Path::new(&url).is_absolute() {
        return None;
    }
    let out = run_git(
        &repo.workspace,
        Some(&repo.git_path),
        os_args([
            "-c",
            "credential.interactive=false",
            "-c",
            "credential.helper=",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.file.allow=always",
            "ls-remote",
            "--refs",
            "--exit-code",
            "--",
            &url,
            destination,
        ]),
        5,
    )
    .ok()?;
    if out.exit_code != Some(0) || out.timed_out || out.truncated {
        return None;
    }
    let text = stdout_text(&out);
    let (sha, name) = text.split_once('\t')?;
    (name == destination
        && sha.len() == a.base_commit.len()
        && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| sha.into())
}

pub(crate) fn inspect(
    registry: &WorkspaceRegistry,
    home: &Path,
    task: &TaskRecord,
    evidence: Evidence,
    now: u64,
    // Called only after a fully eligible preview, outside the operation lock.
    commit: impl FnOnce(&mut dyn FnMut() -> Result<CleanupReceipt>) -> Result<CleanupReceipt>,
) -> Result<CleanupReceipt> {
    let a = task.assignment.as_ref().ok_or_else(stale)?;
    let state = a.cleanup.as_ref().ok_or_else(stale)?;
    if task.status == TaskStatus::Archived {
        return state.history.last().cloned().ok_or_else(stale);
    }
    if !a.created_by_tyller || a.version != 1 {
        return Err(stale());
    }
    let mut receipt = CleanupReceipt {
        at: now,
        run_id: a.run_id.clone(),
        reason: String::new(),
        tip: a.expected_tip.clone(),
        removed: false,
        branch_kept: true,
    };
    let hold = |msg: &str| {
        record(
            home,
            task,
            CleanupReceipt {
                reason: format!("Kept worktree. {msg}"),
                ..receipt.clone()
            },
            state.removing,
        )
    };
    let Ok(repo) = open(registry, &task.root, &WorkspaceEnv::Local) else {
        return hold("The repository is unavailable.");
    };
    let (Ok(common), Ok(entries)) = (common_dir(&repo), inventory::entries(&repo)) else {
        return hold("Git could not verify the registered worktrees.");
    };
    let path = Path::new(&task.path);
    let entry = entries.iter().find(|e| Path::new(&e.path) == path);
    if a.common_dir != to_canon(&common) {
        return hold("The repository identity changed.");
    }
    if let Ok(false) = path.try_exists() {
        if state.removing && entry.is_none() && path.parent().is_some_and(|p| p.is_dir()) {
            receipt.removed = true;
            receipt.branch_kept = branch_exists(&repo, &task.branch).unwrap_or(true);
            receipt.reason =
                "Worktree missing after interrupted removal. No further deletion attempted.".into();
            registry.revoke_derived(path);
            return record(home, task, receipt, false);
        }
        return hold("The folder is missing or its drive is unavailable.");
    }
    if state.removing {
        return hold("An interrupted removal needs inspection.");
    }
    if a.stage != AssignmentStage::Bound {
        return hold("Launch did not finish. Inspect or retry.");
    }
    if inventory::classify(task, a, &common, entry) != InventoryReason::ExactMatch
        || registration(path).ok().as_ref() != Some(&state.registration)
        || task.branch != format!("tyller/{}", task.name)
        || path
            != home
                .join(assignment::project_dir(&repo, &a.common_dir))
                .join(&task.name)
    {
        return hold("Checkout ownership could not be verified.");
    }
    if state.pinned {
        return hold("Pinned.");
    }
    if !evidence.enabled {
        return hold("Automatic removal is off.");
    }
    if let Some(why) = evidence.hold {
        return hold(why);
    }
    match evidence.usage {
        Usage::LiveProcess => return hold("A process is still using it."),
        Usage::OpenTab => return hold("A terminal tab or editor is open."),
        Usage::Unknown => return hold("Process exit could not be verified."),
        Usage::Released => {}
    }
    if !registry.is_authorized(path) {
        return hold("Folder access is unavailable.");
    }
    let Some(tip) = entry.and_then(|e| e.head.as_ref()) else {
        return hold("Git could not confirm the branch tip.");
    };
    if state.reviewed_tip.as_ref().is_some_and(|old| old != tip) {
        return hold("The branch tip changed after review.");
    }
    let mut reviewed = task.clone();
    let assignment = reviewed.assignment.as_mut().ok_or_else(stale)?;
    assignment.expected_tip.clone_from(tip);
    assignment.cleanup.as_mut().ok_or_else(stale)?.reviewed_tip = Some(tip.clone());
    if state.reviewed_tip.is_none() {
        let mut store = Store::open(home)?;
        current(&store, task)?;
        store.put(reviewed.clone())?;
    }
    receipt.tip.clone_from(tip);
    let a = reviewed.assignment.as_ref().ok_or_else(stale)?;
    let fresh = publication_tip(&repo, a);
    reviewed
        .with_removal_target(evidence.usage, fresh.as_deref(), |target| {
            let Ok(preview) = worktree::preview_removal(
                registry,
                &task.root,
                &task.path,
                &WorkspaceEnv::Local,
                target,
            ) else {
                receipt.reason = "Kept worktree. Git could not verify removal.".into();
                return record(home, &reviewed, receipt, false);
            };
            if !preview.removable() {
                receipt.reason = reason(&preview);
                return record(home, &reviewed, receipt, false);
            }
            let mut prepared = reviewed.clone();
            prepared
                .assignment
                .as_mut()
                .and_then(|a| a.cleanup.as_mut())
                .ok_or_else(stale)?
                .removing = true;
            let mut attempted = false;
            let result = commit(&mut || {
                let (report, deleted) = worktree::remove_verified(
                    registry,
                    &task.root,
                    &task.path,
                    &WorkspaceEnv::Local,
                    || {
                        if registration(path)? != state.registration || common_dir(&repo)? != common
                        {
                            return Err(stale());
                        }
                        if fresh.is_some()
                            && state.remote_identity != remote_identity(&repo, &a.publication)
                        {
                            return Err(stale());
                        }
                        if tip != &a.base_commit
                            && matches!(a.publication, Publication::Local)
                            && !run_ok(&repo, os_args(["remote"]), "remotes")?
                                .stdout
                                .is_empty()
                        {
                            return Err(stale());
                        }
                        let mut store = Store::open(home)?;
                        current(&store, &reviewed)?;
                        store.put(prepared.clone())?;
                        attempted = true;
                        Ok(target)
                    },
                )?;
                let mut result = receipt.clone();
                result.removed = report.removed;
                result.branch_kept = !deleted;
                result.reason = if !report.removed {
                    reason(&report)
                } else if deleted {
                    "Removed worktree and integrated branch.".into()
                } else {
                    "Removed worktree. Git kept the branch.".into()
                };
                record(home, &prepared, result, false)
            });
            result.or_else(|_| {
                receipt.reason =
                    "Kept for inspection. The final safety check or removal did not complete."
                        .into();
                record(
                    home,
                    if attempted { &prepared } else { &reviewed },
                    receipt,
                    attempted,
                )
            })
        })
        .ok_or_else(stale)?
}

// Archived receipts also need to reach task history if a crash interrupted
// publication. The host returns their last receipt without invoking Git.
pub(crate) fn records(home: &Path) -> Result<Vec<TaskRecord>> {
    if !home.join(".tyller/task-worktrees.json").try_exists()? {
        return Ok(Vec::new());
    }
    Ok(Store::open(home)?
        .tasks()
        .iter()
        .filter(|t| t.assignment.as_ref().is_some_and(|a| a.cleanup.is_some()))
        .cloned()
        .collect())
}

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;

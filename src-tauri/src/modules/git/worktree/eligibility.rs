use super::*;

/// Host evidence for this check only. A cached tracking ref by itself is never
/// evidence of publication. Never deserialize this from a client.
#[derive(Debug, Clone, Copy)]
pub enum Publication<'a> {
    LocalOnly,
    Remote {
        tracking_ref: &'a str,
        fresh_tip: Option<&'a str>,
    },
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub enum Usage {
    Released,
    LiveProcess,
    OpenTab,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub struct RemovalTarget<'a> {
    pub branch: &'a str,
    pub expected_tip: &'a str,
    pub initial_tip: Option<&'a str>,
    pub integration_ref: &'a str,
    pub publication: Publication<'a>,
    pub created_by_tyller: bool,
    pub usage: Usage,
}

fn exact_ref(repo: &ResolvedGitDirectory, name: &str, prefix: &str) -> Option<String> {
    if !name.starts_with(prefix) || !refs::is_plausible_ref_name(name) {
        return None;
    }
    let result = run(repo, os_args(["show-ref", "--verify", "--hash", name])).ok()?;
    probe_conclusive(&result).then(|| stdout_text(&result))
}

fn ahead(repo: &ResolvedGitDirectory, tip: &str, destination: &str) -> Option<u32> {
    let output = run(
        repo,
        os_args([
            "--no-replace-objects",
            "rev-list",
            "--count",
            tip,
            "--not",
            destination,
            "--",
        ]),
    )
    .ok()?;
    if !probe_conclusive(&output) {
        return None;
    }
    stdout_text(&output).parse().ok()
}

pub(super) fn assess(
    repo: &ResolvedGitDirectory,
    entry: &WorktreeEntry,
    target: RemovalTarget<'_>,
    report: &mut WorktreeRemoveReport,
) {
    use RemoveBlocker::*;
    check_usage(target.usage, report);
    if entry.branch.as_deref() != Some(target.branch)
        || entry.head.as_deref() != Some(target.expected_tip)
    {
        report.blockers.push(ChangedTip);
        return;
    }
    let tip = target.expected_tip;
    let local = target.integration_ref;
    if local.is_empty() || local == format!("refs/heads/{}", target.branch) {
        report.inconclusive.push("integration-ref".into());
        return;
    }
    match exact_ref(repo, local, "refs/heads/").and_then(|id| ahead(repo, tip, &id)) {
        Some(0) => {}
        Some(count) => {
            report.unmerged_commits = count;
            report.blockers.push(Unmerged);
        }
        None => report.inconclusive.push("unmerged-commits".into()),
    }
    if target.initial_tip == Some(tip) {
        return;
    }
    match target.publication {
        Publication::LocalOnly => {}
        Publication::Unknown => report.inconclusive.push("publication".into()),
        Publication::Remote {
            tracking_ref,
            fresh_tip,
        } => match exact_ref(repo, tracking_ref, "refs/remotes/") {
            Some(id) if Some(id.as_str()) == fresh_tip => match ahead(repo, tip, &id) {
                Some(0) => {}
                Some(_) => report.blockers.push(Unpublished),
                None => report.inconclusive.push("publication".into()),
            },
            _ => report.blockers.push(StaleTrackingRef),
        },
    }
}

/// A submodule can have local state even when the superproject looks clean.
/// Skipped or assume-unchanged files also escape ordinary status checks.
pub(super) fn index_evidence(repo: &ResolvedGitDirectory, report: &mut WorktreeRemoveReport) {
    let Ok(output) = run(repo, os_args(["ls-files", "-v", "--stage", "-z"])) else {
        report.inconclusive.push("index".into());
        return;
    };
    if !probe_conclusive(&output) {
        report.inconclusive.push("index".into());
    }
    let mut hidden = false;
    let mut submodule = false;
    for record in output.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        hidden |= record[0].is_ascii_lowercase() || record[0] == b'S';
        submodule |= record.get(2..9) == Some(b"160000 ");
    }
    if hidden {
        report.inconclusive.push("hidden-index-entry".into());
    }
    if submodule {
        report.blockers.push(RemoveBlocker::Submodule);
    }
}

pub(super) fn status_evidence(bytes: &[u8], report: &mut WorktreeRemoveReport) {
    let mut tokens = bytes.split(|b| *b == 0).filter(|t| !t.is_empty());
    let mut index = false;
    let mut edits = false;
    let mut conflicts = false;
    while let Some(token) = tokens.next() {
        if token.len() < 4 || token[2] != b' ' {
            report.inconclusive.push("status".into());
            break;
        }
        let xy = &token[..2];
        if matches!(xy, b"??" | b"!!") {
            continue;
        }
        if xy.contains(&b'U') || matches!(xy, b"AA" | b"DD") {
            conflicts = true;
        } else {
            index |= xy[0] != b' ';
            edits |= xy[1] != b' ';
        }
        if xy.contains(&b'R') || xy.contains(&b'C') {
            tokens.next();
        }
    }
    for (seen, reason) in [
        (index, RemoveBlocker::DirtyIndex),
        (edits, RemoveBlocker::Edits),
        (conflicts, RemoveBlocker::Conflicts),
        (report.untracked_count > 0, RemoveBlocker::Untracked),
    ] {
        if seen {
            report.blockers.push(reason);
        }
    }
}

/// Deletion is optional. The caller holds the host's exclusive writer lease
/// through this operation. Recheck the tip and ancestry after folder removal.
/// Git -d can refuse (e.g. a different upstream); leave the branch in that case.
pub(super) fn delete_owned_branch(repo: &ResolvedGitDirectory, target: RemovalTarget<'_>) -> bool {
    let name = format!("refs/heads/{}", target.branch);
    if !target.created_by_tyller
        || !matches!(target.usage, Usage::Released)
        || name == target.integration_ref
        || check_branch_name(repo, target.branch).is_err()
        || !list_entries(repo).is_ok_and(|entries| {
            entries
                .iter()
                .all(|entry| entry.branch.as_deref() != Some(target.branch))
        })
        || exact_ref(repo, target.integration_ref, "refs/heads/")
            .and_then(|dest| ahead(repo, target.expected_tip, &dest))
            != Some(0)
        || exact_ref(repo, &name, "refs/heads/").as_deref() != Some(target.expected_tip)
    {
        return false;
    }
    run(repo, os_args(["branch", "-d", "--", target.branch]))
        .is_ok_and(|output| probe_conclusive(&output))
}

pub(super) fn verify_checkout(
    path: &str,
    worktree: &ResolvedGitDirectory,
    admin: &Path,
    common: &Path,
) -> Result<()> {
    use tyller_workspace_core::workspace::{EntryKind, ReadRequest};

    let backend = backend_for(&worktree.workspace);
    let git = worktree.local_path.join(".git");
    if backend.symlink_metadata(path)?.kind != EntryKind::Dir
        || backend.symlink_metadata(&git.to_string_lossy())?.kind != EntryKind::File
        || !same_path(path, &worktree.local_path)
        || !backlinks_to(&worktree.local_path, common)
        || common_dir(worktree)? != common
    {
        return Err(GitError::command("worktree", "invalid checkout backlink"));
    }
    let back = backend.read(
        &admin.join("gitdir").to_string_lossy(),
        ReadRequest {
            offset: 0,
            limit: 32768,
        },
    )?;
    if back.size > 32768
        || !std::str::from_utf8(&back.bytes).is_ok_and(|text| same_path(text.trim(), &git))
    {
        return Err(GitError::command("worktree", "invalid registration path"));
    }
    Ok(())
}

pub(super) fn check_usage(usage: Usage, report: &mut WorktreeRemoveReport) {
    match usage {
        Usage::LiveProcess => report.blockers.push(RemoveBlocker::LiveProcess),
        Usage::OpenTab => report.blockers.push(RemoveBlocker::OpenTab),
        Usage::Unknown => {
            report.inconclusive.push("usage".into());
            if !report.blockers.contains(&RemoveBlocker::Inconclusive) {
                report.blockers.push(RemoveBlocker::Inconclusive);
            }
        }
        Usage::Released => {}
    }
}

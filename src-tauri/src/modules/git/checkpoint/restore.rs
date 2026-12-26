use super::*;

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Records `snapshot` (the working tree about to be overwritten) under a fresh
/// `refs/tyller/checkpoints/<task>/prerestore-<millis>` ref. An existing ref is
/// never replaced.
fn write_safety_snapshot(
    repo: &ResolvedGitDirectory,
    admin: &Admin,
    task_id: &str,
    snapshot: &Snapshot,
    parent: Option<&str>,
    worktree: &str,
) -> Result<SafetySnapshot> {
    let tree = snapshot.tree.as_str();
    let message = format!(
        "tyller prerestore {task_id}{WORKTREE_MARK}{worktree}{}",
        left_out_lines(&snapshot.unstable_paths)
    );
    let commit = write_commit(repo, admin, tree, parent, &message)?;
    for millis in (now_millis()..).take(50) {
        let name = refs::prerestore_ref(task_id, millis);
        // An empty old value makes update-ref fail if the ref already exists.
        let output = run(
            repo,
            admin.plumb(os_args(["update-ref", name.as_str(), commit.as_str(), ""]))?,
        )?;
        if output.exit_code == Some(0) {
            return Ok(SafetySnapshot {
                ref_name: name,
                commit,
                tree: tree.to_string(),
            });
        }
    }
    Err(GitError::command(
        "git update-ref failed",
        "could not create the pre-restore safety ref",
    ))
}

fn tree_of(repo: &ResolvedGitDirectory, commit: &str) -> Result<String> {
    let output = run_ok(
        repo,
        os_args(["rev-parse", "--verify", &format!("{commit}^{{tree}}")]),
        "git rev-parse failed",
    )?;
    Ok(stdout_text(&output))
}

pub(in crate::modules::git) fn diff_trees(
    repo: &ResolvedGitDirectory,
    a: &str,
    b: &str,
) -> Result<Vec<DiffFileSummary>> {
    let output = run_ok(
        repo,
        os_args(["diff-tree", "-r", "-z", "--no-renames", a, b]),
        "git diff-tree failed",
    )?;
    if output.truncated {
        return Err(GitError::command("git diff-tree", "too many changed files"));
    }
    Ok(parse_raw_numstat_z(&output.stdout))
}

/// A path that may be written or removed during a restore: relative, no `..`,
/// nothing inside `.git`, no NUL or control characters.
pub fn is_safe_restore_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.chars().any(|c| c.is_control())
        && !path.split('/').any(|part| {
            part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
        })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RestorePlan {
    pub writes: Vec<String>,
    pub deletes: Vec<String>,
    pub skipped: Vec<Skipped>,
}

/// `changes` is the diff from the current tree to the checkpoint tree: what is
/// `Added` exists only in the checkpoint (write it), `Deleted` only now (remove
/// it).
pub fn plan_restore(changes: &[DiffFileSummary]) -> RestorePlan {
    let mut plan = RestorePlan::default();
    for change in changes {
        let skip = |reason: &str| Skipped {
            path: change.path.clone(),
            reason: reason.to_string(),
        };
        if !is_safe_restore_path(&change.path) {
            plan.skipped.push(skip("unsafe-path"));
            continue;
        }
        if change.submodule {
            plan.skipped.push(skip("submodule"));
            continue;
        }
        match change.status {
            FileStatus::Added | FileStatus::Modified => plan.writes.push(change.path.clone()),
            FileStatus::Deleted => plan.deletes.push(change.path.clone()),
            FileStatus::TypeChanged => {
                plan.deletes.push(change.path.clone());
                plan.writes.push(change.path.clone());
            }
            _ => plan.skipped.push(skip("unsupported-change")),
        }
    }
    plan
}

/// Removes a file or symlink without following symlinks in its parent chain,
/// then prunes directories that became empty. `Ok(false)` when already gone.
pub(in crate::modules::git) fn remove_tracked_path(
    root: &Path,
    rel: &str,
) -> std::result::Result<bool, String> {
    let full = root.join(rel);
    let Some(parent) = full.parent() else {
        return Err("no parent".into());
    };
    let canonical_parent = match std::fs::canonicalize(parent) {
        Ok(path) => path,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    if !canonical_parent.starts_with(root) {
        return Err("outside-worktree".into());
    }
    match std::fs::symlink_metadata(&full) {
        Ok(meta) if meta.is_dir() => return Err("is-directory".into()),
        Ok(_) => std::fs::remove_file(&full).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    }
    let mut dir = full.parent().map(Path::to_path_buf);
    while let Some(current) = dir {
        if current == root || !current.starts_with(root) || std::fs::remove_dir(&current).is_err() {
            break;
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    Ok(true)
}

/// Whether `rel` can be written without removing anything else. Git clears a
/// folder or a file that stands in the way, along with the ignored files in it.
pub(in crate::modules::git) fn way_is_clear(root: &Path, rel: &str) -> bool {
    let full = root.join(rel);
    let folder = std::fs::symlink_metadata(&full).is_ok_and(|m| m.is_dir());
    if folder && std::fs::remove_dir(&full).is_err() {
        return false;
    }
    full.ancestors()
        .skip(1)
        .take_while(|dir| *dir != root)
        .all(|dir| std::fs::symlink_metadata(dir).map_or(true, |m| m.is_dir()))
}

pub(in crate::modules::git) fn sync_index_to_head(
    repo: &ResolvedGitDirectory,
    admin: &Admin,
    paths: &[String],
) -> bool {
    let has_head = matches!(head_commit_opt(repo), Ok(Some(_)));
    for chunk in paths.chunks(INDEX_SYNC_CHUNK) {
        let mut args = if has_head {
            os_args(["--literal-pathspecs", "reset", "-q", "HEAD", "--"])
        } else {
            os_args([
                "--literal-pathspecs",
                "rm",
                "--cached",
                "-q",
                "-r",
                "--ignore-unmatch",
                "--",
            ])
        };
        args.extend(os_args(chunk));
        let Ok(args) = admin.plumb(args) else {
            return false;
        };
        match run(repo, args) {
            Ok(output) if output.exit_code == Some(0) => {}
            _ => return false,
        }
    }
    true
}

/// `target` as it is on disk after a restore that left some paths alone: those
/// are still what they were in `before`. The next restore compares with this.
fn tree_with(
    repo: &ResolvedGitDirectory,
    target: &str,
    before: &str,
    skipped: &[Skipped],
) -> Result<String> {
    let temp = TempIndex::empty(repo)?;
    let read = run_indexed(repo, &temp, os_args(["read-tree", target]), None)?;
    ensure_success(&read, "git read-tree failed")?;
    let mut records: Vec<u8> = Vec::new();
    for Skipped { path, .. } in skipped {
        records.extend_from_slice(format!("0 {}\t{path}\0", "0".repeat(before.len())).as_bytes());
    }
    for paths in skipped.chunks(200) {
        let mut args = os_args(["ls-tree", "-r", "-z", "--full-tree", before, "--"]);
        args.extend(paths.iter().map(|skipped| OsString::from(&skipped.path)));
        let listing = run_indexed(repo, &temp, args, None)?;
        ensure_success(&listing, "git ls-tree failed")?;
        if listing.truncated {
            return Err(GitError::command("git ls-tree failed", "too many paths"));
        }
        records.extend_from_slice(&listing.stdout);
    }
    let update = run_indexed(
        repo,
        &temp,
        os_args(["update-index", "-z", "--index-info"]),
        Some(records),
    )?;
    ensure_success(&update, "git update-index failed")?;
    write_tree(repo, &temp)
}

pub fn restore(
    registry: &WorkspaceRegistry,
    worktree: &str,
    reference: &str,
    force: bool,
    workspace: &WorkspaceEnv,
) -> Result<RestoreReport> {
    let Some(task_id) = refs::parse_restore_source(reference) else {
        return Err(GitError::InvalidRef(reference.to_string()));
    };
    let repo = open_worktree(registry, worktree, workspace)?;
    ensure_supported(&repo)?;
    let admin = Admin::new(&repo)?;
    let lock = lock_for_repo(&repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    // The refs are shared by every worktree of the repository; only a
    // checkpoint this worktree made may be restored into it.
    let mine = admin.existing_worktree_id().ok_or_else(|| {
        GitError::command(
            "git checkpoint restore",
            "no such checkpoint for this worktree",
        )
    })?;
    let target = list_records(&repo, task_id)?
        .into_iter()
        .find(|r| r.name == reference && r.worktree_id.as_deref() == Some(mine.as_str()))
        .ok_or_else(|| {
            GitError::command(
                "git checkpoint restore",
                "no such checkpoint for this worktree",
            )
        })?;
    let target_tree = tree_of(&repo, &target.commit)?;
    let target_left_out = left_out_of(&repo, &target.commit)?;
    let latest = list_for(&repo, &admin, task_id)?.pop();
    let target_parent = target.parent.clone();

    // What the worktree should look like if nobody touched it since: the tree
    // the last restore wrote when that happened after the latest checkpoint
    // (making a checkpoint clears the marker), otherwise the latest checkpoint.
    // Without this, restoring forward (turn 1, then turn 2) would always count
    // the first restore itself as a change.
    let after_restore = read_last_restore(&admin)
        .filter(|r| r.task_id == task_id && verify_tree(&repo, &r.tree).is_ok());
    let (baseline_tree, baseline_ref) = match (&after_restore, &latest) {
        (Some(restore), _) => (Some(restore.tree.clone()), Some(restore.ref_name.clone())),
        (None, Some(latest)) => (Some(latest.tree.clone()), Some(latest.ref_name.clone())),
        (None, None) => (None, None),
    };

    let snapshot = snapshot_tree(&repo, true)?;
    let mut report = RestoreReport {
        restored: false,
        refusal: None,
        latest_ref: latest.as_ref().map(|l| l.ref_name.clone()),
        baseline_ref,
        dirty: Vec::new(),
        dirty_total: 0,
        written: 0,
        removed: 0,
        skipped: Vec::new(),
        head_moved: head_commit_opt(&repo)? != target_parent,
        index_synced: true,
        consistent: snapshot.consistent,
        unstable_paths: reported(&snapshot.unstable_paths),
        safety: None,
        atomic: false,
    };

    if !force {
        if let Some(baseline) = &baseline_tree {
            let dirty = diff_trees(&repo, baseline, &snapshot.tree)?;
            if !dirty.is_empty() {
                report.dirty_total = dirty.len() as u32;
                report.dirty = dirty
                    .into_iter()
                    .take(MAX_DIRTY_REPORTED)
                    .map(|d| ChangedPath {
                        path: d.path,
                        status: d.status,
                    })
                    .collect();
                report.refusal = Some(RestoreRefusal::ChangedSinceLatest);
                return Ok(report);
            }
        }
    }

    let changes = diff_trees(&repo, &snapshot.tree, &target_tree)?;
    let mut plan = plan_restore(&changes);
    report.skipped.append(&mut plan.skipped);
    // Forced or not, two kinds of paths stay as they are: what lies in a
    // repository the snapshot could not look into, so nothing could bring it
    // back, and what the checkpoint left out, so it cannot say what was there.
    let keep = |path: &str| {
        let unseen = snapshot
            .unstable_paths
            .iter()
            .any(|root| root.as_str() != path && is_under(std::slice::from_ref(root), path));
        if unseen {
            Some("nested-repository")
        } else {
            is_under(&target_left_out, path).then_some("not-in-checkpoint")
        }
    };
    let mut kept: Vec<Skipped> = Vec::new();
    for paths in [&mut plan.writes, &mut plan.deletes] {
        paths.retain(|path| {
            let Some(reason) = keep(path) else {
                return true;
            };
            if !kept.iter().any(|skipped| skipped.path == *path) {
                kept.push(Skipped {
                    path: path.clone(),
                    reason: reason.into(),
                });
            }
            false
        });
    }
    report.skipped.append(&mut kept);

    // A path that is on disk but was not in the snapshot is an ignored file;
    // it is never overwritten.
    let in_snapshot: std::collections::HashSet<&str> = changes
        .iter()
        .filter(|c| c.status != FileStatus::Added)
        .map(|c| c.path.as_str())
        .collect();
    let mut writes: Vec<&String> = Vec::new();
    for path in &plan.writes {
        let exists = std::fs::symlink_metadata(repo.local_path.join(path)).is_ok();
        if exists && !in_snapshot.contains(path.as_str()) {
            report.skipped.push(Skipped {
                path: path.clone(),
                reason: "ignored-file-in-the-way".into(),
            });
        } else {
            writes.push(path);
        }
    }

    // Everything that can fail before the working tree is touched happens now:
    // the safety snapshot (so a forced or lossy restore can be undone) and the
    // private index the files are written from.
    let needs_safety = force || baseline_tree.as_ref().is_none_or(|t| *t != snapshot.tree);
    if needs_safety {
        let head = head_commit_opt(&repo)?;
        report.safety = Some(write_safety_snapshot(
            &repo,
            &admin,
            task_id,
            &snapshot,
            head.as_deref(),
            &mine,
        )?);
    }
    let staged = if writes.is_empty() {
        None
    } else {
        let temp = TempIndex::empty(&repo)?;
        let read = run_indexed(
            &repo,
            &temp,
            os_args(["read-tree", target_tree.as_str()]),
            None,
        )?;
        ensure_success(&read, "git read-tree failed")?;
        Some(temp)
    };

    let mut touched: Vec<String> = Vec::new();
    for path in &plan.deletes {
        match remove_tracked_path(&repo.local_path, path) {
            Ok(true) => {
                report.removed += 1;
                touched.push(path.clone());
            }
            Ok(false) => {}
            Err(reason) => report.skipped.push(Skipped {
                path: path.clone(),
                reason,
            }),
        }
    }

    writes.retain(|path| {
        let clear = way_is_clear(&repo.local_path, path);
        if !clear {
            report.skipped.push(Skipped {
                path: (*path).clone(),
                reason: "ignored-file-in-the-way".into(),
            });
        }
        clear
    });
    if let Some(temp) = staged.filter(|_| !writes.is_empty()) {
        let mut list: Vec<u8> = Vec::new();
        for path in &writes {
            list.extend_from_slice(path.as_bytes());
            list.push(0);
        }
        let checkout = run_indexed(
            &repo,
            &temp,
            os_args(["checkout-index", "-f", "-z", "--stdin"]),
            Some(list),
        )?;
        ensure_success(&checkout, "git checkout-index failed")?;
        report.written = writes.len() as u32;
        touched.extend(writes.iter().map(|p| (*p).clone()));
    }

    touched.sort();
    touched.dedup();
    if !touched.is_empty() {
        report.index_synced = sync_index_to_head(&repo, &admin, &touched);
    }
    let left = if report.skipped.is_empty() {
        target_tree
    } else {
        tree_with(&repo, &target_tree, &snapshot.tree, &report.skipped).unwrap_or(target_tree)
    };
    write_last_restore(&admin, task_id, reference, &left);
    report.restored = true;
    Ok(report)
}

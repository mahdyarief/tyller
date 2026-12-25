use super::*;

// ---------------------------------------------------------------- apply

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApplyHunksRequest {
    pub scope: GitDiffScope,
    pub path: String,
    pub old_path: Option<String>,
    pub mode: ApplyMode,
    pub selection: ApplySelection,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RefusalCode {
    Unchanged,
    StaleHunks,
    WholeFileOnly,
    UnsupportedScope,
    InvalidSelection,
    PatchRejected,
    NeedsSeparateScopes,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub code: RefusalCode,
    pub message: String,
    pub hunk_ids: Vec<String>,
}

/// Nothing is changed when `applied` is false.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOutcome {
    pub applied: bool,
    pub refusal: Option<Refusal>,
}

fn applied() -> ApplyOutcome {
    ApplyOutcome {
        applied: true,
        refusal: None,
    }
}

fn refused(code: RefusalCode, message: impl Into<String>, hunk_ids: Vec<String>) -> ApplyOutcome {
    ApplyOutcome {
        applied: false,
        refusal: Some(Refusal {
            code,
            message: message.into(),
            hunk_ids,
        }),
    }
}

fn covers_every_change(hunk: &DiffHunk, lines: Option<&BTreeSet<usize>>) -> bool {
    match lines {
        None => true,
        Some(selected) => hunk.changed_lines().all(|i| selected.contains(&i)),
    }
}

pub fn apply_hunks(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    request: &ApplyHunksRequest,
    workspace: &WorkspaceEnv,
) -> Result<ApplyOutcome> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    if !request.scope.allows(request.mode) {
        return Ok(refused(
            RefusalCode::UnsupportedScope,
            "that action does not apply to this diff scope",
            Vec::new(),
        ));
    }
    let rel = relative_spec(&repo, &request.path)?;
    let old_rel = request
        .old_path
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| relative_spec(&repo, p))
        .transpose()?;

    let lock = lock_for_repo(&repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let scope = resolve_scope(&repo, &request.scope)?;
    let Some(facts) = file_facts(&repo, &scope, &rel, old_rel.as_deref())? else {
        return Ok(refused(
            RefusalCode::Unchanged,
            "the file has no changes in this scope",
            Vec::new(),
        ));
    };
    let status = facts.summary.status;
    let whole_only = facts.untracked
        || !status.allows_hunks(
            facts.summary.binary,
            facts.summary.submodule,
            facts.summary.symlink,
        );
    let items = match &request.selection {
        ApplySelection::File => {
            whole_file(&repo, request.mode, &request.scope, &facts)?;
            return Ok(applied());
        }
        ApplySelection::Hunks { items } => items,
    };
    if items.is_empty() {
        return Ok(refused(
            RefusalCode::InvalidSelection,
            "no hunks selected",
            Vec::new(),
        ));
    }

    let (parsed, cut) = if whole_only && (facts.summary.binary || facts.summary.submodule) {
        (ParsedFileDiff::default(), false)
    } else {
        fetch_parsed(&repo, &scope, &facts)?
    };
    if cut {
        return Ok(refused(
            RefusalCode::WholeFileOnly,
            "the diff is too large for hunk selection; act on the whole file",
            Vec::new(),
        ));
    }
    let stale: Vec<String> = items
        .iter()
        .filter(|item| !parsed.hunks.iter().any(|h| h.id == item.id))
        .map(|item| item.id.clone())
        .collect();
    if !stale.is_empty() {
        return Ok(refused(
            RefusalCode::StaleHunks,
            "the file changed since the diff was loaded",
            stale,
        ));
    }

    let mut selections: Vec<(usize, Option<BTreeSet<usize>>)> = Vec::new();
    for item in items {
        let index = parsed
            .hunks
            .iter()
            .position(|h| h.id == item.id)
            .unwrap_or(0);
        if selections.iter().any(|(i, _)| *i == index) {
            return Ok(refused(
                RefusalCode::InvalidSelection,
                "a hunk was selected twice",
                vec![item.id.clone()],
            ));
        }
        selections.push((
            index,
            item.lines
                .as_ref()
                .map(|l| l.iter().map(|i| *i as usize).collect()),
        ));
    }
    selections.sort_by_key(|(i, _)| *i);

    let everything = selections.len() == parsed.hunks.len()
        && selections
            .iter()
            .all(|(i, lines)| covers_every_change(&parsed.hunks[*i], lines.as_ref()));
    if everything {
        whole_file(&repo, request.mode, &request.scope, &facts)?;
        return Ok(applied());
    }
    if whole_only {
        return Ok(refused(
            RefusalCode::WholeFileOnly,
            "this kind of change can only be applied to the whole file",
            Vec::new(),
        ));
    }

    let picks: Vec<HunkPick<'_>> = selections
        .iter()
        .map(|(i, lines)| HunkPick {
            hunk: &parsed.hunks[*i],
            lines: lines.as_ref(),
        })
        .collect();
    let anchor = match request.mode {
        ApplyMode::Stage => Anchor::Old,
        ApplyMode::Unstage | ApplyMode::Revert => Anchor::New,
    };
    let patch = match build_patch(&rel, &picks, anchor) {
        Ok(patch) => patch,
        Err(
            err @ (PatchError::BadLineSelection { .. } | PatchError::Empty | PatchError::Unordered),
        ) => {
            return Ok(refused(
                RefusalCode::InvalidSelection,
                err.to_string(),
                Vec::new(),
            ));
        }
        Err(err @ PatchError::NoNewlineHunk { .. }) => {
            return Ok(refused(
                RefusalCode::WholeFileOnly,
                err.to_string(),
                Vec::new(),
            ));
        }
    };

    let mut flags = vec!["apply", "--recount", "--whitespace=nowarn"];
    match (request.mode, &request.scope) {
        (ApplyMode::Stage, _) => flags.push("--cached"),
        (ApplyMode::Unstage, _) => flags.extend(["--cached", "--reverse"]),
        (ApplyMode::Revert, GitDiffScope::Uncommitted) => {
            if !index_matches_worktree(&repo, &rel)? {
                return Ok(refused(
                    RefusalCode::NeedsSeparateScopes,
                    "the file has staged and unstaged changes; unstage or revert the unstaged part first",
                    Vec::new(),
                ));
            }
            flags.extend(["--index", "--reverse"]);
        }
        (ApplyMode::Revert, _) => flags.push("--reverse"),
    }
    flags.push("-");
    let output = run_git_with(
        &repo.workspace,
        Some(&repo.git_path),
        os_args(flags),
        DEFAULT_TIMEOUT_SECS,
        RunOptions {
            stdin: Some(patch),
            ..Default::default()
        },
    )?;
    if output.timed_out {
        return Err(GitError::TimedOut("git apply"));
    }
    if output.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.lines().take(3).collect::<Vec<_>>().join("; ");
        return Ok(refused(RefusalCode::PatchRejected, message, Vec::new()));
    }
    Ok(applied())
}

fn index_matches_worktree(repo: &ResolvedGitDirectory, rel: &str) -> Result<bool> {
    let output = run(
        repo,
        os_args([
            "--literal-pathspecs",
            "diff",
            "--quiet",
            "--no-ext-diff",
            "--",
            rel,
        ]),
    )?;
    Ok(output.exit_code == Some(0))
}

fn paths_args(rel: &str, old: Option<&str>) -> Vec<OsString> {
    let mut args = os_args(["--", rel]);
    args.extend(old.map(OsString::from));
    args
}

fn with_prefix(prefix: &[&str], tail: Vec<OsString>) -> Vec<OsString> {
    let mut args = os_args(prefix.iter().copied());
    args.extend(tail);
    args
}

/// Reverting a staged rename puts `old` back from HEAD, which must therefore
/// be in HEAD and must not already be occupied by something else (restoring
/// over an unrelated file would destroy it).
fn ensure_rename_revertible(repo: &ResolvedGitDirectory, old: &str) -> Result<()> {
    let in_head = run(repo, os_args(["cat-file", "-e", &format!("HEAD:{old}")]))?;
    if in_head.exit_code != Some(0) {
        return Err(GitError::command(
            "git restore",
            format!("{old} is not in HEAD; nothing was changed"),
        ));
    }
    let occupied = file_meta(repo, &repo.local_path.join(old))?.is_some();
    let indexed = run(
        repo,
        os_args([
            "--literal-pathspecs",
            "ls-files",
            "--error-unmatch",
            "--",
            old,
        ]),
    )?;
    if occupied || indexed.exit_code == Some(0) {
        return Err(GitError::command(
            "git restore",
            format!("{old} exists again; nothing was changed"),
        ));
    }
    Ok(())
}

/// Whole-file stage / unstage / revert, which also covers the changes a hunk
/// patch cannot express: new, deleted, renamed, binary and mode-only files.
fn whole_file(
    repo: &ResolvedGitDirectory,
    mode: ApplyMode,
    scope: &GitDiffScope,
    facts: &FileFacts,
) -> Result<()> {
    let status = facts.summary.status;
    let rel = facts.summary.path.as_str();
    let old = facts
        .summary
        .old_path
        .as_deref()
        .filter(|_| status == FileStatus::Renamed);
    let paths = paths_args(rel, old);
    match mode {
        ApplyMode::Stage => {
            run_ok(
                repo,
                with_prefix(&["--literal-pathspecs", "add", "-A"], paths),
                "git add failed",
            )?;
        }
        ApplyMode::Unstage => {
            if head_commit_opt(repo)?.is_some() {
                run_ok(
                    repo,
                    with_prefix(&["--literal-pathspecs", "reset", "-q", "HEAD"], paths),
                    "git reset failed",
                )?;
            } else {
                run_ok(
                    repo,
                    with_prefix(
                        &[
                            "--literal-pathspecs",
                            "rm",
                            "--cached",
                            "-q",
                            "-r",
                            "--ignore-unmatch",
                        ],
                        paths,
                    ),
                    "git rm --cached failed",
                )?;
            }
        }
        ApplyMode::Revert => {
            if facts.untracked {
                if std::fs::symlink_metadata(repo.local_path.join(rel)).is_ok_and(|m| m.is_dir()) {
                    return Err(GitError::InvalidPath(format!("{rel} is a directory")));
                }
                run_ok(
                    repo,
                    with_prefix(
                        &["--literal-pathspecs", "clean", "-f", "-q"],
                        paths_args(rel, None),
                    ),
                    "git clean failed",
                )?;
            } else if matches!(scope, GitDiffScope::Uncommitted) {
                match status {
                    FileStatus::Added => {
                        run_ok(
                            repo,
                            with_prefix(
                                &["--literal-pathspecs", "rm", "-f", "-q"],
                                paths_args(rel, None),
                            ),
                            "git rm failed",
                        )?;
                    }
                    FileStatus::Renamed | FileStatus::Copied => {
                        // Two steps, ordered so that a failure can never lose
                        // anything: every precondition is checked first, the
                        // old side is put back (it only creates a file) and
                        // only then is the new side removed.
                        let mut restored_old: Option<&str> = None;
                        if status == FileStatus::Renamed {
                            let old = old.ok_or_else(|| {
                                GitError::InvalidPath("a rename needs its old path".into())
                            })?;
                            ensure_rename_revertible(repo, old)?;
                            run_ok(
                                repo,
                                with_prefix(
                                    &[
                                        "--literal-pathspecs",
                                        "restore",
                                        "--source=HEAD",
                                        "--staged",
                                        "--worktree",
                                    ],
                                    paths_args(old, None),
                                ),
                                "git restore failed",
                            )?;
                            restored_old = Some(old);
                        }
                        let removed = run_ok(
                            repo,
                            with_prefix(
                                &["--literal-pathspecs", "rm", "-f", "-q"],
                                paths_args(rel, None),
                            ),
                            "git rm failed",
                        );
                        if let Err(error) = removed {
                            // Undo the first half: `old` was absent before (checked
                            // above), so taking it out again restores the start state.
                            if let Some(old) = restored_old {
                                let _ = run(
                                    repo,
                                    with_prefix(
                                        &["--literal-pathspecs", "rm", "-f", "-q"],
                                        paths_args(old, None),
                                    ),
                                );
                            }
                            return Err(error);
                        }
                    }
                    _ => {
                        // Out of the index is not gone: `git rm --cached` leaves the
                        // file, and a restore would write over what it holds now.
                        if status == FileStatus::Deleted
                            && file_meta(repo, &repo.local_path.join(rel))?.is_some()
                        {
                            return Err(GitError::command(
                                "git restore",
                                format!("{rel} is still on disk; nothing was changed"),
                            ));
                        }
                        run_ok(
                            repo,
                            with_prefix(
                                &[
                                    "--literal-pathspecs",
                                    "restore",
                                    "--source=HEAD",
                                    "--staged",
                                    "--worktree",
                                ],
                                paths_args(rel, None),
                            ),
                            "git restore failed",
                        )?;
                    }
                }
            } else {
                run_ok(
                    repo,
                    with_prefix(
                        &["--literal-pathspecs", "restore", "--worktree"],
                        paths_args(rel, None),
                    ),
                    "git restore failed",
                )?;
            }
        }
    }
    Ok(())
}

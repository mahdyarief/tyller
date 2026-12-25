use super::*;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ContentsOmitted {
    TooLarge,
    Binary,
    Submodule,
    Disabled,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileContents {
    pub original: String,
    pub modified: String,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitFileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    /// The file has no changes in this scope (a stale view asked for it).
    pub unchanged: bool,
    pub binary: bool,
    pub submodule: bool,
    pub symlink: bool,
    pub added: u32,
    pub removed: u32,
    pub hunks: Vec<DiffHunk>,
    pub fingerprint: String,
    /// The patch exceeded its cap: `hunks` holds only the complete leading
    /// hunks, `added` / `removed` still carry git's exact totals.
    pub truncated: bool,
    pub contents: Option<FileContents>,
    pub contents_omitted: Option<ContentsOmitted>,
    pub from: DiffSide,
    pub to: DiffSide,
}

impl GitFileDiff {
    pub fn allows_hunk_selection(&self) -> bool {
        self.status
            .allows_hunks(self.binary, self.submodule, self.symlink)
            && !self.truncated
            && !self.hunks.is_empty()
    }
}

pub(super) enum SideContent {
    Binary,
    TooLarge,
    Text(String),
}

pub(super) fn incomplete_diff() -> GitError {
    GitError::Unsupported("Git could not read the complete change. Refresh the diff.")
}

pub(super) fn read_rev_side(repo: &ResolvedGitDirectory, spec: &str) -> Result<SideContent> {
    let size = run(repo, os_args(["cat-file", "-s", spec]))?;
    if size.timed_out {
        return Err(GitError::TimedOut("git cat-file"));
    }
    if size.exit_code != Some(0) || size.truncated {
        return Err(incomplete_diff());
    }
    let bytes: u64 = stdout_text(&size).parse().map_err(|_| incomplete_diff())?;
    if bytes > CONTENT_CAP_BYTES {
        return Ok(SideContent::TooLarge);
    }
    let blob = run_git_capped(
        &repo.workspace,
        Some(&repo.git_path),
        os_args(["cat-file", "blob", spec]),
        DEFAULT_TIMEOUT_SECS,
        CONTENT_CAP_BYTES as usize,
    )?;
    if blob.timed_out {
        return Err(GitError::TimedOut("git cat-file"));
    }
    if blob.exit_code != Some(0) || blob.truncated || blob.stdout.len() as u64 != bytes {
        return Err(incomplete_diff());
    }
    Ok(match decode_text(blob.stdout) {
        TextSource::Text(text) => SideContent::Text(text),
        TextSource::Binary => SideContent::Binary,
        TextSource::Missing => return Err(incomplete_diff()),
    })
}

fn read_side(repo: &ResolvedGitDirectory, side: &DiffSide, path: &str) -> Result<SideContent> {
    match side {
        DiffSide::Rev { id } => read_rev_side(repo, &format!("{id}:{path}")),
        DiffSide::Index => read_rev_side(repo, &format!(":{path}")),
        DiffSide::Worktree { tree: Some(id) } => read_rev_side(repo, &format!("{id}:{path}")),
        DiffSide::Worktree { tree: None } => {
            Ok(match read_review_file(repo, path, CONTENT_CAP_BYTES) {
                UntrackedRead::Text(bytes) => match decode_text(bytes) {
                    TextSource::Text(text) => SideContent::Text(text),
                    TextSource::Binary => SideContent::Binary,
                    TextSource::Missing => return Err(incomplete_diff()),
                },
                UntrackedRead::Symlink(target) => SideContent::Text(target),
                UntrackedRead::Large => SideContent::TooLarge,
                UntrackedRead::Binary => SideContent::Binary,
                UntrackedRead::Missing | UntrackedRead::Directory => return Err(incomplete_diff()),
            })
        }
    }
}

pub(super) fn load_contents(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    file: &DiffFileSummary,
    untracked_text: Option<Vec<u8>>,
    patch: &ParsedFileDiff,
) -> Result<(Option<FileContents>, Option<ContentsOmitted>)> {
    let original = match file.status {
        FileStatus::Added | FileStatus::Untracked => SideContent::Text(String::new()),
        _ => read_side(
            repo,
            &scope.from,
            file.old_path.as_deref().unwrap_or(&file.path),
        )?,
    };
    let modified = match file.status {
        FileStatus::Deleted => SideContent::Text(String::new()),
        FileStatus::Untracked => match untracked_text {
            Some(bytes) => SideContent::Text(String::from_utf8_lossy(&bytes).into_owned()),
            None => SideContent::TooLarge,
        },
        _ => read_side(repo, &scope.to, &file.path)?,
    };
    let omitted = |reason| Ok((None, Some(reason)));
    let text = |side: SideContent| match side {
        SideContent::Text(text) => Ok(text),
        SideContent::Binary => Err(ContentsOmitted::Binary),
        SideContent::TooLarge => Err(ContentsOmitted::TooLarge),
    };
    match (text(original), text(modified)) {
        (Ok(original), Ok(modified)) => {
            if file.status != FileStatus::Untracked
                && matches!(
                    scope.to,
                    DiffSide::Index | DiffSide::Worktree { tree: None }
                )
                && !patch.matches_contents(&original, &modified)
            {
                // Git attributes can change the bytes in the patch. Never pair
                // them with different text or run a converter to make them fit.
                if matches!(scope.to, DiffSide::Worktree { tree: None }) {
                    return omitted(ContentsOmitted::Disabled);
                }
                return Err(incomplete_diff());
            }
            Ok((Some(FileContents { original, modified }), None))
        }
        (Err(reason), _) | (_, Err(reason)) => omitted(reason),
    }
}

pub(super) struct FileFacts {
    pub(super) summary: DiffFileSummary,
    pub(super) untracked: bool,
    pub(super) untracked_text: Option<Vec<u8>>,
}

impl FileFacts {
    fn tracked(summary: DiffFileSummary) -> Self {
        Self {
            summary,
            untracked: false,
            untracked_text: None,
        }
    }
}

pub(super) fn file_facts(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    path: &str,
    old_path: Option<&str>,
) -> Result<Option<FileFacts>> {
    let mut specs = vec![path.to_string()];
    specs.extend(old_path.map(str::to_string));
    let (files, truncated) = tracked_summary(repo, scope, &specs)?;
    if truncated {
        return Err(incomplete_diff());
    }
    if let Some(summary) = files.into_iter().find(|f| f.path == path) {
        return Ok(Some(FileFacts::tracked(summary)));
    }
    if !scope.untracked {
        return Ok(None);
    }
    untracked_facts(repo, path, false)
}

pub(super) fn review_facts(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    path: &str,
    old_path: Option<&str>,
) -> Result<Option<FileFacts>> {
    let mut specs = vec![path.to_string()];
    specs.extend(old_path.map(str::to_string));
    let (files, truncated) = tracked_summary(repo, scope, &specs)?;
    if truncated {
        return Err(incomplete_diff());
    }
    if let Some(summary) = files.into_iter().find(|f| f.path == path) {
        if summary.approximate {
            return Err(incomplete_diff());
        }
        if scope.untracked
            && matches!(scope.from, DiffSide::Rev { .. })
            && summary.status == FileStatus::Deleted
            && std::fs::symlink_metadata(repo.local_path.join(path)).is_ok_and(|m| !m.is_dir())
        {
            let Some(replacement) = untracked_facts(repo, path, true)? else {
                return Ok(Some(FileFacts::tracked(summary)));
            };
            let (all, cut) = tracked_summary(repo, scope, &[])?;
            if cut {
                return Err(incomplete_diff());
            }
            if all
                .iter()
                .any(|f| f.status == FileStatus::Renamed && f.old_path.as_deref() == Some(path))
            {
                return Ok(Some(replacement));
            }
            return Err(separate_scopes());
        }
        return Ok(Some(FileFacts::tracked(summary)));
    }
    if !scope.untracked {
        return Ok(None);
    }
    untracked_facts(repo, path, true)
}

fn untracked_facts(
    repo: &ResolvedGitDirectory,
    path: &str,
    review: bool,
) -> Result<Option<FileFacts>> {
    let listed = run_ok(
        repo,
        os_args([
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            path,
        ]),
        "git ls-files failed",
    )?;
    if review && (listed.truncated || (!listed.stdout.is_empty() && !listed.stdout.ends_with(&[0])))
    {
        return Err(incomplete_diff());
    }
    // `ls-files` lists every untracked file under a directory pathspec, so a
    // directory would otherwise pass for an untracked file. Only an entry that
    // is exactly this path counts.
    if !listed
        .stdout
        .split(|b| *b == 0)
        .any(|entry| entry == path.as_bytes())
    {
        return Ok(None);
    }
    let mut summary = untracked_entry(path);
    let mut untracked_text = None;
    let content = if review {
        read_review_file(repo, path, CONTENT_CAP_BYTES)
    } else {
        read_untracked(&repo.local_path, path, UNTRACKED_COUNT_FILE_MAX)
    };
    match content {
        UntrackedRead::Text(bytes) => {
            summary.added = count_lines(&bytes);
            if review {
                untracked_text = Some(bytes);
            }
        }
        UntrackedRead::Binary => summary.binary = true,
        UntrackedRead::Symlink(target) => {
            summary.symlink = true;
            if review {
                summary.added = count_lines(target.as_bytes());
                untracked_text = Some(target.into_bytes());
            } else {
                summary.added = 1;
            }
        }
        UntrackedRead::Missing | UntrackedRead::Directory if review => {
            return Err(incomplete_diff())
        }
        _ => summary.approximate = true,
    }
    Ok(Some(FileFacts {
        summary,
        untracked: true,
        untracked_text,
    }))
}

fn parse_file_patch(output: &GitOutput, path: &str) -> ParsedFileDiff {
    diff::select_section(parse_unified(&output.stdout), path)
}

/// The hunks of `path` in `scope` (synthesized for an untracked file), whether
/// the patch was cut, and the parsed header.
pub(super) fn fetch_parsed(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    facts: &FileFacts,
) -> Result<(ParsedFileDiff, bool)> {
    if facts.untracked {
        return Ok(
            match read_untracked(&repo.local_path, &facts.summary.path, CONTENT_CAP_BYTES) {
                UntrackedRead::Text(bytes) => {
                    let (parsed, cut) = diff::synthesize_added_file(&bytes, MAX_SYNTH_LINES);
                    (parsed, cut)
                }
                UntrackedRead::Large => (ParsedFileDiff::default(), true),
                _ => (ParsedFileDiff::default(), false),
            },
        );
    }
    let mut specs = vec![facts.summary.path.clone()];
    specs.extend(facts.summary.old_path.iter().cloned());
    let output = run_git_capped(
        &repo.workspace,
        Some(&repo.git_path),
        diff_command(&["-U3", "--patch"], scope, &specs),
        DEFAULT_TIMEOUT_SECS,
        PATCH_CAP_BYTES,
    )?;
    if !output.truncated {
        ensure_success(&output, "git diff failed")?;
    }
    let mut parsed = parse_file_patch(&output, &facts.summary.path);
    let capped = diff::cap_lines(&mut parsed.hunks, MAX_DIFF_LINES);
    let cut = output.truncated || parsed.incomplete || capped;
    if cut {
        parsed.incomplete = true;
    }
    Ok((parsed, cut))
}

pub(super) fn review_patch(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    facts: &FileFacts,
) -> Result<(ParsedFileDiff, bool)> {
    let file = &facts.summary;
    if file.binary || file.submodule {
        return Ok((ParsedFileDiff::default(), false));
    }
    if facts.untracked {
        return Ok(match &facts.untracked_text {
            Some(bytes) => diff::synthesize_added_file(bytes, MAX_SYNTH_LINES),
            None => (ParsedFileDiff::default(), file.approximate),
        });
    }
    let (mut patch, cut) = fetch_parsed(repo, scope, facts)?;
    if !cut
        && matches!(file.status, FileStatus::TypeChanged | FileStatus::Unmerged)
        && !patch.matches_counts(file)
    {
        patch.incomplete = true;
        return Ok((patch, true));
    }
    if !cut
        && matches!(
            file.status,
            FileStatus::Modified
                | FileStatus::Added
                | FileStatus::Deleted
                | FileStatus::Renamed
                | FileStatus::Copied
        )
        && !patch.matches_counts(file)
    {
        return Err(incomplete_diff());
    }
    Ok((patch, cut))
}

pub fn diff_file(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    scope: &GitDiffScope,
    path: &str,
    old_path: Option<&str>,
    include_contents: bool,
    workspace: &WorkspaceEnv,
) -> Result<GitFileDiff> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    let pathspec = |path: &str| match scope {
        GitDiffScope::Range { .. } | GitDiffScope::Commit { .. } => {
            super::super::plumbing::tree_spec(path)
        }
        _ => relative_spec(&repo, path),
    };
    let rel = pathspec(path)?;
    let old_rel = old_path
        .filter(|p| !p.is_empty())
        .map(pathspec)
        .transpose()?;
    let resolved = resolve_scope(&repo, scope)?;
    if checkpoint::is_under(&resolved.left_out, &rel) {
        return Err(incomplete_diff());
    }
    let paths = std::iter::once(rel.as_str()).chain(old_rel.as_deref());
    let read = ReviewRead::start(&repo, &resolved, paths)?;
    let Some(facts) = review_facts(&repo, &resolved, &rel, old_rel.as_deref())? else {
        return read.finish(GitFileDiff {
            path: rel,
            old_path: old_rel,
            status: FileStatus::Modified,
            unchanged: true,
            binary: false,
            submodule: false,
            symlink: false,
            added: 0,
            removed: 0,
            hunks: Vec::new(),
            fingerprint: diff::fingerprint(&[]),
            truncated: false,
            contents: None,
            contents_omitted: None,
            from: resolved.from,
            to: resolved.to,
        });
    };

    let summary = &facts.summary;
    let (parsed, cut) = review_patch(&repo, &resolved, &facts)?;
    let binary = summary.binary || parsed.binary;
    let (contents, contents_omitted) = if !include_contents {
        (None, Some(ContentsOmitted::Disabled))
    } else if binary {
        (None, Some(ContentsOmitted::Binary))
    } else if summary.submodule {
        (None, Some(ContentsOmitted::Submodule))
    } else if summary.status == FileStatus::Unmerged {
        // An unmerged index has no stage-zero blob for a two-sided comparison.
        (None, Some(ContentsOmitted::Disabled))
    } else {
        load_contents(&repo, &resolved, summary, facts.untracked_text, &parsed)?
    };
    let (added, removed) = (summary.added, summary.removed);
    let fingerprint = diff::fingerprint(&parsed.hunks);
    read.finish(GitFileDiff {
        path: summary.path.clone(),
        old_path: summary.old_path.clone(),
        status: summary.status,
        unchanged: false,
        binary,
        submodule: summary.submodule,
        symlink: summary.symlink,
        added,
        removed,
        hunks: parsed.hunks,
        fingerprint,
        truncated: cut,
        contents,
        contents_omitted,
        from: resolved.from,
        to: resolved.to,
    })
}

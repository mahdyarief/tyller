use super::*;

pub(super) fn separate_scopes() -> GitError {
    GitError::Unsupported("A staged deletion has an untracked replacement. Review staged and unstaged changes separately.")
}

pub fn diff_summary(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    scope: &GitDiffScope,
    workspace: &WorkspaceEnv,
) -> Result<GitDiffSummary> {
    let repo = open_worktree(registry, repo_root, workspace)?;
    let resolved = resolve_scope(&repo, scope)?;
    let mut read = ReviewRead::start(&repo, &resolved, None)?;
    let (mut files, truncated) = tracked_summary(&repo, &resolved, &[])?;

    let mut untracked_truncated = false;
    if resolved.untracked {
        let (paths, cut) = list_untracked(&repo)?;
        untracked_truncated = cut;
        files.extend(summarize_untracked(&mut read, &paths));
    }
    files.retain(|file| !checkpoint::is_under(&resolved.left_out, &file.path));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if matches!(scope, GitDiffScope::Uncommitted)
        && files.windows(2).any(|pair| {
            pair[0].status == FileStatus::Deleted
                && pair[1].status == FileStatus::Untracked
                && pair[0].path == pair[1].path
        })
    {
        return Err(separate_scopes());
    }
    let totals = diff::totals(&files);
    read.finish(GitDiffSummary {
        files,
        totals,
        truncated,
        untracked_truncated,
        from: resolved.from,
        to: resolved.to,
        merge_base: resolved.merge_base,
        left_out: resolved.left_out,
    })
}

fn tracked_output(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    pathspecs: &[String],
    flags: &[&str],
    timeout_secs: u64,
    output_limit: usize,
) -> Result<GitOutput> {
    let output = run_git_capped(
        &repo.workspace,
        Some(&repo.git_path),
        diff_command(flags, scope, pathspecs),
        timeout_secs,
        output_limit,
    )?;
    if !output.truncated {
        ensure_success(&output, "git diff failed")?;
    } else if output.timed_out {
        return Err(GitError::TimedOut("git diff"));
    }
    Ok(output)
}

pub(super) fn tracked_summary(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    pathspecs: &[String],
) -> Result<(Vec<DiffFileSummary>, bool)> {
    let output = tracked_output(
        repo,
        scope,
        pathspecs,
        &["--raw", "--numstat", "-z"],
        DEFAULT_TIMEOUT_SECS,
        SUMMARY_CAP_BYTES,
    )?;
    let (mut files, incomplete) =
        diff::review_listing(&output.stdout, scope.untracked && !output.truncated);
    if scope.untracked && !output.truncated && !incomplete {
        verify_binary_changes(repo, scope, &mut files)?;
    }
    Ok((files, output.truncated || incomplete))
}

// Binary numstats use two dashes for both touched and changed files. Only
// changed files get a patch header.
fn verify_binary_changes(
    repo: &ResolvedGitDirectory,
    scope: &ResolvedScope,
    files: &mut Vec<DiffFileSummary>,
) -> Result<()> {
    let paths: Vec<_> = files
        .iter()
        .filter(|f| f.binary && f.status == FileStatus::Modified && !f.submodule)
        .map(|f| f.path.clone())
        .collect();
    if paths.is_empty() {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(DEFAULT_TIMEOUT_SECS);
    let mut remaining = SUMMARY_CAP_BYTES;
    let mut rest = paths.as_slice();
    let mut touched = BTreeSet::new();
    while !rest.is_empty() {
        // Leave room for the executable, options and WSL on Windows.
        let mut bytes = 0;
        let count = rest
            .iter()
            .take_while(|path| {
                bytes += path.len() + 3 + path.matches(['"', '\\']).count();
                bytes <= 24 * 1024
            })
            .count();
        if count == 0 || remaining == 0 {
            return Err(incomplete_diff());
        }
        let (batch, next) = rest.split_at(count);
        let seconds = deadline.saturating_duration_since(Instant::now()).as_secs();
        if seconds == 0 {
            return Err(GitError::TimedOut("git diff"));
        }
        let output = tracked_output(
            repo,
            scope,
            batch,
            &["--patch", "--no-prefix", "--no-renames"],
            seconds,
            remaining,
        )?;
        if output.truncated {
            return Err(incomplete_diff());
        }
        remaining -= output.stdout.len();
        touched.extend(touched_binaries(batch, &output.stdout)?);
        rest = next;
    }
    files.retain(|file| !file.binary || !touched.contains(file.path.as_str()));
    Ok(())
}

fn touched_binaries<'a>(paths: &'a [String], output: &[u8]) -> Result<BTreeSet<&'a str>> {
    let mut touched: BTreeSet<_> = paths.iter().map(String::as_str).collect();
    for patch in parse_unified(output) {
        let mut lines = patch.header.split(|b| *b == b'\n');
        let pair = lines
            .next()
            .and_then(|line| line.strip_prefix(b"diff --git "))
            .ok_or_else(incomplete_diff)?;
        let mode_change = lines
            .next()
            .is_some_and(|line| line.starts_with(b"old mode "))
            && lines
                .next()
                .is_some_and(|line| line.starts_with(b"new mode "));
        if patch.incomplete || !patch.hunks.is_empty() || !(patch.binary || mode_change) {
            return Err(incomplete_diff());
        }
        let (name, rest) = pair.split_at(pair.len() / 2);
        if rest.strip_prefix(b" ") != Some(name) {
            return Err(incomplete_diff());
        }
        let path = String::from_utf8(diff::unquote_c_style(name)).map_err(|_| incomplete_diff())?;
        if !touched.remove(path.as_str()) {
            return Err(incomplete_diff());
        }
    }
    Ok(touched)
}

/// Untracked, non-ignored files from the top-level, and whether the list was cut.
pub(super) fn list_untracked(repo: &ResolvedGitDirectory) -> Result<(Vec<String>, bool)> {
    let output = run_git_capped(
        &repo.workspace,
        Some(&repo.git_path),
        os_args(["ls-files", "--others", "--exclude-standard", "-z"]),
        DEFAULT_TIMEOUT_SECS,
        UNTRACKED_LIST_CAP_BYTES,
    )?;
    if output.timed_out || !output.truncated {
        ensure_success(&output, "git ls-files failed")?;
    }
    let mut paths: Vec<String> = output
        .stdout
        .split_inclusive(|b| *b == 0)
        .filter_map(|path| path.strip_suffix(&[0]))
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    let mut truncated =
        output.truncated || (!output.stdout.is_empty() && !output.stdout.ends_with(&[0]));
    if paths.len() > MAX_UNTRACKED_FILES {
        paths.truncate(MAX_UNTRACKED_FILES);
        truncated = true;
    }
    Ok((paths, truncated))
}

pub(super) enum UntrackedRead {
    Missing,
    Directory,
    Symlink(String),
    Large,
    Binary,
    Text(Vec<u8>),
}

pub(super) fn read_untracked(local_root: &Path, rel: &str, max: u64) -> UntrackedRead {
    let path = local_root.join(rel.trim_end_matches('/'));
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return UntrackedRead::Missing;
    };
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&path)
            .map(|t| t.to_string_lossy().into_owned())
            .unwrap_or_default();
        return UntrackedRead::Symlink(target);
    }
    if meta.is_dir() {
        return UntrackedRead::Directory;
    }
    if !meta.is_file() {
        return UntrackedRead::Missing;
    }
    if meta.len() > max {
        // Still sniff the head so a huge binary is reported as binary.
        if let Ok(mut file) = std::fs::File::open(&path) {
            use std::io::Read;
            let mut head = vec![0u8; diff::BINARY_SNIFF_BYTES];
            if let Ok(n) = file.read(&mut head) {
                if looks_binary(&head[..n]) {
                    return UntrackedRead::Binary;
                }
            }
        }
        return UntrackedRead::Large;
    }
    match std::fs::read(&path) {
        Ok(bytes) if looks_binary(&bytes) => UntrackedRead::Binary,
        Ok(bytes) => UntrackedRead::Text(bytes),
        Err(_) => UntrackedRead::Missing,
    }
}

fn read_server_file(repo: &ResolvedGitDirectory, path: &Path, max: u64) -> Result<UntrackedRead> {
    let Some(meta) = file_meta(repo, path)? else {
        return Ok(UntrackedRead::Missing);
    };
    let backend = backend_for(&repo.workspace);
    let path = forward_slashes(&path.to_string_lossy());
    Ok(match meta.kind {
        EntryKind::Symlink => UntrackedRead::Symlink(backend.read_link(&path)?),
        EntryKind::Dir => UntrackedRead::Directory,
        EntryKind::Other => UntrackedRead::Missing,
        EntryKind::File => {
            let limit = if meta.len > max {
                diff::BINARY_SNIFF_BYTES as u64
            } else {
                max
            };
            let bytes = backend.read(&path, ReadRequest { offset: 0, limit })?.bytes;
            if looks_binary(&bytes) {
                UntrackedRead::Binary
            } else if meta.len > max || bytes.len() as u64 > max {
                UntrackedRead::Large
            } else {
                UntrackedRead::Text(bytes)
            }
        }
    })
}

pub(super) fn read_review_file(repo: &ResolvedGitDirectory, rel: &str, max: u64) -> UntrackedRead {
    let mut remaining = max + 1;
    let path = repo.local_path.join(rel.trim_end_matches('/'));
    if repo.workspace.is_ssh() {
        return read_server_file(repo, &path, max).unwrap_or(UntrackedRead::Missing);
    }
    match std::fs::symlink_metadata(&path) {
        Ok(meta) => read_with_budget(&path, &meta, max, &mut remaining),
        Err(_) => UntrackedRead::Missing,
    }
}

fn read_with_budget(
    path: &Path,
    meta: &std::fs::Metadata,
    max: u64,
    remaining: &mut u64,
) -> UntrackedRead {
    use std::io::Read;

    if meta.file_type().is_symlink() {
        if meta.len() > *remaining {
            return UntrackedRead::Large;
        }
        return match std::fs::read_link(path) {
            Ok(target) => {
                *remaining = remaining.saturating_sub(target.as_os_str().len() as u64);
                UntrackedRead::Symlink(target.to_string_lossy().into_owned())
            }
            Err(_) => UntrackedRead::Missing,
        };
    }
    if meta.is_dir() {
        return UntrackedRead::Directory;
    }
    if !meta.is_file() {
        return UntrackedRead::Missing;
    }
    let max = max.min(*remaining);
    if meta.len() > max {
        let mut head = vec![0; diff::BINARY_SNIFF_BYTES.min(max as usize)];
        *remaining -= head.len() as u64;
        return match std::fs::File::open(path).and_then(|mut file| file.read(&mut head)) {
            Ok(n) if looks_binary(&head[..n]) => UntrackedRead::Binary,
            _ => UntrackedRead::Large,
        };
    }
    let limit = (max + 1).min(*remaining);
    let mut bytes = Vec::new();
    let result =
        std::fs::File::open(path).and_then(|file| file.take(limit).read_to_end(&mut bytes));
    *remaining -= bytes.len() as u64;
    // At the budget boundary a growing file can fill the buffer without EOF.
    if *remaining == 0
        && limit == meta.len()
        && !std::fs::symlink_metadata(path).is_ok_and(|after| after.len() == meta.len())
    {
        return UntrackedRead::Missing;
    }
    match result {
        Ok(len) if len as u64 > max => UntrackedRead::Large,
        Ok(len) if len as u64 != meta.len() => UntrackedRead::Missing,
        Ok(_) if looks_binary(&bytes) => UntrackedRead::Binary,
        Ok(_) => UntrackedRead::Text(bytes),
        Err(_) => UntrackedRead::Missing,
    }
}

pub(super) fn untracked_entry(path: &str) -> DiffFileSummary {
    DiffFileSummary {
        path: path.to_string(),
        old_path: None,
        status: FileStatus::Untracked,
        added: 0,
        removed: 0,
        binary: false,
        submodule: false,
        symlink: false,
        approximate: false,
    }
}

pub(super) fn summarize_untracked(
    read: &mut ReviewRead<'_>,
    paths: &[String],
) -> Vec<DiffFileSummary> {
    let mut budget = UNTRACKED_COUNT_TOTAL_BYTES;
    paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let mut entry = untracked_entry(path);
            // One round trip per file is too slow on a server.
            if index >= UNTRACKED_COUNT_FILES || budget == 0 || read.repo.workspace.is_ssh() {
                entry.approximate = true;
                return entry;
            }
            let file = read.repo.local_path.join(path.trim_end_matches('/'));
            let Ok(meta) = std::fs::symlink_metadata(&file) else {
                entry.approximate = true;
                return entry;
            };
            let Ok(before) = stamp(&meta) else {
                entry.approximate = true;
                return entry;
            };
            let content = read_with_budget(&file, &meta, UNTRACKED_COUNT_FILE_MAX, &mut budget);
            read.files.push((file, Stamp::Host(Some(before))));
            match content {
                UntrackedRead::Text(bytes) => entry.added = count_lines(&bytes),
                UntrackedRead::Binary => entry.binary = true,
                UntrackedRead::Symlink(target) => {
                    entry.symlink = true;
                    entry.added = count_lines(target.as_bytes());
                }
                UntrackedRead::Directory | UntrackedRead::Large | UntrackedRead::Missing => {
                    entry.approximate = true
                }
            }
            entry
        })
        .collect()
}

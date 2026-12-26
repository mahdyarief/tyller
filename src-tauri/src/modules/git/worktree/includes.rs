use super::*;

#[derive(Debug, Default)]
pub struct CopyReport {
    pub copied: Vec<String>,
    pub skipped: Vec<Skipped>,
    pub truncated: bool,
}

fn skip(path: &str, reason: &str) -> Skipped {
    Skipped {
        path: path.to_string(),
        reason: reason.to_string(),
    }
}

fn copy_one(
    src_root: &Path,
    dst_root: &Path,
    rel: &str,
    total: &mut u64,
) -> std::result::Result<(), &'static str> {
    let src = src_root.join(rel);
    let meta = std::fs::symlink_metadata(&src).map_err(|_| "missing")?;
    if meta.file_type().is_symlink() {
        return Err("symlink");
    }
    if !meta.is_file() {
        return Err("not-a-file");
    }
    let canonical_src = std::fs::canonicalize(&src).map_err(|_| "missing")?;
    if !canonical_src.starts_with(src_root) {
        return Err("outside-repository");
    }
    if meta.len() > MAX_INCLUDE_FILE_BYTES {
        return Err("too-large");
    }
    if total.saturating_add(meta.len()) > MAX_INCLUDE_TOTAL_BYTES {
        return Err("budget-exceeded");
    }
    let dst = dst_root.join(rel);
    if std::fs::symlink_metadata(&dst).is_ok() {
        return Err("already-exists");
    }
    let parent = create_dirs_confined(dst_root, rel)?;
    let canonical_parent = std::fs::canonicalize(&parent).map_err(|_| "create-dir-failed")?;
    if !canonical_parent.starts_with(dst_root) {
        return Err("outside-worktree");
    }
    let mut input = std::fs::File::open(&src).map_err(|_| "unreadable")?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        // Created with its final mode, so a `0600` secret is never readable
        // under a looser default for the moment it takes to copy it.
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(meta.permissions().mode() & 0o7777);
    }
    let mut output = options.open(&dst).map_err(|_| "already-exists")?;
    if io::copy(&mut input, &mut output).is_err() {
        drop(output);
        let _ = std::fs::remove_file(&dst);
        return Err("copy-failed");
    }
    let _ = std::fs::set_permissions(&dst, meta.permissions());
    *total += meta.len();
    Ok(())
}

/// Creates the directories above `rel` under `root` one level at a time and
/// gives up the moment a component is not a plain directory (a symlink could
/// lead out of the worktree), so nothing is ever created outside it. Returns
/// the directory the file goes into.
pub(crate) fn create_dirs_confined(
    root: &Path,
    rel: &str,
) -> std::result::Result<PathBuf, &'static str> {
    let Some((dir, _name)) = rel.rsplit_once('/') else {
        return Ok(root.to_path_buf());
    };
    let mut current = root.to_path_buf();
    for component in dir.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err("invalid-path");
        }
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err("outside-worktree"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir(&current).map_err(|_| "create-dir-failed")?;
            }
            Err(_) => return Err("create-dir-failed"),
        }
    }
    Ok(current)
}

/// How deep below the static prefix a match can sit: a pattern without `**`
/// (or braces, which may hide a slash) names a fixed number of components.
pub fn walk_depth(pattern: &str, prefix: &str) -> Option<usize> {
    if pattern.contains("**") || pattern.contains('{') {
        return None;
    }
    let components = pattern.split('/').count();
    let skipped = if prefix.is_empty() {
        0
    } else {
        prefix.split('/').count()
    };
    Some(components.saturating_sub(skipped).max(1))
}

/// Copies the files matching `patterns` from `src_root` into `dst_root`, never
/// overwriting, never following symlinks, never leaving either root, within
/// file-count and byte budgets. Literal patterns are `stat`ed directly; only a
/// wildcard pattern walks, and only below its static directory prefix.
pub fn copy_included(src_root: &Path, dst_root: &Path, patterns: &[String]) -> CopyReport {
    copy_included_inner(src_root, dst_root, patterns, None)
        .expect("unfiltered copying has no git operations")
}

pub(crate) fn copy_ignored_included(
    repo: &ResolvedGitDirectory,
    dst: &Path,
    patterns: &[String],
) -> Result<CopyReport> {
    copy_included_inner(&repo.local_path, dst, patterns, Some(repo))
}

fn copy_included_inner(
    src_root: &Path,
    dst_root: &Path,
    patterns: &[String],
    repo: Option<&ResolvedGitDirectory>,
) -> Result<CopyReport> {
    let mut report = CopyReport::default();
    let mut candidates: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |rel: String, candidates: &mut Vec<String>| {
        if seen.insert(rel.clone()) {
            candidates.push(rel);
        }
    };

    for pattern in patterns {
        if !has_glob_meta(pattern) {
            push(pattern.trim_end_matches('/').to_string(), &mut candidates);
            continue;
        }
        // `*` stays inside one path component and only `**` crosses `/`, so
        // `apps/*/.env` is not `apps/a/b/c/.env`.
        let Ok(glob) = GlobBuilder::new(pattern).literal_separator(true).build() else {
            report.skipped.push(skip(pattern, "invalid-glob"));
            continue;
        };
        let mut builder = GlobSetBuilder::new();
        builder.add(glob);
        let Ok(set) = builder.build() else {
            report.skipped.push(skip(pattern, "invalid-glob"));
            continue;
        };
        let prefix = static_prefix(pattern);
        let start = if prefix.is_empty() {
            src_root.to_path_buf()
        } else {
            src_root.join(&prefix)
        };
        if !start.is_dir() {
            continue;
        }
        let max_depth = walk_depth(pattern, &prefix);
        let walker = ignore::WalkBuilder::new(&start)
            .standard_filters(false)
            .follow_links(false)
            .max_depth(max_depth)
            .filter_entry(|entry| {
                // The repository's own directory and dependency / cache trees
                // are never walked below the start directory: a `.env.*` found
                // only after 100k entries of `target/` would be a missed file.
                entry.depth() == 0
                    || !entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name == ".git" || REGENERABLE.contains(&name))
            })
            .build();
        let mut visited = 0usize;
        for entry in walker.flatten() {
            visited += 1;
            if visited > MAX_INCLUDE_WALK_ENTRIES {
                report.truncated = true;
                break;
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(src_root) else {
                continue;
            };
            let rel = crate::modules::git::plumbing::forward_slashes(&rel.to_string_lossy());
            if set.is_match(&rel) {
                push(rel, &mut candidates);
            }
        }
    }

    candidates.sort();
    if repo.is_some() {
        candidates.retain(|relative| {
            let mut path = src_root.to_path_buf();
            for component in Path::new(relative).components() {
                path.push(component);
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                    report.skipped.push(skip(relative, "symlink"));
                    return false;
                }
            }
            true
        });
    }
    if let Some(repo) = repo.filter(|_| !candidates.is_empty()) {
        let input = candidates
            .iter()
            .flat_map(|p| p.bytes().chain(std::iter::once(0)))
            .collect();
        let output = super::super::process::run_git_with(
            &repo.workspace,
            Some(&repo.git_path),
            os_args(["check-ignore", "--stdin", "-z"]),
            DEFAULT_TIMEOUT_SECS,
            super::super::process::RunOptions {
                stdin: Some(input),
                stdout_cap: 4 * 1024 * 1024,
                ..Default::default()
            },
        )?;
        if output.timed_out || output.truncated || !matches!(output.exit_code, Some(0 | 1)) {
            return Err(GitError::command(
                "task include",
                "could not determine ignored files",
            ));
        }
        let ignored: HashSet<_> = output
            .stdout
            .split(|b| *b == 0)
            .filter_map(|p| std::str::from_utf8(p).ok())
            .collect();
        candidates.retain(|p| ignored.contains(p.as_str()));
    }
    let mut total = 0u64;
    for rel in candidates {
        if report.copied.len() >= MAX_INCLUDE_FILES {
            report.truncated = true;
            report.skipped.push(skip(&rel, "file-limit"));
            continue;
        }
        match copy_one(src_root, dst_root, &rel, &mut total) {
            Ok(()) => report.copied.push(rel),
            Err("missing") => {}
            Err(reason) => {
                if reason == "budget-exceeded" {
                    report.truncated = true;
                }
                report.skipped.push(skip(&rel, reason));
            }
        }
    }
    Ok(report)
}

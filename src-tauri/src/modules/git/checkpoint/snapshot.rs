use super::*;


#[derive(Debug)]
pub struct Snapshot {
    pub tree: String,
    pub consistent: bool,
    pub passes: u32,
    pub warnings: Vec<String>,
    /// Everything the tree does not hold: files that kept disappearing or could
    /// not be read (for a tracked file the index's version is recorded instead)
    /// and nested repositories without a commit. Never shortened, because a
    /// restore relies on it; `reported` shortens it for people.
    pub unstable_paths: Vec<String>,
}

/// Whether `path` is one of `roots` or lies inside one.
pub(in crate::modules::git) fn is_under(roots: &[String], path: &str) -> bool {
    roots.iter().any(|root| {
        path.strip_prefix(root.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

pub(super) fn reported(paths: &[String]) -> Vec<String> {
    paths.iter().take(MAX_UNSTABLE_REPORTED).cloned().collect()
}

pub(in crate::modules::git) fn ensure_supported(repo: &ResolvedGitDirectory) -> Result<()> {
    if !repo.workspace.is_local() {
        return Err(GitError::Unsupported(
            "checkpoints are only supported in local workspaces",
        ));
    }
    Ok(())
}

fn warn(warnings: &mut Vec<String>, code: &str) {
    if !warnings.iter().any(|w| w == code) {
        warnings.push(code.to_string());
    }
}

/// The file git reports it could not `stat`: it was listed by the directory
/// walk and gone (or being replaced) by the time git looked, i.e. an agent
/// writing while we snapshot.
pub fn vanished_path(stderr: &str) -> Option<String> {
    let line = stderr.lines().find(|l| l.contains("unable to stat '"))?;
    let rest = line.split_once("unable to stat '")?.1;
    let end = rest.rfind("': ")?;
    Some(rest[..end].to_string())
}

/// Every `error:` of git, without that word. A name may contain a line break,
/// so an error goes on until the next one.
fn errors(stderr: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(stderr);
    std::iter::from_fn(move || {
        let (error, next) = match rest?.split_once("\nerror: ") {
            Some((error, next)) => (error, Some(next)),
            None => (rest?, None),
        };
        rest = next;
        Some(error)
    })
    .map(|error| error.strip_prefix("error: ").unwrap_or(error))
}

/// Files `git add --ignore-errors` reported as unreadable or changing mid-read.
pub fn unindexed_paths(stderr: &str) -> Vec<String> {
    errors(stderr)
        .filter_map(|error| {
            let rest = error.strip_prefix("unable to index file '")?;
            let path = match rest.split_once("'\n") {
                Some((path, _)) => path,
                None => rest.strip_suffix('\'')?,
            };
            // Newer Git names a nested repository here too, with a slash.
            Some(path.trim_end_matches('/').to_string())
        })
        .collect()
}

/// Repositories nested in the worktree that have no commit yet. Git cannot
/// record them, but it adds everything else.
pub fn empty_repositories(stderr: &str) -> Vec<String> {
    errors(stderr)
        .filter_map(|error| {
            let rest = error.strip_prefix('\'')?;
            let (path, _) = rest.split_once("' does not have a commit checked out")?;
            Some(path.trim_end_matches('/').to_string())
        })
        .collect()
}

/// One `git add -A` pass over the private index. A file that vanishes aborts
/// git's whole pass (the index is left unwritten, so a retry starts clean);
/// the pass is retried with that file excluded and the file is reported in
/// `unstable` rather than failing the snapshot.
fn add_everything(
    repo: &ResolvedGitDirectory,
    temp: &TempIndex,
    warnings: &mut Vec<String>,
    unstable: &mut Vec<String>,
    excluded: &[String],
) -> Result<()> {
    let mut vanished: Vec<String> = Vec::new();
    for attempt in 1..=(ADD_ATTEMPTS + MAX_VANISHED_FILES as u32) {
        let mut args = os_args(["add", "-A", "--ignore-errors", "--", "."]);
        args.extend(
            vanished
                .iter()
                .chain(excluded)
                .map(|path| OsString::from(format!(":(exclude,literal){path}"))),
        );
        let output = run_indexed(repo, temp, args, None)?;
        if output.timed_out {
            return Err(GitError::TimedOut("git add"));
        }
        if output.exit_code == Some(0) {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let repositories = empty_repositories(&stderr);
        if !stderr.contains("fatal:")
            && (stderr.contains("unable to index file") || !repositories.is_empty())
        {
            // `--ignore-errors`: files that could not be read are skipped, the
            // rest was added and the index written; git only exits non-zero.
            if output.stderr.len() >= MAX_OUTPUT_BYTES {
                return Err(GitError::command(
                    "git add failed",
                    "too many files could not be read",
                ));
            }
            warn(warnings, "unreadable-files");
            for path in unindexed_paths(&stderr).into_iter().chain(repositories) {
                if !unstable.contains(&path) {
                    unstable.push(path);
                }
            }
            return Ok(());
        }
        if let Some(path) = vanished_path(&stderr) {
            if vanished.len() < MAX_VANISHED_FILES && !vanished.contains(&path) {
                warn(warnings, "unstable-files-skipped");
                if !unstable.contains(&path) {
                    unstable.push(path.clone());
                }
                vanished.push(path);
                std::thread::sleep(std::time::Duration::from_millis(
                    u64::from(attempt.min(5)) * 5,
                ));
                continue;
            }
        }
        return ensure_success(&output, "git add failed");
    }
    Err(GitError::command(
        "git add failed",
        "the working tree kept changing during the snapshot",
    ))
}

pub(super) fn write_tree(repo: &ResolvedGitDirectory, temp: &TempIndex) -> Result<String> {
    let output = run_indexed(repo, temp, os_args(["write-tree"]), None)?;
    ensure_success(&output, "git write-tree failed")?;
    Ok(stdout_text(&output))
}

/// Freezes the working tree (tracked files plus untracked, non-ignored ones)
/// into a tree object without touching the real index. With `verify`, the
/// snapshot is repeated until two consecutive passes agree or `MAX_PASSES` is
/// reached; `consistent` reports whether they did.
pub fn snapshot_tree(repo: &ResolvedGitDirectory, verify: bool) -> Result<Snapshot> {
    ensure_supported(repo)?;
    let temp = TempIndex::seeded(repo)?;
    snapshot_index(repo, verify, &temp, &[])
}

pub(in crate::modules::git) fn review_snapshot(repo: &ResolvedGitDirectory) -> Result<Snapshot> {
    ensure_supported(repo)?;
    let temp = TempIndex::seeded(repo)?;
    if !temp.path.try_exists()? && temp.path.with_file_name("index").try_exists()? {
        return Err(GitError::Unsupported(
            "Could not copy the index for review.",
        ));
    }
    // Check the same private index that add -A would otherwise flatten.
    let unmerged = run_indexed(repo, &temp, os_args(["ls-files", "--unmerged", "-z"]), None)?;
    ensure_success(&unmerged, "git ls-files failed")?;
    if unmerged.truncated || !unmerged.stdout.is_empty() {
        return Err(GitError::Unsupported(
            "The index has unresolved conflicts. Review them before taking a snapshot.",
        ));
    }
    snapshot_index(repo, false, &temp, &[])
}

pub(in crate::modules::git) fn snapshot_index(
    repo: &ResolvedGitDirectory,
    verify: bool,
    temp: &TempIndex,
    excluded: &[String],
) -> Result<Snapshot> {
    let mut warnings = Vec::new();
    let mut unstable = Vec::new();
    add_everything(repo, temp, &mut warnings, &mut unstable, excluded)?;
    let mut tree = write_tree(repo, temp)?;
    let mut passes = 1;
    let mut consistent = false;
    while verify && passes < MAX_PASSES {
        add_everything(repo, temp, &mut warnings, &mut unstable, excluded)?;
        let again = write_tree(repo, temp)?;
        passes += 1;
        if again == tree {
            consistent = true;
            break;
        }
        tree = again;
    }
    if verify && !consistent {
        warn(&mut warnings, "concurrent-writes");
    }
    Ok(Snapshot {
        tree,
        consistent,
        passes,
        warnings,
        unstable_paths: unstable,
    })
}

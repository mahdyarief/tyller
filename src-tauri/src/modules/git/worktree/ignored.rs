use super::*;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoveBlocker {
    Locked,
    Dirty,
    Unmerged,
    DirtyIndex,
    Edits,
    Conflicts,
    Untracked,
    Submodule,
    ChangedTip,
    Unpublished,
    StaleTrackingRef,
    LiveProcess,
    OpenTab,
    /// Ignored files that are not regenerable (`.env`, local databases...):
    /// git itself would delete them without a word.
    Ignored,
    /// A safety check could not finish (failed, timed out or was cut short), so
    /// nothing is known about what removal would lose. `inconclusive` names
    /// the checks.
    Inconclusive,
}

pub(super) const MAX_IGNORED_SAMPLE: usize = 20;
const IGNORED_LISTING_CAP_BYTES: usize = 256 * 1024;

/// Size limits of the checks `remove` runs; the defaults are the real ones and
/// the tests shrink them to force an inconclusive check.
#[derive(Debug, Clone, Copy)]
pub struct RemoveLimits {
    pub ignored_listing_bytes: usize,
}

impl Default for RemoveLimits {
    fn default() -> Self {
        Self {
            ignored_listing_bytes: IGNORED_LISTING_CAP_BYTES,
        }
    }
}

/// A check's answer can be trusted only if git finished it: exit 0, in time, and
/// not cut at the output cap.
pub(crate) fn probe_conclusive(output: &crate::modules::git::types::GitOutput) -> bool {
    output.exit_code == Some(0) && !output.timed_out && !output.truncated
}

/// Ignored entries a rebuild brings back (dependency and tool caches); losing
/// them costs time, not data.
pub(super) const REGENERABLE: &[&str] = &[
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".gradle",
    ".pnpm-store",
    ".turbo",
    ".next",
    ".nuxt",
    ".cache",
    ".parcel-cache",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    ".dart_tool",
];

/// Whether an ignored entry (a file, or a directory with a trailing `/`) is
/// regenerable: its last component, or any directory above it, is a cache or
/// dependency directory.
pub fn is_regenerable(entry: &str) -> bool {
    entry
        .trim_end_matches('/')
        .split('/')
        .any(|part| REGENERABLE.contains(&part))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct IgnoredSummary {
    /// A sample of the entries that are not regenerable.
    pub sample: Vec<String>,
    /// How many entries are not regenerable and differ from the main checkout.
    pub total: u32,
    pub regenerable: u32,
    /// Entries byte-identical to the main checkout's copy (typically files
    /// that `include` copied in and nobody touched): nothing is lost with them.
    pub identical: u32,
}

const COMPARE_MAX_FILES: usize = 200;
const COMPARE_MAX_BYTES: u64 = 16 * 1024 * 1024;

fn same_bytes(a: &Path, b: &Path, budget: &mut u64) -> bool {
    use std::io::Read;
    let (Ok(ma), Ok(mb)) = (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) else {
        return false;
    };
    if ma.file_type().is_symlink() || mb.file_type().is_symlink() {
        return ma.file_type().is_symlink()
            && mb.file_type().is_symlink()
            && std::fs::read_link(a).ok() == std::fs::read_link(b).ok();
    }
    if !ma.is_file() || !mb.is_file() || ma.len() != mb.len() || ma.len() > *budget {
        return false;
    }
    *budget -= ma.len();
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (mut ba, mut bb) = (vec![0u8; 16 * 1024], vec![0u8; 16 * 1024]);
    loop {
        let na = match fa.read(&mut ba) {
            Ok(n) => n,
            Err(_) => return false,
        };
        if na == 0 {
            return fb.read(&mut bb).is_ok_and(|n| n == 0);
        }
        if fb.read_exact(&mut bb[..na]).is_err() || ba[..na] != bb[..na] {
            return false;
        }
    }
}

fn same_tree(main: &Path, wt: &Path, files: &mut usize, budget: &mut u64) -> bool {
    let Ok(read) = std::fs::read_dir(wt) else {
        return false;
    };
    for entry in read.flatten() {
        let name = entry.file_name();
        let (theirs, ours) = (main.join(&name), wt.join(&name));
        let Ok(kind) = entry.file_type() else {
            return false;
        };
        if kind.is_dir() {
            if !theirs.is_dir() || !same_tree(&theirs, &ours, files, budget) {
                return false;
            }
        } else {
            *files += 1;
            if *files > COMPARE_MAX_FILES || !same_bytes(&theirs, &ours, budget) {
                return false;
            }
        }
    }
    true
}

/// Whether an ignored entry of the worktree (a file, or a directory with a
/// trailing `/`) exists in the main checkout with exactly the same bytes. A
/// comparison that outgrows its budget answers `false`: when in doubt the entry
/// counts as data.
pub fn identical_to_main(main_root: &Path, worktree_root: &Path, entry: &str) -> bool {
    let rel = entry.trim_end_matches('/');
    if rel.is_empty() || validate_include_pattern(rel).is_err() {
        return false;
    }
    let (main, worktree) = (main_root.join(rel), worktree_root.join(rel));
    let mut budget = COMPARE_MAX_BYTES;
    if entry.ends_with('/') {
        let mut files = 0;
        main.is_dir() && same_tree(&main, &worktree, &mut files, &mut budget)
    } else {
        same_bytes(&main, &worktree, &mut budget)
    }
}

/// Summarizes `git ls-files --others --ignored --exclude-standard --directory
/// -z` output; `identical` tells which entries match the main checkout.
pub fn summarize_ignored(listing: &[u8], identical: impl Fn(&str) -> bool) -> IgnoredSummary {
    let mut summary = IgnoredSummary::default();
    for raw in listing.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let entry = String::from_utf8_lossy(raw);
        if is_regenerable(&entry) {
            summary.regenerable += 1;
        } else if identical(&entry) {
            summary.identical += 1;
        } else {
            summary.total += 1;
            if summary.sample.len() < MAX_IGNORED_SAMPLE {
                summary.sample.push(entry.into_owned());
            }
        }
    }
    summary
}

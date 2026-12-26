use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
    Untracked,
}

impl FileStatus {
    pub(in crate::modules::git) fn allows_hunks(
        self,
        binary: bool,
        submodule: bool,
        symlink: bool,
    ) -> bool {
        self == Self::Modified && !binary && !submodule && !symlink
    }

    fn from_raw(letter: u8) -> Option<Self> {
        Some(match letter {
            b'A' => Self::Added,
            b'M' => Self::Modified,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            b'T' => Self::TypeChanged,
            b'U' => Self::Unmerged,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileSummary {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    pub submodule: bool,
    pub symlink: bool,
    /// Line counts were not computed (untracked file over its budget).
    pub approximate: bool,
}

const MODE_SUBMODULE: &str = "160000";
const MODE_SYMLINK: &str = "120000";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

struct RawRecord {
    status: FileStatus,
    path: String,
    old_path: Option<String>,
    submodule: bool,
    symlink: bool,
    stat_candidate: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Listing {
    Raw,
    Review,
    CompleteWorktree,
}

/// Parses `git diff --raw --numstat -z` output: the raw block (one
/// `:mode mode sha sha status` token followed by one path, or two for renames
/// and copies) comes first, then the numstat block (`added\tremoved\tpath`, or
/// `added\tremoved\t` followed by two path tokens for renames). Records are
/// matched by new path, so the order of the two blocks never matters.
pub fn parse_raw_numstat_z(input: &[u8]) -> Vec<DiffFileSummary> {
    parse_numstat(input, Listing::Raw).0
}

pub(in crate::modules::git) fn review_listing(
    input: &[u8],
    complete_worktree: bool,
) -> (Vec<DiffFileSummary>, bool) {
    let cut = !input.is_empty() && !input.ends_with(&[0]);
    let complete = input
        .iter()
        .rposition(|b| *b == 0)
        .map_or(&[][..], |end| &input[..end]);
    let listing = if complete_worktree && !cut {
        Listing::CompleteWorktree
    } else {
        Listing::Review
    };
    let (files, malformed) = parse_numstat(complete, listing);
    (files, cut || malformed)
}

fn parse_numstat(input: &[u8], listing: Listing) -> (Vec<DiffFileSummary>, bool) {
    let review = listing != Listing::Raw;
    let mut malformed = false;
    let mut tokens = input.split(|b| *b == 0).peekable();
    let mut records: Vec<RawRecord> = Vec::new();
    let mut conflicts = std::collections::HashSet::new();

    while let Some(token) = tokens.peek().copied() {
        if token.first() != Some(&b':') {
            break;
        }
        tokens.next();
        let header = String::from_utf8_lossy(token);
        let mut fields = header[1..].split(' ');
        let old_mode = fields.next().unwrap_or("");
        let new_mode = fields.next().unwrap_or("");
        let old_id = fields.next().unwrap_or("");
        let new_id = fields.next().unwrap_or("");
        let status_field = header.rsplit(' ').next().unwrap_or("");
        let letter = status_field.bytes().next().unwrap_or(b'?');
        let Some(status) = FileStatus::from_raw(letter) else {
            // An unknown status still consumes one path so the stream stays aligned.
            malformed = true;
            tokens.next();
            continue;
        };
        let two_paths = matches!(status, FileStatus::Renamed | FileStatus::Copied);
        let first = tokens.next().map(text).unwrap_or_default();
        let (old_path, path) = if two_paths {
            (Some(first), tokens.next().map(text).unwrap_or_default())
        } else {
            (None, first)
        };
        if review && (path.is_empty() || old_path.as_deref() == Some("")) {
            malformed = true;
            break;
        }
        let stat_candidate = listing == Listing::CompleteWorktree
            && status_field == "M"
            && old_mode == new_mode
            && matches!(old_mode, "100644" | "100755" | MODE_SYMLINK)
            && old_id.bytes().any(|b| b != b'0')
            && old_id.bytes().all(|b| b.is_ascii_hexdigit())
            && !new_id.is_empty()
            && new_id.bytes().all(|b| b == b'0');
        if review
            && matches!(
                status,
                FileStatus::Modified | FileStatus::Deleted | FileStatus::TypeChanged
            )
            && records
                .last()
                .is_some_and(|r| r.status == FileStatus::Unmerged && r.path == path)
        {
            // A stat-only M has no second numstat. Keep the U count unless
            // the working bytes actually produced their own count.
            if !stat_candidate {
                conflicts.insert(path);
            }
            continue;
        }
        records.push(RawRecord {
            status,
            path,
            old_path,
            submodule: old_mode == MODE_SUBMODULE || new_mode == MODE_SUBMODULE,
            symlink: old_mode == MODE_SYMLINK || new_mode == MODE_SYMLINK,
            stat_candidate,
        });
    }

    malformed |= !input.is_empty() && records.is_empty();
    let mut counts = std::collections::HashMap::new();
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let mut cols = token.splitn(3, |b| *b == b'\t');
        let added = cols.next().unwrap_or_default();
        let removed = cols.next().unwrap_or_default();
        let inline_path = cols.next().unwrap_or_default();
        let parse = |col: &[u8]| -> Option<u32> { std::str::from_utf8(col).ok()?.parse().ok() };
        let path = if inline_path.is_empty() {
            tokens.next();
            tokens.next().map(text).unwrap_or_default()
        } else {
            text(inline_path)
        };
        let pair = (parse(added), parse(removed));
        if review {
            if conflicts.remove(&path) {
                continue;
            }
            if path.is_empty()
                || (pair.0.is_none() || pair.1.is_none()) && (added != b"-" || removed != b"-")
            {
                malformed = true;
                continue;
            }
        }
        counts.insert(path, pair);
    }

    // With index refresh off, Git can emit a raw M before comparing the bytes.
    // Only a complete worktree listing can omit its matching numstat as clean.
    let files = records
        .into_iter()
        .filter_map(|record| {
            let known = if review {
                counts.remove(&record.path)
            } else {
                counts.get(&record.path).copied()
            };
            if record.stat_candidate && known.is_none() && !malformed {
                return None;
            }
            let (added, removed) = known.unwrap_or((Some(0), Some(0)));
            let binary = known.is_some_and(|(a, r)| a.is_none() && r.is_none());
            Some(DiffFileSummary {
                path: record.path,
                old_path: record.old_path,
                status: record.status,
                added: added.unwrap_or(0),
                removed: removed.unwrap_or(0),
                binary,
                submodule: record.submodule,
                symlink: record.symlink,
                approximate: known.is_none(),
            })
        })
        .collect();
    (files, malformed || !counts.is_empty())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffTotals {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
    pub binary: u32,
}

pub fn totals(files: &[DiffFileSummary]) -> DiffTotals {
    files.iter().fold(DiffTotals::default(), |mut acc, file| {
        acc.files += 1;
        acc.added += file.added;
        acc.removed += file.removed;
        acc.binary += u32::from(file.binary);
        acc
    })
}

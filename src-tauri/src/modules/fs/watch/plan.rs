//! Platform-neutral half of the file watcher: what is watched, which backend
//! events matter, and how a burst collapses into the paths the frontend gets.
//! Everything here is pure so the macOS FSEvents callback and the notify
//! callback share one tested filter.

use std::collections::hash_map::{DefaultHasher, Entry};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Directory-level FSEvents flags that matter here, mirrored so the filter
/// compiles and is tested on every host.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod flags {
    pub const MUST_SCAN_SUBDIRS: u32 = 0x0000_0001;
    pub const USER_DROPPED: u32 = 0x0000_0002;
    pub const KERNEL_DROPPED: u32 = 0x0000_0004;
    pub const HISTORY_DONE: u32 = 0x0000_0010;
    pub const ROOT_CHANGED: u32 = 0x0000_0020;
    pub const MOUNT: u32 = 0x0000_0040;
    pub const UNMOUNT: u32 = 0x0000_0080;
}

/// Exact byte spelling of every watched directory, trailing separator removed.
pub type DirSet = HashSet<Vec<u8>>;

/// Matched on the final path component. Never watched even when expanded: large
/// or generated trees where live updates cost more than they're worth.
pub const SKIP_DIRS: &[&str] = &[
    // VCS
    ".git",
    ".hg",
    ".svn",
    ".jj",
    // JS / web
    "node_modules",
    "bower_components",
    ".pnpm-store",
    ".yarn",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".astro",
    ".vite",
    ".turbo",
    ".parcel-cache",
    ".angular",
    ".vercel",
    ".netlify",
    ".output",
    ".cache",
    // Rust
    "target",
    // Python
    "__pycache__",
    ".venv",
    "venv",
    ".tox",
    ".nox",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".ipynb_checkpoints",
    ".eggs",
    // JVM / Gradle
    ".gradle",
    // .NET
    "obj",
    // Go / PHP
    "vendor",
    // Elixir
    "_build",
    "deps",
    // Dart / Flutter
    ".dart_tool",
    // Haskell
    "dist-newstyle",
    ".stack-work",
    // Swift / Zig
    ".build",
    "zig-cache",
    "zig-out",
    // CMake (CLion)
    "cmake-build-debug",
    "cmake-build-release",
    // IDE / coverage / infra
    ".idea",
    "coverage",
    ".nyc_output",
    ".terraform",
];

/// Heavy directories that, when they sit directly under a watched root and
/// hold nothing we watch, are excluded from the FSEvents stream so the daemon
/// never even delivers their events. FSEvents allows eight exclusions.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const EXCLUDE_UNDER_ROOT: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    "dist",
    "build",
    ".next",
    ".venv",
    "__pycache__",
];
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MAX_EXCLUSIONS: usize = 8;

pub fn is_skipped(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| SKIP_DIRS.contains(&n))
}

fn is_within(path: &str, ancestor: &str) -> bool {
    path == ancestor
        || path
            .strip_prefix(ancestor)
            .is_some_and(|rest| ancestor.ends_with('/') || rest.starts_with('/'))
}

/// Size, modification time and identity of a watched file. Directory events
/// say only that something in a directory changed; this is how an editor tab
/// learns that its own file did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    inode: u64,
}

impl FileStamp {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self::from_metadata(&meta))
    }

    fn from_metadata(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            meta.ino()
        };
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ListingStamp {
    directory: FileStamp,
    change_time: Option<(i64, i64)>,
    ignores: [Option<FileStamp>; 2],
}

impl ListingStamp {
    pub fn of(dir: &Path) -> Option<Self> {
        let meta = std::fs::metadata(dir).ok()?;
        if !meta.is_dir() {
            return None;
        }
        let directory = FileStamp::from_metadata(&meta);
        #[cfg(unix)]
        let change_time = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.ctime(), meta.ctime_nsec()))
        };
        #[cfg(not(unix))]
        let change_time = None;
        let mut ignores = [None; 2];
        for (slot, name) in ignores.iter_mut().zip([".gitignore", ".ignore"]) {
            *slot = match std::fs::metadata(dir.join(name)) {
                Ok(meta) => {
                    meta.modified().ok()?;
                    Some(FileStamp::from_metadata(&meta))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => return None,
            };
        }
        Some(Self {
            directory,
            change_time,
            ignores,
        })
    }
    pub fn ignores_changed(&self, previous: &Self) -> bool {
        self.ignores != previous.ignores
    }

    pub fn can_skip(&self, previous: &Self, content_only: bool) -> bool {
        if self.ignores_changed(previous) {
            return false;
        }
        if content_only {
            return true;
        }
        // Restored mtimes, coarse clocks and missing change indicators cannot
        // safely rule out a name change from a directory-level event.
        // Only FSEvents needs metadata inference. Portable backends provide
        // explicit content/name kinds; do not infer names from their clocks.
        cfg!(target_os = "macos")
            && self == previous
            && self.change_time.is_some()
            && self
                .directory
                .modified
                .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                .is_some_and(|time| time.subsec_nanos() != 0)
    }
}

pub struct ListingSnapshot {
    pub signature: Option<u64>,
    pub stamp: Option<ListingStamp>,
}

impl ListingSnapshot {
    pub fn read(dir: &Path, scan: &dyn Fn(&Path) -> Option<u64>) -> Self {
        let before = ListingStamp::of(dir);
        let signature = scan(dir);
        let after = ListingStamp::of(dir);
        Self {
            signature,
            stamp: if before == after { after } else { None },
        }
    }
}

/// Most entries a directory may have for its listing to be fingerprinted: a larger one is
/// always reported (the walk would cost more than the reload it saves).
const MAX_FINGERPRINTED_ENTRIES: usize = 50_000;

/// Ignore files change what the explorer shows for *other* entries (dimming), so a rewrite of
/// one counts as a listing change although no name moved.
fn is_ignore_file(name: &str) -> bool {
    matches!(name, ".gitignore" | ".ignore")
}

/// Order-independent fingerprint of what the explorer renders for a directory: the entry
/// names and their kinds. Entries are mixed with a commutative sum, so no sort and no
/// allocation per entry.
#[derive(Default)]
pub struct ListingHasher {
    sum: u64,
    count: u64,
}

impl ListingHasher {
    /// `extra` carries anything else that must count as a change of this entry (an ignore
    /// file's stamp).
    pub fn add(&mut self, name: &str, kind: u8, extra: u64) {
        let mut hasher = DefaultHasher::new();
        name.hash(&mut hasher);
        kind.hash(&mut hasher);
        extra.hash(&mut hasher);
        self.sum = self.sum.wrapping_add(hasher.finish());
        self.count += 1;
    }

    pub fn finish(self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.sum.hash(&mut hasher);
        self.count.hash(&mut hasher);
        hasher.finish()
    }
}

/// The fingerprint of `dir`'s listing, or `None` when it cannot be read (gone, denied) or is
/// too large to fingerprint: callers then report the directory, as they always did.
pub fn listing_signature(dir: &Path) -> Option<u64> {
    let mut hasher = ListingHasher::default();
    for (seen, entry) in std::fs::read_dir(dir).ok()?.enumerate() {
        if seen >= MAX_FINGERPRINTED_ENTRIES {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let kind = match entry.file_type() {
            Ok(kind) if kind.is_dir() => 1,
            Ok(kind) if kind.is_symlink() => 2,
            Ok(_) => 0,
            Err(_) => 3,
        };
        let extra = if is_ignore_file(&name) {
            match FileStamp::of(&entry.path()) {
                Some(stamp) => {
                    let mut hasher = DefaultHasher::new();
                    stamp.len.hash(&mut hasher);
                    stamp.modified.hash(&mut hasher);
                    hasher.finish()
                }
                None => 1,
            }
        } else {
            0
        };
        hasher.add(&name, kind, extra);
    }
    Some(hasher.finish())
}

mod subscriptions;
pub use subscriptions::*;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ListingChange {
    pub content_only: bool,
    pub forced: bool,
}

/// What a backend reported for one batch, already reduced to watched
/// directories.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Batch {
    /// Watched directories where something changed.
    pub dirs: Vec<String>,
    pub listing: ListingChange,
    /// Subtrees that must be treated as entirely changed (dropped events,
    /// moved roots): every watched directory at or below each is reported.
    pub subtrees: Vec<String>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.subtrees.is_empty()
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn trim_separator(path: &[u8]) -> &[u8] {
    match path {
        [rest @ .., b'/'] if !rest.is_empty() => rest,
        _ => path,
    }
}

/// Most event ids a rebuilt stream replays. Ids count every change on the
/// volume, so a stream over a quiet tree can sit on an id from hours ago; the
/// window that could have lost a change is the last delivery interval (a
/// fraction of a second), far inside this, while an unbounded replay would
/// make the system walk its whole history for any root added since.
const MAX_REPLAY_IDS: u64 = 100_000;

/// The event id a new FSEvents stream starts after. `previous` is the last id
/// the stream it replaces delivered, if there was one, and `current` is the
/// system's newest id. A usable previous id is resumed from, within
/// `MAX_REPLAY_IDS` of `current`, so no change is missed during the swap;
/// anything else starts at `current`: no predecessor, an id of zero (which
/// would replay all history), or one the system has not reached (a "since now"
/// sentinel, or ids that restarted).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn resume_after(previous: Option<u64>, current: u64) -> u64 {
    match previous {
        Some(id) if id != 0 && id <= current => id.max(current.saturating_sub(MAX_REPLAY_IDS)),
        _ => current,
    }
}

/// Reduces one FSEvents callback to watched directories. `on_path` sees every
/// distinct consecutive path (watched or not) without allocation, which is how
/// the file-list cache learns about changes under non-watched directories.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn reduce_directory_events<'a>(
    events: impl Iterator<Item = (&'a [u8], u32)>,
    dirs: &DirSet,
    on_path: &mut dyn FnMut(&[u8]),
) -> Batch {
    let mut batch = Batch::default();
    let mut previous: &[u8] = &[];
    let mut hits: Vec<&[u8]> = Vec::new();
    for (raw, event_flags) in events {
        if event_flags & flags::HISTORY_DONE != 0 {
            continue;
        }
        let path = trim_separator(raw);
        let subtree = event_flags
            & (flags::MUST_SCAN_SUBDIRS
                | flags::USER_DROPPED
                | flags::KERNEL_DROPPED
                | flags::ROOT_CHANGED
                | flags::MOUNT
                | flags::UNMOUNT)
            != 0;
        if !subtree && path == previous {
            continue;
        }
        previous = path;
        on_path(path);
        if subtree {
            if let Ok(text) = std::str::from_utf8(path) {
                batch.subtrees.push(text.to_owned());
            }
            continue;
        }
        if dirs.contains(path) && !hits.contains(&path) {
            hits.push(path);
        }
    }
    batch.dirs = hits
        .into_iter()
        .filter_map(|bytes| std::str::from_utf8(bytes).ok().map(str::to_owned))
        .collect();
    batch
}

/// Entry-level events (inotify, ReadDirectoryChangesW) map to the watched
/// directory that owns the entry.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn owning_dir(entry: &str, dirs: &DirSet) -> Option<String> {
    let entry = entry.trim_end_matches('/');
    if dirs.contains(entry.as_bytes()) {
        return Some(entry.to_owned());
    }
    let parent = &entry[..entry.rfind('/')?];
    let parent = if parent.is_empty() { "/" } else { parent };
    dirs.contains(parent.as_bytes()).then(|| parent.to_owned())
}

/// A burst, merged until the debounce window closes.
#[derive(Default)]
pub struct Pending {
    dirs: HashMap<String, ListingChange>,
    subtrees: Vec<String>,
}

impl Pending {
    pub fn merge(&mut self, batch: Batch) {
        for dir in batch.dirs {
            self.dirs
                .entry(dir)
                .and_modify(|change| {
                    change.content_only &= batch.listing.content_only;
                    change.forced |= batch.listing.forced;
                })
                .or_insert(batch.listing);
        }
        for subtree in batch.subtrees {
            if !self.subtrees.contains(&subtree) {
                self.subtrees.push(subtree);
            }
        }
    }

    pub fn listing_change(&self, dir: &str) -> ListingChange {
        if self.subtrees.iter().any(|root| is_within(dir, root)) {
            return ListingChange {
                forced: true,
                content_only: false,
            };
        }
        self.dirs.get(dir).copied().unwrap_or_default()
    }

    /// The watched directories to report, sorted for stable payloads.
    pub fn resolve<'a>(&self, watched: impl Iterator<Item = &'a str>) -> Vec<String> {
        let mut out: HashSet<String> = self.dirs.keys().cloned().collect();
        if !self.subtrees.is_empty() {
            for dir in watched {
                if self.subtrees.iter().any(|root| is_within(dir, root)) {
                    out.insert(dir.to_owned());
                }
            }
        }
        let mut sorted: Vec<String> = out.into_iter().collect();
        sorted.sort_unstable();
        sorted
    }
}

#[cfg(test)]
#[path = "tests/plan.rs"]
mod tests;

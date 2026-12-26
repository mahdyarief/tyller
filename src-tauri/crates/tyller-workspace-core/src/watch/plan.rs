//! Platform-neutral half of the file watcher: what is watched, which backend
//! events matter, and how a burst collapses into the paths the frontend gets.
//! Everything here is pure so the macOS FSEvents callback and the notify
//! callback share one tested filter.

mod events;
mod set;

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::time::SystemTime;

#[cfg(test)]
use events::MAX_REPLAY_IDS;
pub use events::{owning_dir, reduce_directory_events, resume_after};
pub use set::WatchSet;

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

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn covering_roots<'a>(dirs: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut sorted: Vec<&str> = dirs.collect();
    sorted.sort_unstable_by_key(|dir| (dir.len(), *dir));
    let mut roots: Vec<String> = Vec::new();
    for dir in sorted {
        if !roots.iter().any(|root| is_within(dir, root)) {
            roots.push(dir.to_owned());
        }
    }
    roots.sort_unstable();
    roots
}

/// Stream exclusions: well-known heavy directories directly under a root that
/// exist and contain nothing we watch. Order is stable so an unchanged watch
/// set never restarts the stream.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn exclusion_paths(
    roots: &[String],
    set: &WatchSet,
    is_dir: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut out = Vec::new();
    'roots: for root in roots {
        for name in EXCLUDE_UNDER_ROOT {
            if out.len() >= MAX_EXCLUSIONS {
                break 'roots;
            }
            let candidate = if root.ends_with('/') {
                format!("{root}{name}")
            } else {
                format!("{root}/{name}")
            };
            if set.watches_within(&candidate) || !is_dir(&candidate) {
                continue;
            }
            out.push(candidate);
        }
    }
    out
}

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
mod tests;

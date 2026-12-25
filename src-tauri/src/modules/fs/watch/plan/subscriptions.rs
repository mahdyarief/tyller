use super::*;

struct FileWatch {
    refs: usize,
    stamp: Option<FileStamp>,
}

struct DirWatch {
    refs: usize,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    path: PathBuf,
    /// Fingerprint of the listing the frontend was last told about (or could have read when the
    /// directory was registered); `None` until known.
    listing: Option<u64>,
    listing_stamp: Option<ListingStamp>,
}

/// Refcounted directories (explorer expansion and open editors can ask for the
/// same one) and the files whose own changes are reported.
#[derive(Default)]
pub struct WatchSet {
    dirs: HashMap<String, DirWatch>,
    files: HashMap<String, HashMap<String, FileWatch>>,
}

impl WatchSet {
    /// True when the directory was not watched before.
    pub fn add_dir(&mut self, key: String, path: PathBuf) -> bool {
        match self.dirs.get_mut(&key) {
            Some(watch) => {
                watch.refs += 1;
                false
            }
            None => {
                self.dirs.insert(
                    key,
                    DirWatch {
                        refs: 1,
                        path,
                        listing: None,
                        listing_stamp: None,
                    },
                );
                true
            }
        }
    }

    /// True when the last reference was released.
    pub fn remove_dir(&mut self, key: &str) -> bool {
        match self.dirs.get_mut(key) {
            Some(watch) if watch.refs > 1 => {
                watch.refs -= 1;
                false
            }
            Some(_) => {
                self.dirs.remove(key);
                true
            }
            None => false,
        }
    }

    /// Remembers the listing a newly watched directory had when it was registered, taken before
    /// the OS watch starts so that any later change differs from it.
    pub fn record_listing(&mut self, key: &str, signature: Option<u64>) {
        if let Some(watch) = self.dirs.get_mut(key) {
            watch.listing = signature;
        }
    }

    pub fn listing_stamp(&self, key: &str) -> Option<ListingStamp> {
        self.dirs.get(key).and_then(|watch| watch.listing_stamp)
    }

    pub fn record_listing_stamp(&mut self, key: &str, stamp: Option<ListingStamp>) {
        if let Some(watch) = self.dirs.get_mut(key) {
            watch.listing_stamp = stamp;
        }
    }

    /// Where a watched directory lives on disk.
    pub fn dir_path(&self, key: &str) -> Option<PathBuf> {
        self.dirs.get(key).map(|watch| watch.path.clone())
    }

    /// Whether the frontend must be told about `key`: its listing (names and kinds) moved since
    /// the last report. An in-place edit of a file changes the directory's timestamp but not
    /// its listing, and the explorer renders nothing else, so reporting it would only cost an
    /// IPC round trip, a reload and the garbage both leave in the web process. A directory
    /// that cannot be fingerprinted is always reported. The new fingerprint is remembered.
    pub fn listing_changed(&mut self, key: &str, current: Option<u64>) -> bool {
        let Some(watch) = self.dirs.get_mut(key) else {
            return false;
        };
        let previous = std::mem::replace(&mut watch.listing, current);
        match (previous, current) {
            (Some(before), Some(now)) => before != now,
            _ => true,
        }
    }

    /// True when this file did not already have a baseline.
    pub fn add_file(&mut self, dir: String, file: String, stamp: Option<FileStamp>) -> bool {
        match self.files.entry(dir).or_default().entry(file) {
            Entry::Occupied(mut entry) => {
                entry.get_mut().refs += 1;
                false
            }
            Entry::Vacant(entry) => {
                entry.insert(FileWatch { refs: 1, stamp });
                true
            }
        }
    }

    pub fn remove_file(&mut self, dir: &str, file: &str) {
        let Some(in_dir) = self.files.get_mut(dir) else {
            return;
        };
        if let Some(watch) = in_dir.get_mut(file) {
            if watch.refs > 1 {
                watch.refs -= 1;
                return;
            }
            in_dir.remove(file);
        }
        if in_dir.is_empty() {
            self.files.remove(dir);
        }
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn dir_paths(&self) -> impl Iterator<Item = &Path> {
        self.dirs.values().map(|watch| watch.path.as_path())
    }

    pub fn dir_keys(&self) -> impl Iterator<Item = &str> {
        self.dirs.keys().map(String::as_str)
    }

    #[cfg(test)]
    pub fn contains_dir(&self, key: &str) -> bool {
        self.dirs.contains_key(key)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.files.is_empty()
    }

    pub fn snapshot(&self) -> DirSet {
        self.dirs.keys().map(|k| k.as_bytes().to_vec()).collect()
    }

    /// Re-stamps the watched files of `dir` and returns those that changed.
    pub fn changed_files_in(
        &mut self,
        dir: &str,
        stamp_of: &dyn Fn(&str) -> Option<FileStamp>,
    ) -> Vec<String> {
        let Some(in_dir) = self.files.get_mut(dir) else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        for (file, watch) in in_dir.iter_mut() {
            let now = stamp_of(file);
            if now != watch.stamp {
                watch.stamp = now;
                changed.push(file.clone());
            }
        }
        changed
    }

    /// The fewest directories that cover everything watched. FSEvents streams
    /// are recursive, so one stream path per top-level directory is enough.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn covering_roots(&self) -> Vec<String> {
        covering_roots(self.dirs.keys().map(String::as_str))
    }

    /// Whether any watched directory or file lives at or below `path`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn watches_within(&self, path: &str) -> bool {
        self.dirs.keys().any(|dir| is_within(dir, path))
            || self.files.keys().any(|dir| is_within(dir, path))
    }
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

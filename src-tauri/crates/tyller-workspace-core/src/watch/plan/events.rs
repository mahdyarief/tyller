//! Reduces backend events to watched directories.

use super::{flags, Batch, DirSet};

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
pub(super) const MAX_REPLAY_IDS: u64 = 100_000;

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

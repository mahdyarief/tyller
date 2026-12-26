use std::path::PathBuf;

use crate::modules::fs;

#[derive(Default)]
pub(super) struct LaunchInbox {
    pub(super) pending: LaunchTarget,
    pub(super) owner: LaunchOwner,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum LaunchOwner {
    #[default]
    Pending,
    Legacy,
    Native,
}

impl LaunchInbox {
    #[cfg(target_os = "macos")]
    pub(super) fn opened(&mut self, target: &LaunchTarget) {
        self.pending.dir.clone_from(&target.dir);
        if self.owner == LaunchOwner::Legacy {
            self.pending.files.clone_from(&target.files);
        } else {
            self.pending.files.extend_from_slice(&target.files);
        }
    }
}
pub(super) enum LaunchEntry {
    Dir(PathBuf),
    File(PathBuf),
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct LaunchTarget {
    pub(super) dir: Option<String>,
    pub(super) files: Vec<String>,
}

/// First dir arg (else the first file's parent) becomes the workspace; every
/// file arg is opened. Kept free of fs/env access so it stays unit-testable.
pub(super) fn resolve_launch_target(entries: Vec<LaunchEntry>) -> LaunchTarget {
    let mut dir = None;
    let mut files = Vec::new();
    for entry in entries {
        let (LaunchEntry::Dir(path) | LaunchEntry::File(path)) = &entry;
        if path.to_str().is_none() {
            continue;
        }
        match entry {
            LaunchEntry::Dir(path) => {
                if dir.is_none() {
                    dir = Some(fs::to_canon(&path));
                }
            }
            LaunchEntry::File(path) => {
                if dir.is_none() {
                    dir = path.parent().map(fs::to_canon);
                }
                files.push(fs::to_canon(&path));
            }
        }
    }
    LaunchTarget { dir, files }
}

pub(super) fn parse_launch_target() -> LaunchTarget {
    resolve_launch_target(launch_entries(std::env::args_os().skip(1)))
}

pub(super) fn launch_entries(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<LaunchEntry> {
    args.filter(|arg| !arg.as_encoded_bytes().starts_with(b"-"))
        .filter_map(|arg| std::fs::canonicalize(arg).ok())
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            Some(if meta.is_dir() {
                LaunchEntry::Dir(path)
            } else {
                LaunchEntry::File(path)
            })
        })
        .collect()
}

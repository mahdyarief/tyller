use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: String,
    pub git_dir: String,
    pub common_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirKind {
    GitDir,
    CommonDir,
    Refs,
    Worktree,
}

fn within(path: &str, ancestor: &str) -> bool {
    path == ancestor
        || path
            .strip_prefix(ancestor)
            .is_some_and(|rest| ancestor.ends_with('/') || rest.starts_with('/'))
}

/// What a touched directory means for this repository, or `None` when it is
/// inside git's own bookkeeping (objects, logs, hooks...) and irrelevant.
pub fn classify(layout: &Layout, dir: &str) -> Option<DirKind> {
    if dir == layout.git_dir {
        return Some(DirKind::GitDir);
    }
    if dir == layout.common_dir {
        return Some(DirKind::CommonDir);
    }
    if within(dir, &format!("{}/refs", layout.common_dir)) {
        return Some(DirKind::Refs);
    }
    if within(dir, &layout.git_dir) || within(dir, &layout.common_dir) {
        return None;
    }
    within(dir, &layout.root).then_some(DirKind::Worktree)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Kinds {
    pub head: bool,
    pub index: bool,
    pub refs: bool,
    pub worktree: bool,
}

impl Kinds {
    pub fn is_empty(&self) -> bool {
        !(self.head || self.index || self.refs || self.worktree)
    }

    pub fn names(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (on, name) in [
            (self.head, "head"),
            (self.index, "index"),
            (self.refs, "refs"),
            (self.worktree, "worktree"),
        ] {
            if on {
                out.push(name);
            }
        }
        out
    }
}

pub(in crate::modules::git) type Stamp = Option<(u64, i128, u64)>;

pub(in crate::modules::git) fn stamp_of(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let inode = 0;
    Some((meta.len(), modified, inode))
}

/// What HEAD points at: the text of the HEAD file and, for a branch, the
/// commit its ref holds. A commit moves the branch ref but never rewrites HEAD
/// itself, so the file's stamp alone would miss it.
type HeadState = Option<(String, Option<String>)>;

fn packed_ref(common_dir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(common_dir.join("packed-refs")).ok()?;
    text.lines().find_map(|line| {
        let (sha, refname) = line.split_once(' ')?;
        (refname == name).then(|| sha.to_string())
    })
}

fn head_state(layout: &Layout) -> HeadState {
    let content = std::fs::read_to_string(Path::new(&layout.git_dir).join("HEAD")).ok()?;
    let content = content.trim().to_string();
    let resolved = content.strip_prefix("ref: ").and_then(|name| {
        let common = Path::new(&layout.common_dir);
        match std::fs::read_to_string(common.join(name)) {
            Ok(sha) => Some(sha.trim().to_string()),
            Err(_) => packed_ref(common, name),
        }
    });
    Some((content, resolved))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stamps {
    head: HeadState,
    index: Stamp,
    packed_refs: Stamp,
}

impl Stamps {
    pub(super) fn read(layout: &Layout) -> Self {
        Self {
            head: head_state(layout),
            index: stamp_of(&Path::new(&layout.git_dir).join("index")),
            packed_refs: stamp_of(&Path::new(&layout.common_dir).join("packed-refs")),
        }
    }

    /// The git-file kinds that moved since `previous`.
    pub(super) fn diff(&self, previous: &Stamps) -> Kinds {
        Kinds {
            head: self.head != previous.head,
            index: self.index != previous.index,
            refs: self.packed_refs != previous.packed_refs,
            worktree: false,
        }
    }
}

pub(super) fn walker(root: &Path) -> ignore::WalkBuilder {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

/// Non-ignored directories under (and including) `root`, shallow ones first so
/// a budget cut drops the deepest. The bool reports a cut.
pub fn collect_worktree_dirs(root: &Path, budget: usize) -> (Vec<PathBuf>, bool) {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut truncated = false;
    for limit in [Some(SHALLOW_DEPTH), None] {
        let mut builder = walker(root);
        builder.max_depth(limit);
        for entry in builder.build().flatten() {
            if !entry.file_type().is_some_and(|t| t.is_dir()) {
                continue;
            }
            let path = entry.into_path();
            if seen.contains(&path) {
                continue;
            }
            if found.len() >= budget {
                truncated = true;
                break;
            }
            seen.insert(path.clone());
            found.push(path);
        }
        if truncated {
            break;
        }
    }
    (found, truncated)
}

/// `refs` and every directory below it (branch namespaces like `feature/`).
pub fn collect_ref_dirs(common: &Path, budget: usize) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stack = vec![common.join("refs")];
    while let Some(dir) = stack.pop() {
        if out.len() >= budget {
            break;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(entry.path());
            }
        }
        out.push(dir);
    }
    out
}

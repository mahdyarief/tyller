use std::collections::HashSet;
use std::path::Path;
use std::time::UNIX_EPOCH;

use ignore::WalkBuilder;
use serde::Serialize;
use tyller_state::explorer::natural_cmp;
pub use tyller_state::explorer::EntryKind;

use super::blocking;
use crate::modules::workspace::{backend_for, resolve_path, WorkspaceEnv};

#[derive(Serialize, specta::Type)]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Milliseconds since UNIX epoch; 0 if unavailable.
    pub mtime: u64,
    pub gitignored: bool,
}

// Whether `dir` is inside a git repo. Walks up only; never descends into
// siblings, so it does not touch protected macOS folders (Desktop, ...).
fn in_git_repo(dir: &Path) -> bool {
    let mut cur = dir;
    loop {
        if cur.join(".git").exists() {
            return true;
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => return false,
        }
    }
}

// Immediate children of `dir` that git does not ignore. Outside a repo every
// name is returned, so nothing is dimmed.
fn git_non_ignored_names(dir: &Path, show_hidden: bool) -> HashSet<String> {
    WalkBuilder::new(dir)
        .hidden(!show_hidden)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(false)
        .parents(true)
        .max_depth(Some(1))
        .follow_links(false)
        .build()
        .flatten()
        .filter_map(|d| d.file_name().to_str().map(str::to_string))
        .collect()
}

/// Lists immediate children of `path`. Dirs first, then files, each sorted
/// with `natural_cmp` (numeric-aware, case-insensitive). Dot-prefixed entries
/// (files and dirs) are hidden unless `show_hidden` is set. `git_decorations`
/// opts into the per-entry `gitignored` flag; off by default so non-explorer
/// callers pay nothing.
#[tauri::command]
#[specta::specta]
pub async fn fs_read_dir(
    path: String,
    show_hidden: bool,
    git_decorations: Option<bool>,
    workspace: Option<WorkspaceEnv>,
) -> Result<Vec<DirEntry>, String> {
    blocking(move || read_dir_entries(path, show_hidden, git_decorations, workspace)).await
}

pub fn read_dir_entries(
    path: String,
    show_hidden: bool,
    git_decorations: Option<bool>,
    workspace: Option<WorkspaceEnv>,
) -> Result<Vec<DirEntry>, String> {
    let workspace = WorkspaceEnv::from_option(workspace);
    if workspace.is_ssh() {
        return read_dir_remote(
            &workspace,
            &path,
            show_hidden,
            git_decorations.unwrap_or(false),
        );
    }
    let root = resolve_path(&path, &workspace);
    let mut entries = read_dir_unsorted(&root, show_hidden, git_decorations.unwrap_or(false))?;
    entries.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    Ok(entries)
}

fn read_dir_remote(
    workspace: &WorkspaceEnv,
    path: &str,
    show_hidden: bool,
    git_decorations: bool,
) -> Result<Vec<DirEntry>, String> {
    let ws = backend_for(workspace);
    let entries = ws.read_dir(path).map_err(|e| e.to_string())?;
    let want_git = git_decorations
        && ws
            .metadata(&format!("{}/.git", path.trim_end_matches('/')))
            .is_ok();
    let mut out: Vec<DirEntry> = Vec::new();
    for e in entries {
        if e.name.starts_with('.') && !show_hidden {
            continue;
        }
        let full = tyller_workspace_core::paths::join(path, &e.name);
        let meta = ws.symlink_metadata(&full).ok();
        let (kind, size, mtime) = match (e.kind, &meta) {
            (tyller_workspace_core::workspace::EntryKind::Symlink, _) => (
                EntryKind::Symlink,
                meta.as_ref().map(|m| m.len).unwrap_or(0),
                meta.as_ref().map(|m| m.mtime_ms).unwrap_or(0),
            ),
            (tyller_workspace_core::workspace::EntryKind::Dir, _) => (
                EntryKind::Dir,
                0,
                meta.as_ref().map(|m| m.mtime_ms).unwrap_or(0),
            ),
            _ => (
                EntryKind::File,
                meta.as_ref().map(|m| m.len).unwrap_or(0),
                meta.as_ref().map(|m| m.mtime_ms).unwrap_or(0),
            ),
        };
        out.push(DirEntry {
            name: e.name,
            kind,
            size,
            mtime,
            gitignored: false,
        });
    }
    if want_git {
        // One `git check-ignore -z` on the server; outside a repo it yields none.
        let ignored = remote_ignored_names(&*ws, path, out.iter().map(|e| e.name.as_str()));
        for e in &mut out {
            e.gitignored = ignored.contains(&e.name);
        }
    }
    out.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    Ok(out)
}

fn remote_ignored_names<'a>(
    ws: &dyn tyller_workspace_core::workspace::Workspace,
    dir: &str,
    names: impl Iterator<Item = &'a str>,
) -> HashSet<String> {
    use tyller_workspace_core::exec::{capture::Limits, ExecSpec};
    let mut stdin = Vec::new();
    for name in names.filter(|n| *n != ".git") {
        stdin.extend_from_slice(name.as_bytes());
        stdin.push(0);
    }
    if stdin.is_empty() {
        return HashSet::new();
    }
    let spec = ExecSpec {
        program: "git".into(),
        args: ["check-ignore", "-z", "--stdin"].map(Into::into).to_vec(),
        cwd: Some(dir.to_string()),
        env: vec![
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
        ],
        env_remove: ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"]
            .map(Into::into)
            .to_vec(),
        stdin: Some(stdin),
        timeout: std::time::Duration::from_secs(10),
        limits: Limits {
            stdout: 1024 * 1024,
            stderr: 64 * 1024,
            stop_on_stdout_cap: true,
        },
    };
    match ws.exec(spec) {
        Ok(out) if out.exit_code == Some(0) => out
            .stdout
            .split(|b| *b == 0)
            .filter(|n| !n.is_empty())
            .filter_map(|n| std::str::from_utf8(n).ok())
            .map(|n| n.trim_end_matches('/').to_string())
            .collect(),
        _ => HashSet::new(),
    }
}

/// Read an already resolved directory when the caller owns presentation order.
pub(crate) fn read_dir_unsorted(
    root: &Path,
    show_hidden: bool,
    git_decorations: bool,
) -> Result<Vec<DirEntry>, String> {
    let read = std::fs::read_dir(root).map_err(|e| {
        log::debug!("fs_read_dir({}) failed: {e}", root.display());
        e.to_string()
    })?;

    // Gate on a real repo: outside one the walk is pointless and would probe
    // each child for a nested `.git`, which trips macOS folder-access prompts.
    let git_decorations = git_decorations && in_git_repo(root);
    let git_visible = if git_decorations {
        git_non_ignored_names(root, show_hidden)
    } else {
        HashSet::new()
    };

    let entries = read
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if name.starts_with('.') && !show_hidden {
                return None;
            }

            // `metadata()` follows symlinks → it returns the target's stat in
            // one syscall (file_type + size + mtime all derived from it). We
            // fall back to `symlink_metadata` for broken symlinks so we don't
            // silently drop them from the listing.
            let (meta, was_symlink) = match std::fs::metadata(entry.path()) {
                Ok(m) => (Some(m), false),
                Err(_) => (entry.metadata().ok(), true),
            };
            let meta = meta?;

            let kind = if was_symlink {
                EntryKind::Symlink
            } else if meta.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::File
            };

            let size = meta.len();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);

            let gitignored = git_decorations && !git_visible.contains(&name);
            Some(DirEntry {
                name,
                kind,
                size,
                mtime,
                gitignored,
            })
        })
        .collect();

    Ok(entries)
}

/// Lists immediate subdirectories of `path`. Kept for the CwdBreadcrumb.
///
/// Symlinks to directories are included (matches shell `cd` semantics).
/// Hidden entries are filtered by dot-prefix only.
#[tauri::command]
#[specta::specta]
pub async fn list_subdirs(
    path: String,
    show_hidden: bool,
    workspace: Option<WorkspaceEnv>,
) -> Result<Vec<String>, String> {
    blocking(move || subdirs(path, show_hidden, workspace)).await
}

pub fn subdirs(
    path: String,
    show_hidden: bool,
    workspace: Option<WorkspaceEnv>,
) -> Result<Vec<String>, String> {
    let workspace = WorkspaceEnv::from_option(workspace);
    if workspace.is_ssh() {
        let ws = backend_for(&workspace);
        let mut dirs: Vec<String> = ws
            .read_dir(&path)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|e| {
                let is_dir = match e.kind {
                    tyller_workspace_core::workspace::EntryKind::Dir => true,
                    tyller_workspace_core::workspace::EntryKind::Symlink => ws
                        .metadata(&tyller_workspace_core::paths::join(&path, &e.name))
                        .map(|m| m.kind == tyller_workspace_core::workspace::EntryKind::Dir)
                        .unwrap_or(false),
                    _ => false,
                };
                (is_dir && (show_hidden || !e.name.starts_with('.'))).then_some(e.name)
            })
            .collect();
        dirs.sort_by(|a, b| natural_cmp(a, b));
        return Ok(dirs);
    }
    let root = resolve_path(&path, &workspace);
    let read = std::fs::read_dir(&root).map_err(|e| {
        log::debug!("list_subdirs({}) read_dir failed: {e}", root.display());
        e.to_string()
    })?;

    let mut dirs: Vec<String> = read
        .filter_map(Result::ok)
        .filter(|entry| match entry.file_type() {
            Ok(t) if t.is_dir() => true,
            Ok(t) if t.is_symlink() => std::fs::metadata(entry.path())
                .map(|m| m.is_dir())
                .unwrap_or(false),
            _ => false,
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| show_hidden || !name.starts_with('.'))
        .collect();

    dirs.sort_by(|a, b| natural_cmp(a, b));
    Ok(dirs)
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;
    use std::cmp::Ordering;

    fn sorted(mut v: Vec<&str>) -> Vec<&str> {
        v.sort_by(|a, b| natural_cmp(a, b));
        v
    }

    #[test]
    fn numbers_sort_as_values_not_lexically() {
        assert_eq!(
            sorted(vec!["17", "170", "18", "3", "20", "171", "9"]),
            vec!["3", "9", "17", "18", "20", "170", "171"],
        );
    }

    #[test]
    fn numbers_embedded_in_names() {
        assert_eq!(
            sorted(vec!["10-x-plan.md", "2-x-plan.md", "1-x-plan.md"]),
            vec!["1-x-plan.md", "2-x-plan.md", "10-x-plan.md"],
        );
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(natural_cmp("Apple", "apple"), Ordering::Equal);
        assert_eq!(natural_cmp("École", "école"), Ordering::Equal);
        assert_eq!(natural_cmp("Б2", "б2"), Ordering::Equal);
        assert_eq!(sorted(vec!["b", "A", "c"]), vec!["A", "b", "c"]);
        assert_eq!(sorted(vec!["École", "éclair"]), vec!["éclair", "École"]);
    }

    #[test]
    fn non_cased_unicode_keeps_code_point_order() {
        assert_eq!(sorted(vec!["나", "가", "다"]), vec!["가", "나", "다"]);
    }

    #[test]
    fn leading_zeros_are_a_total_order() {
        // Same value, differing zero padding: never Equal, and antisymmetric.
        assert_eq!(natural_cmp("007", "7"), Ordering::Greater);
        assert_eq!(natural_cmp("7", "007"), Ordering::Less);
        assert_eq!(sorted(vec!["v007", "v7", "v08"]), vec!["v7", "v007", "v08"]);
    }

    #[test]
    fn long_numbers_compare_without_overflow() {
        assert_eq!(
            natural_cmp("file99999999999999999999", "file100000000000000000000"),
            Ordering::Less,
        );
    }

    #[test]
    fn comparator_is_antisymmetric_and_transitive() {
        let names = [
            "", "A", "a", "É", "é", "Б", "б", "0", "00", "1", "file2", "file02", "file10", "가",
        ];

        for a in names {
            for b in names {
                assert_eq!(natural_cmp(a, b), natural_cmp(b, a).reverse());
                for c in names {
                    if natural_cmp(a, b) != Ordering::Greater
                        && natural_cmp(b, c) != Ordering::Greater
                    {
                        assert_ne!(natural_cmp(a, c), Ordering::Greater);
                    }
                }
            }
        }
    }
}

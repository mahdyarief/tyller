//! Workspace commands reach files and processes through the `Workspace`
//! backend, so they also work where this process cannot open the files (a
//! remote host). This test reads the fs, git and remote modules' sources and fails
//! when a direct host call appears outside the files listed below.
//! `remote` is scanned too: an SSH connection must never fall back to a
//! path or a process on this machine.
//!
//! Each listed file has an exact count, so a new call in an allowed file is
//! caught too. When a call moves behind the backend, lower its count; when one
//! is really host-only, raise it here and say why.

use std::path::{Path, PathBuf};

const TOKENS: [&str; 5] = [
    "std::fs",
    "File::open",
    "File::create",
    "Command::new",
    "OpenOptions",
];

/// (path under `src/modules`, exact count, why it stays on the host)
const HOST_ONLY: &[(&str, usize, &str)] = &[
    ("fs/copy.rs", 16, "host copy staging and rename-no-replace fall back on this machine's file system by design"),
    ("fs/file.rs", 5, "the host editor save and binary/head reads stay on this machine's file system; server workspaces use the backend branches"),
    ("fs/file/read.rs", 7, "the host editor save and binary/head reads stay on this machine's file system; server workspaces use the backend branches"),
    ("fs/grep.rs", 1, "the host search walk runs in-process; server search goes through the workspace backend"),
    ("fs/index.rs", 1, "the file-list index runs on the host engine, keyed by host canonical paths"),
    ("fs/local_file.rs", 1, "opens files the user picked on this machine (dialogs, clipboard)"),
    ("fs/mutate.rs", 2, "host rename-no-replace and change reporting stay on this machine's file system"),
    ("fs/project_memory.rs", 5, "host project-memory reads use this machine's file system; server reads go via the backend"),
    ("fs/read_policy.rs", 1, "this app's own credential directory, which is on this machine"),
    ("fs/tree.rs", 4, "host directory listing stays on this machine; server listings go through the backend"),
    ("fs/watch.rs", 2, "the host watcher runs on the host engine; a remote one belongs to the agent"),
    ("fs/watch/commands.rs", 1, "the host watcher runs on the host engine; a remote one belongs to the agent"),
    ("fs/watch/plan.rs", 5, "watch planning resolves host directories to decide what the host engine watches"),
    ("git/checkpoint.rs", 22, "checkpoints are local-only (hard links, mtimes, the racy-git index copy)"),
    ("git/checkpoint/create.rs", 1, "checkpoints are local-only (hard links, mtimes, the racy-git index copy)"),
    ("git/checkpoint/listing.rs", 3, "checkpoints are local-only (hard links, mtimes, the racy-git index copy)"),
    ("git/checkpoint/restore.rs", 8, "checkpoints are local-only (hard links, mtimes, the racy-git index copy)"),
    ("git/plumbing.rs", 1, "git_dir/common_dir: host paths for the local-only modules"),
    ("git/process.rs", 4, "building the host git command stays here; server git runs through the backend exec"),
    ("git/project_config.rs", 10, "worktree placement, which moves with worktree.rs"),
    ("git/review.rs", 2, "host patch staging writes this machine's index copy, and host file reads; the diffs of a server project go through the backend"),
    ("git/review/apply.rs", 1, "host patch staging writes this machine's index copy, and host file reads; the diffs of a server project go through the backend"),
    ("git/review/file.rs", 1, "host patch staging writes this machine's index copy, and host file reads; the diffs of a server project go through the backend"),
    ("git/review/summary.rs", 14, "host patch staging writes this machine's index copy, and host file reads; the diffs of a server project go through the backend"),
    ("git/task_state.rs", 7, "the task store is app state under ~/.tyller, with an OS file lock"),
    ("git/task_worktree.rs", 2, "task worktrees are local-only"),
    ("git/task_worktree/archive.rs", 12, "task worktrees are local-only"),
    ("git/task_worktree/materialize.rs", 6, "task worktrees are local-only"),
    ("git/turn_marks.rs", 1, "turn snapshots are local-only: file sizes, the switch in the Git directory and worktree ids"),
    ("git/turn_marks/followed.rs", 7, "turn snapshots are local-only: file sizes, the switch in the Git directory and worktree ids"),
    ("git/turn_restore/transaction.rs", 2, "undo and going back are local-only, like the snapshots they come from"),
    ("git/utils.rs", 2, "host repo canonicalisation stays for local workspaces; servers canonicalise remotely"),
    ("git/watch.rs", 1, "the host git state watcher is local-only; server watches go through the agent"),
    ("git/watch/engine.rs", 1, "the host git state watcher is local-only; server watches go through the agent"),
    ("git/watch/layout.rs", 5, "the host git state watcher is local-only; server watches go through the agent"),
    ("git/worktree.rs", 6, "creating and removing worktrees is local-only"),
    ("git/worktree/add.rs", 3, "creating and removing worktrees is local-only"),
    ("git/worktree/ignored.rs", 9, "creating and removing worktrees is local-only"),
    ("git/worktree/includes.rs", 13, "creating and removing worktrees is local-only"),
    ("git/worktree/remove.rs", 2, "creating and removing worktrees is local-only"),
    ("github/gh.rs", 1, "starts the user's own gh on this machine; GitHub is refused for SSH and WSL projects"),
    ("github/repository.rs", 2, "resolves local folders to check them against a device's Spaces, after SSH and WSL are refused"),
    ("remote/ssh_config.rs", 1, "the user's ~/.ssh/config and its includes are on this machine, as is ssh"),
    ];

fn modules_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/modules")
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Test-only files: whole modules of tests and their shared fixtures.
fn test_only(path: &Path) -> bool {
    let name = path.file_name().unwrap().to_string_lossy();
    name.ends_with("_tests.rs")
        || name == "tests.rs"
        || name == "testutil.rs"
        || path.components().any(|c| c.as_os_str() == "tests")
}

/// The production part of a source file: everything before its inline test
/// module (`#[cfg(...test...)]` followed by `mod name {`), without line
/// comments. A `#[cfg(test)]` on a single item does not end it.
fn production(source: &str) -> Vec<&str> {
    let lines: Vec<&str> = source.lines().collect();
    let mut kept = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let next = lines.get(i + 1).map(|l| l.trim()).unwrap_or("");
        let opens_module = ["mod ", "pub mod ", "pub(crate) mod ", "pub(super) mod "]
            .iter()
            .any(|prefix| next.starts_with(prefix))
            && next.ends_with('{');
        if trimmed.starts_with("#[cfg(") && trimmed.contains("test") && opens_module {
            break;
        }
        if !trimmed.starts_with("//") {
            kept.push(*line);
        }
    }
    kept
}

fn count(lines: &[&str]) -> usize {
    lines
        .iter()
        .map(|line| {
            TOKENS
                .iter()
                .map(|token| {
                    line.match_indices(token)
                        .filter(|(at, token)| {
                            // Whole words: `File::open` is not
                            // `ProjectFile::open`, `OpenOptions` not `OpenOptionsExt`.
                            let ident = |c: char| c.is_alphanumeric() || c == '_';
                            !line[..*at].chars().next_back().is_some_and(ident)
                                && !line[at + token.len()..].chars().next().is_some_and(ident)
                        })
                        .count()
                })
                .sum::<usize>()
        })
        .sum()
}

fn host_calls() -> Vec<(String, usize)> {
    let root = modules_dir();
    let mut files = Vec::new();
    for dir in ["fs", "git", "github", "remote"] {
        sources(&root.join(dir), &mut files);
    }
    let mut found: Vec<(String, usize)> = files
        .into_iter()
        .filter(|path| !test_only(path))
        .filter_map(|path| {
            let source = std::fs::read_to_string(&path).unwrap();
            let n = count(&production(&source));
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (n > 0).then_some((rel, n))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn workspace_commands_reach_files_through_the_backend() {
    let found = host_calls();
    let mut problems = Vec::new();
    for (file, n) in &found {
        match HOST_ONLY.iter().find(|(allowed, _, _)| allowed == file) {
            None => problems.push(format!(
                "{file}: {n} direct host call(s); go through `backend_for(workspace)` \
                 (or, if this is really host-only, add it to HOST_ONLY with a reason)"
            )),
            Some((_, expected, _)) if expected != n => problems.push(format!(
                "{file}: {n} direct host call(s), HOST_ONLY expects {expected}; \
                 update the count (and the reason, if a new call was added)"
            )),
            Some(_) => {}
        }
    }
    for (file, _, _) in HOST_ONLY {
        if !found.iter().any(|(f, _)| f == file) {
            problems.push(format!(
                "{file}: no direct host calls left; remove it from HOST_ONLY"
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn every_host_only_file_says_why() {
    for (file, _, why) in HOST_ONLY {
        assert!(why.len() > 20, "{file} needs a real reason");
        assert!(modules_dir().join(file).is_file(), "{file} does not exist");
    }
}

#[test]
fn the_scan_sees_what_it_guards() {
    let source = "\
use std::fs;
fn a() { let _ = ProjectFile::open(); let _ = File::open(\"x\"); }
use std::os::unix::fs::OpenOptionsExt;
// std::fs in a comment
#[cfg(test)]
fn only_in_tests() {}
fn b() { std::process::Command::new(\"git\"); }
#[cfg(test)]
mod tests {
    fn c() { std::fs::read(\"x\"); }
}
";
    assert_eq!(count(&production(source)), 3);
    assert!(
        test_only(Path::new("edge_tests.rs"))
            && test_only(Path::new("fs/grep/tests.rs"))
            && test_only(Path::new("testutil.rs"))
            && test_only(Path::new("fs/tests/file.rs"))
    );
    assert!(!test_only(Path::new("utils.rs")));
}

#[test]
fn github_repository_context_requires_a_local_workspace() {
    use super::github::{commands::only_local, types::GithubProblem};
    use super::workspace::WorkspaceEnv;

    assert_eq!(only_local(None), Ok(()));
    assert_eq!(only_local(Some(WorkspaceEnv::Local)), Ok(()));
    assert_eq!(
        only_local(Some(WorkspaceEnv::Wsl {
            distro: "test".into(),
        })),
        Err(GithubProblem::Wsl)
    );
    assert_eq!(
        only_local(Some(WorkspaceEnv::Ssh {
            host: "test".try_into().unwrap(),
        })),
        Err(GithubProblem::failed(
            "GitHub is only supported in local workspaces"
        ))
    );
}

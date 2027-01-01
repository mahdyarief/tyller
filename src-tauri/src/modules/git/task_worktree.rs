use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::checkpoint::{self, Skipped};
use super::errors::{GitError, Result};
use super::plumbing::{
    branch_exists, check_branch_name, lock_for_repo, open_worktree, os_args, resolve_commit, run_ok,
};
use super::process::{ensure_success, run_git};
use super::project_config::{self, Ports};
use super::task_state::{lock_operation, Store};
pub use super::task_state::{TaskRecord, TaskSnapshot, TaskStatus};
use super::utils::ResolvedGitDirectory;
use super::worktree::{self, WorktreeAddRequest, WorktreeBranch, WorktreeRemoveReport};
use crate::modules::fs::to_canon;
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};

#[derive(Debug, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskBase {
    Current,
    Branch { name: String },
    Origin { branch: String },
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreateRequest {
    pub name: String,
    pub base: Option<TaskBase>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreated {
    pub task: TaskRecord,
    pub env: BTreeMap<String, String>,
    pub setup_script: String,
    pub copied: Vec<String>,
    pub shared: Vec<String>,
    pub skipped: Vec<Skipped>,
    pub include_truncated: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskArchive {
    pub task: TaskRecord,
    pub snapshot: TaskSnapshot,
    pub removal: WorktreeRemoveReport,
    pub archive_script: String,
    pub shared_restore_failures: Vec<Skipped>,
}

fn open(
    registry: &WorkspaceRegistry,
    root: &str,
    workspace: &WorkspaceEnv,
) -> Result<ResolvedGitDirectory> {
    let repo = open_worktree(registry, root, workspace)?;
    if !workspace.is_local() {
        return Err(GitError::Unsupported(
            "task worktrees are only supported in local workspaces",
        ));
    }
    Ok(repo)
}

pub fn list(
    registry: &WorkspaceRegistry,
    root: &str,
    workspace: &WorkspaceEnv,
    home: &Path,
) -> Result<Vec<TaskRecord>> {
    let repo = open(registry, root, workspace)?;
    let root = to_canon(&repo.local_path);
    Ok(Store::open(home)?
        .tasks()
        .iter()
        .filter(|t| t.root == root && t.assignment.is_none())
        .cloned()
        .collect())
}

fn new_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| GitError::command("task id", e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn environment(task: &TaskRecord) -> BTreeMap<String, String> {
    let mut env = BTreeMap::from([
        ("TYLLER_TASK".into(), task.name.clone()),
        ("TYLLER_WORKSPACE_PATH".into(), task.path.clone()),
        ("TYLLER_ROOT_PATH".into(), task.root.clone()),
        ("TYLLER_PORT".into(), task.port.to_string()),
    ]);
    for n in 1..=9 {
        env.insert(format!("TYLLER_PORT_{n}"), (task.port + n).to_string());
    }
    env
}

fn select_base(repo: &ResolvedGitDirectory, base: Option<&TaskBase>) -> Result<String> {
    match base {
        Some(TaskBase::Branch { name }) => {
            check_branch_name(repo, name)?;
            resolve_commit(repo, &format!("refs/heads/{name}"))
        }
        Some(TaskBase::Origin { branch }) => {
            check_branch_name(repo, branch)?;
            let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
            let output = run_git(
                &repo.workspace,
                Some(&repo.git_path),
                os_args(["fetch", "--no-tags", "--", "origin", &refspec]),
                super::types::NETWORK_TIMEOUT_SECS,
            )?;
            ensure_success(&output, "task base fetch failed")?;
            resolve_commit(repo, &format!("refs/remotes/origin/{branch}"))
        }
        _ => resolve_commit(repo, "HEAD"),
    }
}

fn choose_branch(repo: &ResolvedGitDirectory, wanted: &str) -> Result<String> {
    for attempt in 1..=1000 {
        let name = if attempt == 1 {
            wanted.to_string()
        } else {
            format!("{wanted}-{attempt}")
        };
        check_branch_name(repo, &name)?;
        if !branch_exists(repo, &name)? {
            return Ok(name);
        }
    }
    Err(GitError::command("task branch", "no free branch name"))
}

fn claim(path: &Path, repo: &Path, home: &Path) -> Result<PathBuf> {
    claim_location(path, repo, home, false)
}

fn claim_location(path: &Path, repo: &Path, home: &Path, exact: bool) -> Result<PathBuf> {
    let claimed = worktree::claim_directory(
        path.parent()
            .ok_or_else(|| GitError::InvalidPath(to_canon(path)))?,
        &path.file_name().unwrap_or_default().to_string_lossy(),
    )?;
    let validation = if exact && claimed != path {
        Err(GitError::command("worktree assignment", "path collision"))
    } else {
        project_config::validate_location(&claimed, repo, home)
    };
    if let Err(error) = validation {
        let _ = std::fs::remove_dir(&claimed);
        return Err(error);
    }
    Ok(claimed)
}

pub fn create(
    registry: &WorkspaceRegistry,
    root: &str,
    request: &TaskCreateRequest,
    workspace: &WorkspaceEnv,
    home: &Path,
) -> Result<TaskCreated> {
    let repo = open(registry, root, workspace)?;
    let _operation = lock_operation(&repo)?;
    let config = project_config::read(registry, root, workspace)?;
    let base = select_base(&repo, request.base.as_ref())?;
    let name = super::refs::slugify(&request.name, 48);
    let branch_slug = super::refs::slugify(&request.name.replace('.', "-"), 48);
    let branch = choose_branch(
        &repo,
        &format!("{}{branch_slug}", config.worktree.branch_prefix),
    )?;
    let id = new_id()?;
    let mut store = Store::open(home)?;
    let port = store.allocate(&config.ports, None)?;
    let target = project_config::location(&config.worktree, &repo.local_path, home, &name)?;
    let path = claim(&target, &repo.local_path, home)?;
    let task = TaskRecord {
        id,
        name,
        root: to_canon(&repo.local_path),
        path: to_canon(&path),
        branch,
        status: TaskStatus::Creating,
        port,
        port_count: config.ports.per_task,
        snapshot: None,
        archive_script: config.scripts.archive,
        include: config.worktree.include,
        shared: config.worktree.shared,
        shared_links: BTreeMap::new(),
        assignment: None,
    };
    if let Err(e) = store.put(task.clone()) {
        let _ = std::fs::remove_dir(&path);
        return Err(e);
    }
    drop(store);
    let add = WorktreeAddRequest {
        path: None,
        task_slug: None,
        branch: WorktreeBranch::NewBranch {
            name: task.branch.clone(),
        },
        base: Some(base),
        include: vec![],
    };
    materialize(
        registry,
        &repo,
        home,
        task,
        add,
        None,
        &config.scripts.setup,
    )
}

mod materialize;
#[cfg(test)]
pub(crate) use materialize::link_privilege_missing;
use materialize::materialize;
use materialize::symlink;

mod archive;
use archive::active_repo;
pub use archive::*;
#[cfg(all(test, unix))]
pub(crate) use archive::{complete_archive, remove_with_shared};

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiskUsage {
    pub bytes: u64,
    pub entries: u64,
    pub truncated: bool,
}

pub fn disk_usage(
    registry: &WorkspaceRegistry,
    root: &str,
    id: &str,
    workspace: &WorkspaceEnv,
    home: &Path,
) -> Result<DiskUsage> {
    let repo = open(registry, root, workspace)?;
    let store = Store::open(home)?;
    let task = store.by_id(&to_canon(&repo.local_path), id)?;
    drop(store);
    if task.status == TaskStatus::Archived {
        return Ok(DiskUsage {
            bytes: 0,
            entries: 0,
            truncated: false,
        });
    }
    let active = active_repo(registry, &repo, &task)?;
    Ok(measure(
        &active.local_path,
        100_000,
        Duration::from_millis(250),
    ))
}

pub(crate) fn measure(root: &Path, max_entries: u64, budget: Duration) -> DiskUsage {
    let start = Instant::now();
    let mut usage = DiskUsage {
        bytes: 0,
        entries: 0,
        truncated: false,
    };
    let walker = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .follow_links(false)
        .max_depth(Some(128))
        .build();
    for entry in walker {
        if usage.entries >= max_entries || start.elapsed() >= budget {
            usage.truncated = true;
            break;
        }
        usage.entries += 1;
        if entry
            .as_ref()
            .is_ok_and(|e| e.depth() == 128 && e.file_type().is_some_and(|t| t.is_dir()))
        {
            usage.truncated = true;
        }
        match entry.and_then(|entry| entry.metadata()) {
            Ok(meta) if meta.is_file() => usage.bytes = usage.bytes.saturating_add(meta.len()),
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {}
            Err(_) => usage.truncated = true,
        }
    }
    usage
}

mod assignment;
pub(crate) mod cleanup;
pub(crate) mod evidence;
pub(crate) mod storage;
pub use super::task_state::{Cleanup, CleanupReceipt};
pub mod inventory;
pub use super::task_state::{AssignmentStage, Publication, WorktreeAssignment};
pub use assignment::{bind_assignment, reserve_assignment, AssignmentRequest};
pub use inventory::{reconcile, AssignmentRow, InventoryReason};
pub(crate) mod placement;
mod repository;
pub mod view;

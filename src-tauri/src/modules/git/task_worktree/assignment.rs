//! Host-only placement. Call after approval, never with a client-chosen path.
use super::*;
use crate::modules::git::{plumbing::common_dir, refs::slugify};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssignmentRequest {
    pub space_id: String,
    pub task_id: u32,
    pub title: String,
    pub initial_agent: String,
    pub owner: String,
    pub run_id: String,
    pub base_commit: String,
    pub integration_ref: String,
    pub publication: Publication,
}

fn conflict() -> GitError {
    GitError::command("worktree assignment", "placement or writer conflict")
}

fn suffix(key: &str) -> String {
    format!("{:x}", Sha256::digest(key.as_bytes()))[..12].to_string()
}

fn validate(repo: &ResolvedGitDirectory, req: &AssignmentRequest) -> Result<()> {
    if [&req.space_id, &req.owner, &req.initial_agent, &req.run_id]
        .iter()
        .any(|s| s.trim().is_empty())
        || !matches!(req.base_commit.len(), 40 | 64)
        || !req.base_commit.bytes().all(|b| b.is_ascii_hexdigit())
        || resolve_commit(repo, &req.base_commit)? != req.base_commit
    {
        return Err(conflict());
    }
    let check_ref = |name: &str| {
        check_branch_name(repo, name.strip_prefix("refs/heads/").ok_or_else(conflict)?)
    };
    check_ref(&req.integration_ref)?;
    resolve_commit(repo, &req.integration_ref)?;
    if let Publication::Remote {
        remote,
        destination,
    } = &req.publication
    {
        check_branch_name(repo, remote)?;
        check_ref(destination)?;
    }
    Ok(())
}

pub(super) fn verify(
    registry: &WorkspaceRegistry,
    repo: &ResolvedGitDirectory,
    task: &TaskRecord,
) -> Result<()> {
    if !registry.is_authorized(&repo.local_path) || !registry.is_authorized(Path::new(&task.path)) {
        return Err(GitError::PathOutsideWorkspace(PathBuf::from(&task.path)));
    }
    let a = task.assignment.as_ref().ok_or_else(conflict)?;
    let entries = inventory::entries(repo)?;
    let entry = entries
        .iter()
        .find(|e| Path::new(&e.path) == Path::new(&task.path));
    if inventory::classify(task, a, &common_dir(repo)?, entry) != InventoryReason::ExactMatch
        || (a.stage == AssignmentStage::Ready
            && entry.and_then(|e| e.head.as_ref()) != Some(&a.expected_tip))
    {
        return Err(conflict());
    }
    Ok(())
}

/// Holds the repository operation lock through checkout, never the global
/// store lock. A reservation left by a crash requires inspection, not adoption.
pub fn reserve_assignment(
    registry: &WorkspaceRegistry,
    root: &str,
    home: &Path,
    req: &AssignmentRequest,
) -> Result<TaskRecord> {
    let repo = open(registry, root, &WorkspaceEnv::Local)?;
    let _guard = lock_operation(&repo)?;
    let root = to_canon(&repo.local_path);
    let common = to_canon(common_dir(&repo)?);
    let home = home.canonicalize()?;
    let store = Store::open(&home)?;
    if let Some(task) = store
        .tasks()
        .iter()
        .find(|t| {
            t.assignment
                .as_ref()
                .is_some_and(|a| a.space_id == req.space_id && a.task_id == req.task_id)
        })
        .cloned()
    {
        drop(store);
        let a = task.assignment.as_ref().ok_or_else(conflict)?;
        if task.root != root
            || a.run_id != req.run_id
            || a.owner != req.owner
            || a.base_commit != req.base_commit
            || a.integration_ref != req.integration_ref
            || a.publication != req.publication
        {
            return Err(conflict());
        }
        verify(registry, &repo, &task)?;
        return Ok(task);
    }
    drop(store);
    validate(&repo, req)?;
    let (name, branch, relative) = names(&repo, &common, req)?;
    let path = home.join(&relative);
    project_config::validate_location(&path, &repo.local_path, &home)?;
    if branch_exists(&repo, &branch)?
        || path.try_exists()?
        || inventory::entries(&repo)?.iter().any(|e| {
            let other = Path::new(&e.path);
            path.starts_with(other) || other.starts_with(&path)
        })
    {
        return Err(conflict());
    }
    let parent = worktree::create_dirs_confined(&home, &relative)
        .map_err(|e| GitError::InvalidPath(e.into()))?;
    if parent.canonicalize()? != parent {
        return Err(conflict());
    }
    let mut store = Store::open(&home)?;
    if store.tasks().iter().any(|t| {
        t.path == to_canon(&path)
            || t.assignment.as_ref().is_some_and(|a| {
                a.space_id == req.space_id && (a.task_id == req.task_id || a.run_id == req.run_id)
            })
    }) {
        return Err(conflict());
    }
    let ports = Ports::default();
    let mut task = TaskRecord {
        id: new_id()?,
        root,
        name,
        path: to_canon(&path),
        branch,
        status: TaskStatus::Creating,
        port: store.allocate(&ports, None)?,
        port_count: ports.per_task,
        snapshot: None,
        archive_script: String::new(),
        include: vec![],
        shared: vec![],
        shared_links: BTreeMap::new(),
        assignment: Some(WorktreeAssignment {
            version: 1,
            space_id: req.space_id.clone(),
            task_id: req.task_id,
            initial_agent: req.initial_agent.clone(),
            owner: req.owner.clone(),
            run_id: req.run_id.clone(),
            base_commit: req.base_commit.clone(),
            expected_tip: req.base_commit.clone(),
            integration_ref: req.integration_ref.clone(),
            publication: req.publication.clone(),
            common_dir: common,
            created_by_tyller: false,
            stage: AssignmentStage::Reserved,
            cleanup: None,
        }),
    };
    store.put(task.clone())?;
    drop(store);
    claim_location(&path, &repo.local_path, &home, true)?;
    if path.canonicalize()? != path {
        return Err(conflict());
    }
    worktree::add_claimed(
        registry,
        &task.root,
        &WorktreeAddRequest {
            path: None,
            task_slug: None,
            branch: WorktreeBranch::NewBranch {
                name: task.branch.clone(),
            },
            base: Some(req.base_commit.clone()),
            include: vec![],
        },
        path.clone(),
        &repo.workspace,
    )?;
    task.status = TaskStatus::Active;
    let a = task.assignment.as_mut().ok_or_else(conflict)?;
    a.stage = AssignmentStage::Ready;
    a.created_by_tyller = true;
    a.cleanup = Some(Cleanup {
        registration: cleanup::registration(&path)?,
        remote_identity: cleanup::remote_identity(&repo, &a.publication),
        ..Default::default()
    });
    if let Err(e) = verify(registry, &repo, &task) {
        registry.revoke_derived(&path);
        return Err(e);
    }
    Store::open(&home)?.put(task.clone())?;
    Ok(task)
}

/// Only the host calls this after binding the reserved run to its PTY.
pub fn bind_assignment(
    registry: &WorkspaceRegistry,
    root: &str,
    home: &Path,
    id: &str,
    run_id: &str,
) -> Result<TaskRecord> {
    let repo = open(registry, root, &WorkspaceEnv::Local)?;
    let _guard = lock_operation(&repo)?;
    let mut task = Store::open(home)?.by_id(&to_canon(&repo.local_path), id)?;
    verify(registry, &repo, &task)?;
    let a = task.assignment.as_mut().ok_or_else(conflict)?;
    if a.run_id != run_id {
        return Err(conflict());
    }
    if !matches!(a.stage, AssignmentStage::Ready | AssignmentStage::Bound) {
        return Err(conflict());
    }
    if a.stage == AssignmentStage::Ready {
        a.stage = AssignmentStage::Bound;
        Store::open(home)?.put(task.clone())?;
    }
    Ok(task)
}

pub(super) fn project_dir(repo: &ResolvedGitDirectory, common: &str) -> PathBuf {
    let project = slugify(
        &repo
            .local_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        32,
    );
    let project = format!("{project}-{}", suffix(common));
    Path::new(".tyller/worktrees").join(project)
}

pub(super) fn names(
    repo: &ResolvedGitDirectory,
    common: &str,
    req: &AssignmentRequest,
) -> Result<(String, String, String)> {
    let name = format!(
        "t{}-{}-{}-{}",
        req.task_id,
        slugify(&req.title.replace('.', "-"), 24),
        slugify(&req.initial_agent.replace('.', "-"), 16),
        suffix(&format!("{}:{}", req.space_id, req.task_id))
    );
    let branch = format!("tyller/{name}");
    check_branch_name(repo, &branch)?;
    let relative = format!(
        "{}/{}",
        project_dir(repo, common)
            .to_string_lossy()
            .replace('\\', "/"),
        name
    );
    Ok((name, branch, relative))
}

impl TaskRecord {
    /// Construct evidence for the host's guard, never a deletion decision.
    /// The caller must reconcile first and prove usage and any fresh remote
    /// tip for this destination at the time of the check.
    pub fn with_removal_target<T>(
        &self,
        usage: worktree::Usage,
        fresh_tip: Option<&str>,
        check: impl FnOnce(worktree::RemovalTarget<'_>) -> T,
    ) -> Option<T> {
        let a = self.assignment.as_ref()?;
        if a.stage != AssignmentStage::Bound || self.status != TaskStatus::Active {
            return None;
        }
        let tracking;
        let publication = match &a.publication {
            Publication::Local => worktree::Publication::LocalOnly,
            Publication::Unknown => worktree::Publication::Unknown,
            Publication::Remote {
                remote,
                destination,
            } => {
                let name = destination.strip_prefix("refs/heads/")?;
                tracking = format!("refs/remotes/{remote}/{name}");
                worktree::Publication::Remote {
                    tracking_ref: &tracking,
                    fresh_tip,
                }
            }
        };
        Some(check(worktree::RemovalTarget {
            branch: &self.branch,
            expected_tip: &a.expected_tip,
            initial_tip: Some(&a.base_commit),
            integration_ref: &a.integration_ref,
            publication,
            created_by_tyller: a.created_by_tyller,
            usage,
        }))
    }
}

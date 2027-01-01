//! The host resolves a batch once per review. A client supplies a branch
//! name, never a path, commit, run owner, or claim of prior ownership.
use super::*;
use crate::modules::git::plumbing::{common_dir, run, stdout_text};

/// What a start says about a folder inside a repository.
pub(crate) const INSIDE: &str = "Open the Git repository root to isolate tasks.";

/// Other tools keep files such as `info/exclude` in a `.git` folder of their
/// own, which Git does not take for a repository. One that is only damaged
/// still counts, so work there is never moved to the shared folder.
pub(crate) fn has_repository(dir: &Path) -> std::io::Result<bool> {
    let dot = dir.join(".git");
    if !dot.try_exists()? || dot.is_file() {
        return dot.try_exists();
    }
    for part in ["HEAD", "objects", "refs"] {
        if dot.join(part).try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether no repository holds this folder, so all work there is shared.
pub(crate) fn outside_git(root: &Path) -> bool {
    root.ancestors()
        .all(|dir| !has_repository(dir).unwrap_or(true))
}

fn stale() -> GitError {
    GitError::command("placement", "stale_context")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Plan {
    pub path: String,
    pub branch: String,
    pub common: String,
    pub dirty: bool,
    #[serde(skip)]
    pub low_disk: bool,
    pub request: AssignmentRequest,
    pub previous: Option<(String, String, AssignmentStage)>,
    pub tip: String,
}

pub(crate) struct Batch {
    repo: ResolvedGitDirectory,
    common: String,
    head: String,
    current: Option<String>,
    dirty: bool,
    records: Vec<TaskRecord>,
    home: PathBuf,
    remotes: bool,
    low_disk: bool,
}

impl Batch {
    pub fn review(registry: &WorkspaceRegistry, root: &str, home: &Path) -> Result<Option<Self>> {
        let path = Path::new(root);
        if !registry.is_authorized(path) || to_canon(path.canonicalize()?) != root {
            return Err(GitError::PathOutsideWorkspace(path.into()));
        }
        if !has_repository(path)? {
            for parent in path.ancestors().skip(1) {
                if has_repository(parent)? {
                    return Err(GitError::Unsupported(INSIDE));
                }
            }
            return Ok(None);
        }
        let repo = open(registry, root, &WorkspaceEnv::Local)?;
        let common = to_canon(common_dir(&repo)?);
        let head = resolve_commit(&repo, "HEAD")?;
        let symbolic = run(&repo, os_args(["symbolic-ref", "-q", "HEAD"]))?;
        let current = match symbolic.exit_code {
            Some(0) => Some(stdout_text(&symbolic)),
            Some(1) => None,
            _ => return Err(stale()),
        };
        let dirty = !run_ok(
            &repo,
            os_args([
                "--no-optional-locks",
                "status",
                "--porcelain",
                "--untracked-files=normal",
            ]),
            "worker status",
        )?
        .stdout
        .is_empty();
        let remotes = !run_ok(&repo, os_args(["remote"]), "worker remotes")?
            .stdout
            .is_empty();
        let records = Store::open(home)?
            .tasks()
            .iter()
            .filter(|t| t.root == root && t.assignment.is_some())
            .cloned()
            .collect();
        Ok(Some(Self {
            repo,
            common,
            head,
            current,
            dirty,
            records,
            home: home.canonicalize()?,
            remotes,
            low_disk: storage::low_disk(home),
        }))
    }

    pub fn plan(
        &self,
        space: &str,
        task: u32,
        title: &str,
        provider: &str,
        owner: &str,
        target: Option<&str>,
    ) -> Result<Plan> {
        let old = self.records.iter().find(|t| {
            t.assignment
                .as_ref()
                .is_some_and(|a| a.space_id == space && a.task_id == task)
        });
        let mut request = AssignmentRequest {
            space_id: space.into(),
            task_id: task,
            title: title.into(),
            initial_agent: provider.into(),
            owner: owner.into(),
            run_id: String::new(),
            base_commit: self.head.clone(),
            integration_ref: String::new(),
            publication: Publication::Unknown,
        };
        let (path, branch, previous, tip) = if let Some(t) = old {
            let a = t.assignment.as_ref().ok_or_else(stale)?;
            if a.common_dir != self.common
                || !matches!(a.stage, AssignmentStage::Bound | AssignmentStage::Failed)
                || target.is_some_and(|name| a.integration_ref != format!("refs/heads/{name}"))
            {
                return Err(stale());
            }
            request.base_commit.clone_from(&a.base_commit);
            request.integration_ref.clone_from(&a.integration_ref);
            request.publication.clone_from(&a.publication);
            let tip = resolve_commit(&self.repo, &format!("refs/heads/{}", t.branch))?;
            (
                t.path.clone(),
                t.branch.clone(),
                Some((t.id.clone(), a.run_id.clone(), a.stage)),
                tip,
            )
        } else {
            let destination = match target {
                Some(name) => {
                    check_branch_name(&self.repo, name)?;
                    format!("refs/heads/{name}")
                }
                None => self
                    .current
                    .clone()
                    .ok_or(GitError::Unsupported("detached_head"))?,
            };
            let dest = resolve_commit(&self.repo, &destination)?;
            if dest != self.head {
                run_ok(
                    &self.repo,
                    os_args(["merge-base", "--is-ancestor", &self.head, &dest]),
                    "target must contain the reviewed base",
                )?;
            }
            request.publication = if self.remotes {
                let upstream = stdout_text(&run_ok(
                    &self.repo,
                    os_args([
                        "for-each-ref",
                        "--format=%(upstream:remotename) %(upstream:remoteref)",
                        &destination,
                    ]),
                    "publication target",
                )?);
                match upstream.split_once(' ') {
                    Some((remote, branch))
                        if remote != "." && branch.starts_with("refs/heads/") =>
                    {
                        Publication::Remote {
                            remote: remote.into(),
                            destination: branch.into(),
                        }
                    }
                    _ => Publication::Unknown,
                }
            } else {
                Publication::Local
            };
            request.integration_ref = destination;
            let (_, branch, relative) = assignment::names(&self.repo, &self.common, &request)?;
            (
                to_canon(self.home.join(relative)),
                branch,
                None,
                self.head.clone(),
            )
        };
        Ok(Plan {
            path,
            branch,
            common: self.common.clone(),
            dirty: self.dirty,
            low_disk: previous.is_none() && self.low_disk,
            request,
            previous,
            tip,
        })
    }
}

impl Plan {
    /// The worker host proves the previous process ended before calling.
    /// Compare-and-swap under the same lock as creation and binding.
    pub fn reserve(
        &self,
        registry: &WorkspaceRegistry,
        root: &str,
        home: &Path,
        run_id: &str,
    ) -> Result<TaskRecord> {
        let repo = open(registry, root, &WorkspaceEnv::Local)?;
        if self.common != to_canon(common_dir(&repo)?) {
            return Err(stale());
        }
        let Some((id, old, stage)) = &self.previous else {
            let mut request = self.request.clone();
            request.run_id = run_id.into();
            let task = reserve_assignment(registry, root, home, &request)?;
            if task.path != self.path || task.branch != self.branch {
                return Err(stale());
            }
            return Ok(task);
        };
        let _guard = lock_operation(&repo)?;
        let mut task = Store::open(home)?.by_id(root, id)?;
        assignment::verify(registry, &repo, &task)?;
        let a = task.assignment.as_mut().ok_or_else(stale)?;
        if a.run_id != *old
            || a.stage != *stage
            || a.space_id != self.request.space_id
            || a.task_id != self.request.task_id
            || task.path != self.path
            || task.branch != self.branch
            || a.base_commit != self.request.base_commit
            || a.integration_ref != self.request.integration_ref
            || a.publication != self.request.publication
            || resolve_commit(&repo, &format!("refs/heads/{}", task.branch))? != self.tip
        {
            return Err(stale());
        }
        if let Some(state) = &mut a.cleanup {
            if state.removing || state.registration != cleanup::registration(Path::new(&task.path))?
            {
                return Err(stale());
            }
            state.reviewed_tip = None;
        }
        a.owner.clone_from(&self.request.owner);
        a.run_id = run_id.into();
        a.expected_tip.clone_from(&self.tip);
        a.stage = AssignmentStage::Ready;
        Store::open(home)?.put(task.clone())?;
        Ok(task)
    }
}

/// Only a spawn which returned no PTY is safe to retry automatically.
pub fn failed(
    registry: &WorkspaceRegistry,
    root: &str,
    home: &Path,
    id: &str,
    run: &str,
) -> Result<()> {
    let repo = open(registry, root, &WorkspaceEnv::Local)?;
    let _guard = lock_operation(&repo)?;
    let mut store = Store::open(home)?;
    let mut task = store.by_id(root, id)?;
    let a = task.assignment.as_mut().ok_or_else(stale)?;
    if a.run_id != run || a.stage != AssignmentStage::Ready {
        return Err(stale());
    }
    a.stage = AssignmentStage::Failed;
    store.put(task)
}

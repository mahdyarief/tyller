//! A ticket owns its resolved destinations. Only host-generated values cross
//! from the review to the PTY and its task history.
use super::*;
use crate::modules::git::task_worktree::{self, AssignmentStage};
use serde::{Deserialize, Serialize};
use task_worktree::placement::{Batch, Plan};
use workspace::WorkspaceRegistry;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Summary {
    pub root: String,
    pub task: Option<u32>,
    pub path: String,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub integration_ref: Option<String>,
    pub dirty: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approved_automatically: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub low_disk: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exited: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<task_worktree::CleanupReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<Pin>,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pin {
    pub id: String,
    pub run_id: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ReviewPlacement {
    space: String,
    root: String,
    task: u32,
    plan: Option<Plan>,
    implicit_shared: bool,
}

fn home() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "missing home directory".into())
}

pub(super) fn review(
    registry: Option<&WorkspaceRegistry>,
    root: &str,
    space: &str,
    owner: &str,
    members: &[Member],
    lists: &tasks::TaskLists,
) -> Result<Vec<ReviewPlacement>, String> {
    let Some(registry) = registry else {
        return Ok(Vec::new());
    };
    let batch = if members
        .iter()
        .all(|m| m.placement.as_deref() == Some("shared"))
    {
        None
    } else {
        Batch::review(registry, root, &home()?).map_err(String::from)?
    };
    let mut preview = lists.list_and_dirty(space).unwrap_or_default().0;
    let mut ids = HashSet::new();
    members
        .iter()
        .map(|m| {
            let title = m.title.as_deref().unwrap_or(&m.tab_name);
            let task = match m.task {
                Some(task) => task,
                None => {
                    task_list::create(&mut preview, title, "", clock())
                        .map_err(tasks::error_code)?
                        .id
                }
            };
            if !ids.insert(task) {
                return Err("task_busy".into());
            }
            let plan = match (m.placement.as_deref(), &batch) {
                (Some("shared"), _) if m.target.is_none() => None,
                (None | Some("worktree"), Some(b)) => Some(
                    b.plan(space, task, title, &m.provider, owner, m.target.as_deref())
                        .map_err(String::from)?,
                ),
                (None, None) if members.len() == 1 && m.target.is_none() => None,
                (_, None) => return Err("shared_required".into()),
                _ => return Err("invalid_params".into()),
            };
            Ok(ReviewPlacement {
                space: space.into(),
                root: root.into(),
                task,
                implicit_shared: plan.is_none() && m.placement.is_none(),
                plan,
            })
        })
        .collect()
}

impl ReviewPlacement {
    pub fn clean_worktree(&self) -> bool {
        self.plan.as_ref().is_some_and(|p| !p.dirty && !p.low_disk)
    }

    pub fn matches_review(mut self, previous: &Self) -> bool {
        // Free space is advisory, never a condition of the approval grant.
        if let (Some(now), Some(then)) = (&mut self.plan, &previous.plan) {
            now.low_disk = then.low_disk;
        }
        self == *previous
    }

    pub fn summary(&self, state: &str) -> Summary {
        let plan = self.plan.as_ref();
        Summary {
            root: self.root.clone(),
            task: Some(self.task),
            path: self.path().into(),
            branch: plan.map(|p| p.branch.clone()),
            base: plan.map(|p| p.request.base_commit.clone()),
            integration_ref: plan.map(|p| p.request.integration_ref.clone()),
            low_disk: plan.is_some_and(|p| p.low_disk),
            exited: false,
            history: Vec::new(),
            pin: None,
            approved_automatically: false,
            dirty: plan.is_some_and(|p| p.dirty),
            state: state.into(),
        }
    }
    pub fn path(&self) -> &str {
        self.plan.as_ref().map_or(&self.root, |p| &p.path)
    }

    pub fn check_seat(
        &self,
        seat: Option<&continuation::Past>,
        continues: bool,
        host: &Workers,
    ) -> Result<(), String> {
        if let Some(p) = seat {
            let same = p.talk.ran_in(self.path())
                && p.talk
                    .checkout
                    .as_ref()
                    .is_none_or(|c| c.task == Some(self.task));
            if continues && !same {
                return Err("worker_still_running".into());
            }
            if !p.talk.ended()
                && (!host.live.contains_key(&p.run) || (!same && (p.busy || p.in_use)))
            {
                return Err("worker_still_running".into());
            }
        }
        Ok(())
    }

    // Direct panel requests do not yet have a task. Claim the reviewed
    // number before creating the checkout, even when spawn later fails.
    pub fn ensure_task(
        &self,
        lists: &mut tasks::TaskLists,
        member: &Member,
    ) -> Result<u32, String> {
        if member.task.is_none() {
            let title = member.title.as_deref().unwrap_or(&member.tab_name);
            let mut preview = lists.list_and_dirty(&self.space).unwrap_or_default().0;
            if task_list::create(&mut preview, title, "", clock())
                .map_err(tasks::error_code)?
                .id
                != self.task
            {
                return Err("stale_context".into());
            }
            lists.create(&self.space, title, "", clock())?;
        }
        Ok(self.task)
    }

    pub fn reserve(
        &self,
        host: &Workers,
        registry: &WorkspaceRegistry,
        run: &str,
    ) -> Result<Option<String>, String> {
        if !registry.is_authorized(Path::new(&self.root)) {
            return Err("stale_context".into());
        }
        for live in host.live.values() {
            if live.space != self.space || live.talk.ended() {
                continue;
            }
            if self.implicit_shared {
                return Err("shared_required".into());
            }
            // One that reported only waits at its prompt, so a reviewer may follow it.
            if live
                .talk
                .checkout
                .as_ref()
                .is_some_and(|c| c.task == Some(self.task) && !live.is_free())
            {
                return Err("worker_still_running".into());
            }
        }
        let Some(plan) = &self.plan else {
            return Ok(None);
        };
        if let Some((_, old, stage)) = &plan.previous {
            let left = host.past(old).is_some_and(|p| p.talk.ended())
                || host.live.get(old).is_some_and(Live::is_free);
            if *stage != AssignmentStage::Failed && !left {
                return Err("worker_still_running".into());
            }
        }
        let task = plan
            .reserve(registry, &self.root, &home()?, run)
            .map_err(String::from)?;
        Ok(Some(task.id))
    }
    pub fn finish(
        &self,
        registry: &WorkspaceRegistry,
        id: &str,
        run: &str,
        bound: bool,
    ) -> Result<(), String> {
        let home = home()?;
        if bound {
            task_worktree::bind_assignment(registry, &self.root, &home, id, run)
                .map_err(String::from)?;
        } else {
            task_worktree::placement::failed(registry, &self.root, &home, id, run)
                .map_err(String::from)?;
        }
        Ok(())
    }
}

impl Summary {
    pub fn checked_root<'a>(&'a self, root: &str) -> Result<&'a str, String> {
        if self.root != root
            || dunce::canonicalize(&self.path).ok().as_deref() != Some(Path::new(&self.path))
        {
            return Err("permission_denied".into());
        }
        Ok(&self.path)
    }
}

pub(super) fn file_root<'a>(run: &'a Live, root: &'a str) -> Result<&'a str, String> {
    match &run.talk.checkout {
        Some(c) => c.checked_root(root),
        None => Ok(root),
    }
}

pub(super) fn add(row: &mut Value, run: &Live) {
    if let Some(checkout) = &run.talk.checkout {
        row["checkout"] = json!(checkout);
        row["task"] = json!(checkout.task);
    }
}

pub(super) fn task(
    row: &mut Value,
    ids: &[String],
    live: &HashMap<String, Live>,
    finished: &[tasks::Task],
) {
    if let Some(id) = ids.last() {
        if let Some(run) = live.get(id) {
            add(row, run);
        } else if let Some(old) = finished
            .iter()
            .find(|t| t.task_id == *id)
            .and_then(|t| t.checkout.as_ref())
        {
            row["checkout"] = json!(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::modules::git::testutil::git_in;
    use crate::modules::git::testutil::{scratch, TestRepo};
    mod nested;

    #[test]
    fn non_git_batch_requires_explicit_shared_and_never_initializes() {
        let (_dir, root) = scratch();
        let registry = WorkspaceRegistry::default();
        registry.authorize(&root).unwrap();
        let space_root = crate::modules::fs::to_canon(&root);
        let lists = tasks::TaskLists::default();
        let mut batch = [
            Member {
                task: Some(1),
                ..Member::default()
            },
            Member {
                task: Some(2),
                ..Member::default()
            },
        ];
        let review = |members: &[Member]| {
            super::review(
                Some(&registry),
                &space_root,
                "space",
                "owner",
                members,
                &lists,
            )
        };
        assert_eq!(review(&batch).unwrap_err(), "shared_required");
        for member in &mut batch {
            member.placement = Some("shared".into());
        }
        assert!(review(&batch)
            .unwrap()
            .iter()
            .all(|p| p.path() == space_root));
        batch[1].task = Some(1);
        assert_eq!(review(&batch).unwrap_err(), "task_busy");
        assert!(!root.join(".git").exists());
    }

    #[test]
    fn competing_approvals_cannot_claim_the_same_writer() {
        let repo = TestRepo::new();
        let (_tmp, home) = scratch();
        let root = repo.space_root();
        let batch = Batch::review(&repo.registry, &root, &home)
            .unwrap()
            .unwrap();
        let plan = batch.plan("s", 3, "Fix", "one", "owner", None).unwrap();
        let start = std::sync::Barrier::new(2);
        let approve = |id: &str| {
            start.wait();
            plan.reserve(&repo.registry, &root, &home, id).is_ok()
        };
        std::thread::scope(|scope| {
            let one = scope.spawn(|| approve("one"));
            let two = scope.spawn(|| approve("two"));
            assert_ne!(one.join().unwrap(), two.join().unwrap());
        });
    }

    #[test]
    fn detached_dirty_batch_and_retry_after_spawn_failure() {
        let repo = TestRepo::new();
        let (_tmp, home) = scratch();
        let root = repo.space_root();
        repo.git(&["switch", "--detach"]);
        repo.write("README.md", "private edits");
        let batch = Batch::review(&repo.registry, &root, &home)
            .unwrap()
            .unwrap();
        assert!(batch.plan("s", 1, "A", "one", "owner", None).is_err());
        let plan = batch
            .plan("s", 1, "A", "one", "owner", Some("main"))
            .unwrap();
        assert!(plan.dirty);
        let first = plan.reserve(&repo.registry, &root, &home, "first").unwrap();
        assert_ne!(
            std::fs::read_to_string(Path::new(&first.path).join("README.md")).unwrap(),
            "private edits"
        );
        task_worktree::placement::failed(&repo.registry, &root, &home, &first.id, "first").unwrap();
        let batch = Batch::review(&repo.registry, &root, &home)
            .unwrap()
            .unwrap();
        let retry = batch.plan("s", 1, "Renamed", "two", "owner", None).unwrap();
        assert_eq!(retry.path, first.path);
        assert!(retry
            .reserve(&WorkspaceRegistry::default(), &root, &home, "retry")
            .is_err());
        retry
            .reserve(&repo.registry, &root, &home, "retry")
            .unwrap();
        assert!(retry
            .reserve(&repo.registry, &root, &home, "parallel")
            .is_err());
        assert!(super::super::files::confine_to_root(
            &retry.path,
            &repo.root.join("README.md").to_string_lossy()
        )
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn two_custom_agent_ptys_use_independent_indexes_from_one_base() {
        use crate::modules::pty::worker::{command_for, spawn_probe};
        use std::os::unix::fs::PermissionsExt;
        let repo = TestRepo::new();
        let (_tmp, home) = scratch();
        let mut settings = tyller_state::settings::Settings::default();
        let mut custom = Vec::new();
        let mut members = Vec::new();
        for (number, id) in ["fake-one", "fake-two"].into_iter().enumerate() {
            let script = home.join(id);
            std::fs::write(&script,format!("#!/bin/sh\nset -eu\ntest -z \"${{CARGO_TARGET_DIR:-}}\"\nmkdir target\nprintf '%s' '{id}' > target/output\nprintf '%s' '{id}' > README.md\ngit add README.md\npwd -P > cwd\ngit rev-parse --git-path index > index-path\ngit branch --show-current > branch\n")).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
            custom.push(json!({"id":id,"label":id,"command":script}));
            members.push(Member {
                provider: id.into(),
                tab_name: id.into(),
                brief: "edit readme".into(),
                task: Some(number as u32 + 1),
                ..Default::default()
            });
        }
        settings
            .apply_patch(
                json!({"cliAgents":{"stored":{"custom":custom}}})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let root = repo.space_root();
        let scope = ReviewScope {
            space: "Shop",
            root: &root,
            session: "owner",
            epoch: 1,
            coordinator: None,
            cli: None,
        };
        let reviewed =
            super::super::review(&scope, &Team::default(), &settings, &members, &[]).unwrap();
        let batch = Batch::review(&repo.registry, &root, &home)
            .unwrap()
            .unwrap();
        let ptys = PtyState::default();
        let mut started = Vec::new();
        for (i, member) in reviewed.members.iter().enumerate() {
            let id = member.task.unwrap();
            let plan = batch
                .plan("space", id, "edit", &member.provider, "owner", None)
                .unwrap();
            let task = plan
                .reserve(&repo.registry, &root, &home, &member.provider)
                .unwrap();
            let command =
                command_for(&reviewed.launches[i], Path::new(&task.path), None, None).unwrap();
            let ended = spawn_probe(&ptys, id, id, command);
            task_worktree::bind_assignment(
                &repo.registry,
                &root,
                &home,
                &task.id,
                &member.provider,
            )
            .unwrap();
            started.push((task, ended, member.provider.clone()));
        }
        let mut indexes = HashSet::new();
        let mut branches = HashSet::new();
        let mut directories = HashSet::new();
        for (task, ended, id) in started {
            assert!(ended.wait(Duration::from_secs(10)));
            let path = Path::new(&task.path);
            let read = |name: &str| {
                std::fs::read_to_string(path.join(name))
                    .unwrap()
                    .trim()
                    .to_string()
            };
            assert!(branches.insert(read("branch")));
            assert!(directories.insert(read("cwd")));
            assert_eq!(read("cwd"), task.path);
            assert_eq!(read("target/output"), id);
            assert_eq!(read("branch"), task.branch);
            assert!(indexes.insert(read("index-path")));
            assert_eq!(git_in(path, &["show", ":README.md"]).trim(), id);
            assert_eq!(
                git_in(path, &["rev-parse", "HEAD"]),
                repo.git(&["rev-parse", "HEAD"])
            );
        }
        assert!(repo.git(&["status", "--porcelain"]).trim().is_empty());
    }
}

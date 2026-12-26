use super::*;
use crate::modules::{pty::PtyState, workspace::Location, workspace_state::WorkspaceService};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, Manager};

/// The person selects a local destination and confirms exactly this checkout.
/// Usage, publication and branch ownership are never client assertions.
#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManualRemoval {
    pub integration_ref: String,
    pub branch: String,
    pub expected_tip: String,
}

pub(crate) fn host_usage(app: &AppHandle, path: &str) -> Usage {
    let Some(service) = app.try_state::<WorkspaceService>() else {
        return Usage::Unknown;
    };
    let Some(pty) = app.try_state::<PtyState>() else {
        return Usage::Unknown;
    };
    let Ok(tabs) = service.local_tab_paths() else {
        return Usage::Unknown;
    };
    local_usage(Path::new(path), &tabs, &pty.live_shell_paths())
}

fn local_usage(root: &Path, tabs: &[PathBuf], shells: &[(u32, Option<String>)]) -> Usage {
    let Some(root) = root.canonicalize().ok().and_then(|p| Location::of_host(&p)) else {
        return Usage::Unknown;
    };
    let inside = |path: &Path| Location::of_host(path).is_some_and(|loc| root.contains(&loc));
    let matches = |path: &Path| {
        inside(path) || inside(&crate::modules::workspace::canonical_or_resolved(path))
    };
    if shells
        .iter()
        .any(|(_, cwd)| cwd.as_deref().is_some_and(|s| matches(Path::new(s))))
    {
        return Usage::LiveProcess;
    }
    if tabs.iter().any(|p| matches(p)) {
        return Usage::OpenTab;
    }

    // Ask only for working directories. No command lines, environments or
    // process details are returned to the caller or persisted.
    let Ok(mut system) = System::new() else {
        return Usage::Unknown;
    };
    if system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cwd(UpdateKind::Always)
            .without_tasks(),
    ) == 0
    {
        return Usage::Unknown;
    }
    if system
        .processes()
        .values()
        .filter_map(|p| p.cwd())
        .any(inside)
    {
        return Usage::LiveProcess;
    }
    if shells.iter().any(|(pid, cwd)| {
        cwd.is_none()
            && system
                .process(Pid::from_u32(*pid))
                .and_then(|p| p.cwd())
                .is_none()
    }) {
        return Usage::Unknown;
    }
    Usage::Released
}

impl ManualRemoval {
    /// The generic Git command cannot override a task record. Use the same
    /// manual lookup as archive, which excludes managed worker assignments.
    pub(crate) fn manual_usage(&self, app: &AppHandle, path: &str) -> Usage {
        use crate::modules::git::task_state::{Store, TaskStatus};
        let Some(home) = dirs::home_dir() else {
            return Usage::Unknown;
        };
        let Ok(store) = Store::open(&home) else {
            return Usage::Unknown;
        };
        for task in store
            .tasks()
            .iter()
            .filter(|t| same_path(&t.path, Path::new(path)))
        {
            if task.status != TaskStatus::Active
                || task.branch != self.branch
                || store.task(&task.root, &task.id).is_err()
            {
                return Usage::Unknown;
            }
        }
        drop(store);
        host_usage(app, path)
    }

    pub(crate) fn target(&self, repo: &ResolvedGitDirectory, usage: Usage) -> RemovalTarget<'_> {
        let mut target = legacy_target(
            repo,
            &self.branch,
            &self.expected_tip,
            &self.integration_ref,
        );
        target.usage = usage;
        // A new branch created by worktree/add.rs starts at an explicit OID.
        // Only that single unchanged creation entry can prove the empty case.
        // Never use a checkout's HEAD or a tracking ref to infer a destination.
        if matches!(target.publication, Publication::Unknown)
            && refs::is_plausible_ref_name(&self.branch)
        {
            let name = format!("refs/heads/{}", self.branch);
            let history = run(
                repo,
                os_args(["reflog", "show", "-2", "--format=%H|%gs", &name, "--"]),
            );
            let tip = &self.expected_tip;
            if history.is_ok_and(|out| {
                probe_conclusive(&out)
                    && stdout_text(&out) == format!("{tip}|branch: Created from {tip}")
            }) {
                target.initial_tip = Some(tip);
            }
        }
        target
    }
}

/// Manual requests always retain the local branch. The old force bit carries
/// no evidence. Only an explicit destination and host-side release can remove.
pub(crate) fn remove_manual(
    registry: &WorkspaceRegistry,
    repo_root: &str,
    path: &str,
    workspace: &WorkspaceEnv,
    request: &ManualRemoval,
    limits: RemoveLimits,
    usage: impl Fn() -> Usage,
) -> Result<WorktreeRemoveReport> {
    check_local(workspace)?;
    let repo = open_worktree(registry, repo_root, workspace)?;
    let _operation = lock_operation(&repo)?;
    if !Path::new(path).is_dir() {
        let target = request.target(&repo, Usage::Unknown);
        return inspect(registry, &repo, path, limits, &[], target);
    }
    let active = open_worktree(registry, path, workspace)?;
    let lock = plumbing::lock_for_repo(&active);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let target = request.target(&repo, usage());
    remove_locked(registry, &repo, path, limits, target, usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::git::testutil::scratch;

    #[test]
    fn terminal_and_editor_paths_use_directory_boundaries() {
        let (_keep, base) = scratch();
        let root = base.join("task");
        std::fs::create_dir(&root).unwrap();
        let cwd = root.join("src").to_string_lossy().into_owned();
        assert!(matches!(
            local_usage(&root, &[], &[(0, Some(cwd))]),
            Usage::LiveProcess
        ));
        assert!(matches!(
            local_usage(&root, &[root.join("unsaved.rs")], &[]),
            Usage::OpenTab
        ));
        assert!(matches!(
            local_usage(&root, &[base.join("task-other/file")], &[]),
            Usage::Released
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_non_terminal_process_keeps_its_working_directory() {
        let (_keep, root) = scratch();
        let mut child = std::process::Command::new("sleep")
            .arg("10")
            .current_dir(&root)
            .spawn()
            .unwrap();
        let usage = local_usage(&root, &[], &[]);
        let _ = child.kill();
        child.wait().unwrap();
        assert!(matches!(usage, Usage::LiveProcess));
        assert!(matches!(local_usage(&root, &[], &[]), Usage::Released));
    }
}

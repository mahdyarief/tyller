//! Explicit Tasks panel requests. Inventory never grants access to other commands.
use super::repository::{plain, repository, STALE};
use super::*;
use crate::modules::git::plumbing::common_dir;
use crate::modules::pty::PtyState;
use crate::modules::workspace_state::worker_host::Workers;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use worktree::{RemovalTarget, Usage};

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCard {
    pub id: Option<String>,
    pub name: Option<String>,
    pub path: String,
    pub branch: Option<String>,
    pub checkout: Option<worktree::WorktreeEntry>,
    pub agent: Option<String>,
    pub task_id: Option<u32>,
    pub base: Option<String>,
    pub destination: Option<String>,
    pub revision: Option<String>,
    pub reason: InventoryReason,
    pub in_use: bool,
    pub can_open: bool,
    pub can_forget: bool,
    pub review: Option<WorktreeRemoveReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<DiskUsage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cache_stores: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<CleanupReceipt>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TreeOperation {
    Open,
    Remove,
    Forget,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeRequest {
    pub operation: TreeOperation,
    pub id: Option<String>,
    pub path: String,
    pub branch: Option<String>,
    pub tip: Option<String>,
    pub revision: Option<String>,
    pub destination: Option<String>,
}

fn stale() -> GitError {
    GitError::command(
        STALE,
        "Checkout or task changed. Reload and review it again.",
    )
}

fn missing(path: &str) -> bool {
    matches!(Path::new(path).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn verified(entry: &worktree::WorktreeEntry, common: &Path) -> bool {
    let path = Path::new(&entry.path);
    !entry.is_main
        && !entry.bare
        && entry.exists
        && !entry.prunable
        && path
            .canonicalize()
            .is_ok_and(|p| to_canon(&p) == entry.path)
        && inventory::backlink(path, common).unwrap_or(false)
}

fn managed<'a>(
    task: &'a TaskRecord,
    a: &'a WorktreeAssignment,
    tip: &'a str,
    usage: Usage,
) -> RemovalTarget<'a> {
    RemovalTarget {
        branch: &task.branch,
        expected_tip: tip,
        initial_tip: Some(&a.base_commit),
        integration_ref: &a.integration_ref,
        publication: match a.publication {
            Publication::Local => worktree::Publication::LocalOnly,
            Publication::Unknown | Publication::Remote { .. } => worktree::Publication::Unknown,
        },
        created_by_tyller: false, // This confirmation keeps the branch.
        usage,
    }
}

fn joined(
    registry: &WorkspaceRegistry,
    root: &str,
    home: &Path,
    live: impl Fn(&WorktreeAssignment, &str) -> Option<u32>,
) -> Result<Vec<AssignmentRow>> {
    let mut rows = reconcile(registry, root, home, live)?;
    for task in list(registry, root, &WorkspaceEnv::Local, home)?
        .into_iter()
        .filter(|t| t.status != TaskStatus::Archived)
    {
        let reason = if missing(&task.path) {
            InventoryReason::MissingFolder
        } else if task.status != TaskStatus::Active {
            InventoryReason::InterruptedCreation
        } else {
            InventoryReason::Unclaimed
        };
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.checkout.as_ref().is_some_and(|c| c.path == task.path))
        {
            if row.task.is_some() {
                row.reason = InventoryReason::UnverifiedCheckout;
                continue;
            }
            row.reason =
                if row.checkout.as_ref().and_then(|e| e.branch.as_ref()) != Some(&task.branch) {
                    InventoryReason::MismatchedBranch
                } else {
                    reason
                };
            row.task = Some(task);
        } else {
            rows.push(AssignmentRow {
                task: Some(task),
                checkout: None,
                live_pty: None,
                orphan_path: None,
                size: None,
                cache_stores: vec![],
                reason: if reason == InventoryReason::Unclaimed {
                    InventoryReason::UnverifiedCheckout
                } else {
                    reason
                },
            });
        }
    }
    Ok(rows)
}

fn cards(
    app: &AppHandle,
    root: &str,
    space: &str,
    home: &Path,
) -> Result<Option<Vec<WorktreeCard>>> {
    let registry = app.state::<WorkspaceRegistry>();
    let workers = app.state::<Mutex<Workers>>();
    let ptys = app.state::<PtyState>();
    let Some(repo) = repository(&registry, root)? else {
        return Ok(None);
    };
    let common = common_dir(&repo)?;
    let mut rows = joined(&registry, root, home, |a, path| {
        workers.lock().ok()?.assignment_pty(&ptys, a, path)
    })?;
    rows.retain(|row| {
        row.task
            .as_ref()
            .and_then(|t| t.assignment.as_ref())
            .is_none_or(|a| a.space_id == space)
    });
    inventory::measure_rows(&registry, &mut rows);
    let preview = WorkspaceRegistry::default();
    preview.authorize(&repo.local_path)?;
    let mut cards = Vec::new();
    for row in rows {
        let task = row.task.as_ref();
        let a = task.and_then(|t| t.assignment.as_ref());
        let cleanup = a.and_then(|a| a.cleanup.as_ref());
        let entry = row.checkout.as_ref();
        let path = task
            .map(|t| t.path.clone())
            .or_else(|| entry.map(|e| e.path.clone()))
            .or(row.orphan_path.clone())
            .ok_or_else(stale)?;
        let absent = missing(&path);
        let revision = a.and_then(|a| {
            let guard = workers.lock().ok()?;
            if absent {
                guard.missing_record_revision(a, &path)
            } else {
                guard.released_revision(a, &path)
            }
        });
        let can_open = entry.is_some_and(|e| verified(e, &common));
        let mut reason = row.reason;
        if !can_open && row.orphan_path.is_none() && reason == InventoryReason::Unclaimed {
            reason = if missing(&path) {
                InventoryReason::MissingFolder
            } else {
                InventoryReason::UnverifiedCheckout
            };
        }
        if absent && task.is_some() {
            reason = InventoryReason::MissingFolder;
        }
        let usage = if can_open {
            worktree::host_usage(app, &path)
        } else {
            Usage::Unknown
        };
        let in_use = row.live_pty.is_some() || matches!(usage, Usage::LiveProcess | Usage::OpenTab);
        let review = (|| {
            let e = entry.filter(|_| can_open)?;
            preview
                .authorize_derived(Path::new(&path), &repo.local_path)
                .ok()?;
            let tip = e.head.as_deref()?;
            let manual = worktree::ManualRemoval {
                branch: e.branch.clone()?,
                expected_tip: tip.into(),
                integration_ref: String::new(),
            };
            let target = match (task, a) {
                (Some(t), Some(a)) => managed(t, a, tip, usage),
                _ => manual.target(&repo, usage),
            };
            let mut report = match task.filter(|_| a.is_none()) {
                Some(t) => preview_archive(&preview, t, &WorkspaceEnv::Local, target),
                None => worktree::inspect_removal(&preview, &repo, &path, &[], target),
            }
            .ok()?;
            // The card needs counts and reason codes, never filenames.
            report.ignored_files.clear();
            report.dirty_files.clear();
            Some(report)
        })();
        cards.push(WorktreeCard {
            id: task.map(|t| t.id.clone()),
            name: task.map(|t| t.name.clone()),
            branch: entry
                .and_then(|e| e.branch.clone())
                .or_else(|| task.map(|t| t.branch.clone())),
            agent: a.map(|a| a.initial_agent.clone()),
            task_id: a.map(|a| a.task_id),
            base: a.map(|a| a.base_commit.clone()),
            destination: a.map(|a| a.integration_ref.clone()),
            can_forget: task.is_some() && absent && !in_use && a.is_none_or(|_| revision.is_some()),
            size: row.size,
            cache_stores: row.cache_stores,
            history: cleanup.map(|c| c.history.clone()).unwrap_or_default(),
            run_id: a.map(|a| a.run_id.clone()),
            pinned: cleanup.filter(|c| !c.removing).map(|c| c.pinned),
            checkout: row.checkout,
            path,
            reason,
            in_use,
            revision,
            can_open,
            review,
        });
    }
    if !registry.is_authorized(&repo.local_path) {
        return Err(stale());
    }
    Ok(Some(cards))
}

/// `None` when the folder is not a Git repository, so nothing can be isolated.
#[tauri::command]
#[specta::specta]
pub async fn task_worktree_view(
    repo_root: String,
    space_id: String,
    app: AppHandle,
) -> std::result::Result<Option<Vec<WorktreeCard>>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let home = dirs::home_dir().ok_or("missing home directory")?;
        cards(&app, &repo_root, &space_id, &home).map_err(plain)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn matching_entry<'a>(
    rows: &'a [worktree::WorktreeEntry],
    req: &TreeRequest,
    common: &Path,
) -> Result<&'a worktree::WorktreeEntry> {
    rows.iter()
        .find(|e| {
            e.path == req.path && e.head == req.tip && e.branch == req.branch && verified(e, common)
        })
        .ok_or_else(stale)
}

fn check_revision(workers: &Workers, task: &TaskRecord, req: &TreeRequest) -> Result<()> {
    if let Some(a) = &task.assignment {
        let revision = match req.operation {
            TreeOperation::Forget => workers.missing_record_revision(a, &task.path),
            _ => workers.released_revision(a, &task.path),
        };
        if req.revision.is_none() || revision != req.revision {
            return Err(stale());
        }
    }
    Ok(())
}

fn apply(
    app: &AppHandle,
    registry: &WorkspaceRegistry,
    root: &str,
    space: &str,
    home: &Path,
    req: TreeRequest,
) -> Result<Option<WorktreeRemoveReport>> {
    let env = &WorkspaceEnv::Local;
    let repo = open(registry, root, env)?;
    let common = common_dir(&repo)?;
    let operation = lock_operation(&repo)?;
    let mut store = Store::open(home)?;
    let mut records = store
        .tasks()
        .iter()
        .filter(|t| t.path == req.path && t.status != TaskStatus::Archived);
    let task = records.next().cloned();
    if records.next().is_some()
        || task.as_ref().map(|t| &t.id) != req.id.as_ref()
        || task.as_ref().is_some_and(|t| {
            t.root != to_canon(&repo.local_path)
                || t.assignment.as_ref().is_some_and(|a| {
                    a.space_id != space || a.common_dir != to_canon(&common) || a.version != 1
                })
        })
    {
        return Err(stale());
    }
    let workers = app.state::<Mutex<Workers>>();
    if matches!(req.operation, TreeOperation::Forget) {
        let t = task.as_ref().ok_or_else(stale)?;
        let guard = workers.try_lock().map_err(|_| stale())?;
        check_revision(&guard, t, &req)?;
        if !registry.is_authorized(&repo.local_path)
            || !missing(&t.path)
            || req.branch.as_ref() != Some(&t.branch)
        {
            return Err(stale());
        }
        store.forget(&t.id)?;
        return Ok(None);
    }
    let entries = inventory::entries(&repo)?;
    let entry = matching_entry(&entries, &req, &common)?;
    let path = Path::new(&req.path);
    registry.authorize_derived(path, &repo.local_path)?;
    if matches!(req.operation, TreeOperation::Open) {
        return Ok(None);
    }
    let branch = req.branch.as_ref().ok_or_else(stale)?;
    let tip = req.tip.as_ref().ok_or_else(stale)?;
    let destination = req.destination.as_ref().ok_or_else(stale)?;
    if let Some(t) = &task {
        if t.status != TaskStatus::Active || t.branch != *branch {
            return Err(stale());
        }
        if let Some(a) = &t.assignment {
            if a.cleanup.as_ref().is_some_and(|c| {
                c.pinned
                    || c.removing
                    || cleanup::registration(path).as_ref().ok() != Some(&c.registration)
            }) || a.stage != AssignmentStage::Bound
                || a.integration_ref != *destination
                || inventory::classify(t, a, &common, Some(entry)) != InventoryReason::ExactMatch
            {
                return Err(stale());
            }
            let active = open_worktree(registry, &req.path, env)?;
            let lock = lock_for_repo(&active);
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let target = managed(t, a, tip, worktree::host_usage(app, &req.path));
            let mut held = None;
            let report = worktree::remove_locked(
                registry,
                &repo,
                &req.path,
                worktree::RemoveLimits::default(),
                target,
                || {
                    let usage = worktree::host_usage(app, &req.path);
                    let Ok(guard) = workers.try_lock() else {
                        return Usage::Unknown;
                    };
                    if check_revision(&guard, t, &req).is_err() {
                        return Usage::Unknown;
                    }
                    held = Some(guard);
                    usage
                },
            )?;
            if a.cleanup.is_some() {
                let mut next = t.clone();
                let state = next
                    .assignment
                    .as_mut()
                    .and_then(|a| a.cleanup.as_mut())
                    .ok_or_else(stale)?;
                state.history.push(CleanupReceipt {
                    at: crate::modules::agent_state::now_ms(),
                    run_id: a.run_id.clone(),
                    tip: tip.clone(),
                    removed: report.removed,
                    branch_kept: true,
                    reason: if report.removed {
                        "Removed manually. Branch kept.".into()
                    } else {
                        cleanup::reason(&report)
                    },
                });
                if report.removed {
                    next.status = TaskStatus::Archived;
                }
                store.put(next)?;
            } else if report.removed {
                store.forget(&t.id)?;
            }
            return Ok(Some(report));
        }
    }
    drop(store);
    drop(operation);
    let manual = worktree::ManualRemoval {
        branch: branch.clone(),
        expected_tip: tip.clone(),
        integration_ref: destination.clone(),
    };
    let report = if let Some(t) = task {
        archive_verified(registry, root, &t.id, env, home, |record| {
            if record.path != req.path || record.branch != *branch {
                return Err(stale());
            }
            Ok(Some(
                manual.target(&repo, worktree::host_usage(app, &req.path)),
            ))
        })?
        .removal
    } else {
        worktree::remove_manual(
            registry,
            root,
            &req.path,
            env,
            &manual,
            worktree::RemoveLimits::default(),
            || manual.manual_usage(app, &req.path),
        )?
    };
    Ok(Some(report))
}

#[tauri::command]
#[specta::specta]
pub async fn task_worktree_action(
    repo_root: String,
    space_id: String,
    request: TreeRequest,
    app: AppHandle,
) -> std::result::Result<Option<WorktreeRemoveReport>, String> {
    super::super::commands::mutation(
        app.clone(),
        repo_root,
        None,
        None,
        move |registry, root, _| {
            let home = dirs::home_dir().ok_or("missing home directory")?;
            let changed = !matches!(request.operation, TreeOperation::Open);
            let report =
                apply(&app, registry, root, &space_id, &home, request).map_err(String::from)?;
            if changed {
                let _ = app.emit("tyller:worktree-changed", ());
                crate::modules::workspace_state::worker_host::cleanup::schedule(&app);
            }
            Ok(report)
        },
    )
    .await
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;

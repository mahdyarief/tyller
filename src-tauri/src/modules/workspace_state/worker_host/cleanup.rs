//! A bounded, event-driven queue. The coordinator cannot request deletion.
//! Host history, current grants and Git must independently agree.
use super::*;
use crate::modules::git::{
    errors::GitError,
    task_worktree::{cleanup as git, CleanupReceipt, TaskRecord, WorktreeAssignment},
    worktree::{self, Usage},
};
use tauri::{Emitter, Listener};
use tokio::sync::mpsc;

struct Queue(mpsc::Sender<()>);

pub(crate) fn schedule(app: &AppHandle) {
    if let Some(q) = app.try_state::<Queue>() {
        let _ = q.0.try_send(());
    }
}

pub(crate) fn start(app: &AppHandle) {
    let (tx, mut rx) = mpsc::channel(1);
    if !app.manage(Queue(tx.clone())) {
        return;
    }
    for event in ["tyller:git-changed", "tyller:worktree-setting"] {
        let tx = tx.clone();
        app.listen(event, move |_| {
            let _ = tx.try_send(());
        });
    }
    let mut workspace = app.state::<WorkspaceService>().subscribe_invalidation();
    let mut pty = app.state::<PtyState>().subscribe_invalidation();
    let app = app.clone();
    schedule(&app);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                item=rx.recv()=>if item.is_none(){break;},
                change=workspace.changed()=>if change.is_err(){break;},
                change=pty.changed()=>if change.is_err(){break;},
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
            let _ = rx.try_recv();
            let app = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || scan(&app)).await;
        }
    });
}

/// The branch can still be needed after the task was closed.
fn awaited(a: &WorktreeAssignment) -> Option<&'static str> {
    super::super::coordinator_bot::pull_open(&a.space_id, a.task_id)
        .then_some("Its pull request was open when last read.")
}

fn hold(
    host: &Workers,
    a: &WorktreeAssignment,
    path: &str,
    root: &str,
    branch: &str,
) -> Option<&'static str> {
    let space = &a.space_id;
    let Some(task) = host.tasklists.task(space, a.task_id) else {
        return Some("Task history is unavailable.");
    };
    if task.proposed
        || host
            .coordinators
            .get(space)
            .is_some_and(|c| c.proposes(a.task_id, clock()))
        || host.tickets.values().any(|t| {
            t.space == *space
                && matches!(t.state, TicketState::Pending | TicketState::InFlight)
                && t.placements
                    .iter()
                    .any(|p| p.path() == path || p.summary("review").task == Some(a.task_id))
        })
    {
        return Some("Another assignment is pending.");
    }
    if !task.status.is_closed() {
        return Some("The task is still open.");
    }
    if task.current_run() != Some(&a.run_id) || host.tasklists.is_blocked(space) {
        return Some("The current task run could not be confirmed.");
    }
    if task.runs.iter().any(|id| host.live.contains_key(id)) {
        return Some("A worker is still attached.");
    }
    let finished = host.tasks.finished(space);
    if finished.iter().any(|f| {
        f.artifact.is_some()
            && (task.runs.contains(&f.task_id)
                || f.checkout.as_ref().is_some_and(|c| c.path == path))
    }) {
        return Some("A report still uses a file here.");
    }
    let Some(run) = finished.iter().find(|r| r.task_id == a.run_id) else {
        return Some("Process exit is unknown.");
    };
    if run.state == "failed" || run.state == "unknown" {
        return Some("Review the failed or interrupted worker.");
    }
    let Some(checkout) = &run.checkout else {
        return Some("No recorded checkout.");
    };
    if checkout.task != Some(task.id)
        || checkout.path != path
        || checkout.root != root
        || checkout.branch.as_deref() != Some(branch)
        || checkout.base.as_ref() != Some(&a.base_commit)
        || checkout.integration_ref.as_ref() != Some(&a.integration_ref)
    {
        return Some("The recorded checkout changed.");
    }
    if !checkout.exited && !host.past(&a.run_id).is_some_and(|p| p.talk.ended()) {
        return Some("Process exit is unknown.");
    }
    None
}

fn local(s: &Session, space: &str, root: &str) -> bool {
    !s.model.is_remote_preserved(space)
        && s.model.spaces().iter().any(|sp| {
            sp.meta.id == space && sp.meta.env.is_local() && sp.meta.root.as_deref() == Some(root)
        })
}

fn inspect(app: &AppHandle, home: &Path, task: &TaskRecord) -> Option<CleanupReceipt> {
    let a = task.assignment.as_ref()?;
    let space = &a.space_id;
    let registry = app.state::<workspace::WorkspaceRegistry>();
    if !registry.is_authorized(Path::new(&task.root)) {
        return None;
    }
    let state = app.state::<Mutex<Workers>>();
    let service = app.state::<WorkspaceService>();
    let settings = app.state::<SettingsStore>();
    let pending = service
        .with_session(|s| {
            if !local(s, space, &task.root) {
                return Err("other Space".into());
            }
            let mut host = state.lock().map_err(|_| "workers unavailable")?;
            host.tasks.ensure(
                space,
                super::super::team_store::tasks_path(&s.path, space, &task.root)?,
            );
            host.ensure_tasklist(
                space,
                super::super::task_list::tasklist_path(&s.path, space, &task.root)?,
            );
            Ok(awaited(a).or_else(|| hold(&host, a, &task.path, &task.root, &task.branch)))
        })
        .ok()?;
    if let Some(last) = a.cleanup.as_ref()?.history.last().filter(|h| h.removed) {
        return Some(last.clone());
    }
    let enabled = settings.read_settings(|s| s.auto_remove_worker_worktrees);
    let usage = if enabled && pending.is_none() {
        worktree::host_usage(app, &task.path)
    } else {
        Usage::Unknown
    };
    let evidence = git::Evidence {
        enabled,
        hold: pending,
        usage,
    };
    git::inspect(&registry, home, task, evidence, clock(), |remove| {
        let stale = || GitError::command("worker cleanup", "host changed");
        let tabs = service.subscribe_invalidation();
        let shells = app.state::<PtyState>().subscribe_invalidation();
        if !matches!(worktree::host_usage(app, &task.path), Usage::Released) {
            return Err(stale());
        }
        // Match approval's lock order. The slow preview and remote checks have
        // already finished. No assignment, tab or setting change may intervene.
        let slot = service.0.session.try_lock().map_err(|_| stale())?;
        let host = state.try_lock().map_err(|_| stale())?;
        if !slot.as_ref().is_some_and(|s| local(s, space, &task.root))
            || awaited(a)
                .or_else(|| hold(&host, a, &task.path, &task.root, &task.branch))
                .is_some()
            || tabs.has_changed().unwrap_or(true)
            || shells.has_changed().unwrap_or(true)
        {
            return Err(stale());
        }
        settings.read_settings(|s| {
            if s.auto_remove_worker_worktrees {
                remove()
            } else {
                Err(stale())
            }
        })
    })
    .ok()
}

fn scan(app: &AppHandle) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let Ok(tasks) = git::records(&home) else {
        return;
    };
    let state = app.state::<Mutex<Workers>>();
    let mut changed = false;
    for task in tasks {
        let Some(a) = task.assignment.as_ref() else {
            continue;
        };
        let Some(receipt) = inspect(app, &home, &task) else {
            continue;
        };
        let Ok(mut host) = state.lock() else {
            return;
        };
        let mut updated = false;
        let mut apply = |summary: &mut placement::Summary| {
            let pin = a
                .cleanup
                .as_ref()
                .filter(|c| !c.removing && !receipt.removed)
                .map(|c| placement::Pin {
                    id: task.id.clone(),
                    run_id: a.run_id.clone(),
                    pinned: c.pinned,
                });
            if summary.path != task.path
                || (summary.history.last() == Some(&receipt) && summary.pin == pin)
            {
                return;
            }
            summary.pin = pin;
            summary.history = a
                .cleanup
                .as_ref()
                .map(|s| s.history.clone())
                .unwrap_or_default();
            if summary.history.last() != Some(&receipt) {
                summary.history.push(receipt.clone());
            }
            if receipt.removed {
                summary.state = "removed".into();
            }
            updated = true;
        };
        if let Some(summary) = host
            .live
            .get_mut(&a.run_id)
            .and_then(|r| r.talk.checkout.as_mut())
        {
            apply(summary);
        }
        if let Some(summary) = host
            .tasks
            .finished
            .get_mut(&a.space_id)
            .and_then(|v| v.iter_mut().find(|t| t.task_id == a.run_id))
            .and_then(|t| t.checkout.as_mut())
        {
            apply(summary);
        }
        if updated {
            host.tasks.touch(&a.space_id);
            changed = true;
        }
        if a.cleanup.as_ref().and_then(|s| s.history.last()) != Some(&receipt) {
            let _ = app.emit("tyller:worktree-changed", ());
        }
    }
    if changed {
        tasks::flush_tasks(state.inner());
        panel_topic::sync(app, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::git::task_worktree::{AssignmentStage, Publication};

    #[test]
    fn a_report_is_not_release_and_a_saved_attachment_survives_closure() {
        let mut host = Workers::default();
        let id = host
            .tasklists
            .start_run("s", None, "run", "parser", true, 1)
            .unwrap();
        let a = WorktreeAssignment {
            version: 1,
            space_id: "s".into(),
            task_id: id,
            owner: "host".into(),
            initial_agent: "agent".into(),
            common_dir: "/project/.git".into(),
            base_commit: "abc".into(),
            expected_tip: "abc".into(),
            integration_ref: "refs/heads/main".into(),
            publication: Publication::Local,
            created_by_tyller: true,
            run_id: "run".into(),
            stage: AssignmentStage::Bound,
            cleanup: None,
        };
        let mut run = super::super::tests::live("s");
        run.talk.checkout=Some(serde_json::from_value(json!({"root":"/project","task":id,"path":"/tree","branch":"tyller/parser","base":"abc","integrationRef":"refs/heads/main","dirty":false,"state":"bound"})).unwrap());
        run.set_report_state("done", None, Some("done"));
        host.live.insert("run".into(), run);
        assert_eq!(
            hold(&host, &a, "/tree", "/project", "tyller/parser"),
            Some("The task is still open.")
        );
        let revision = host.tasklists.task("s", id).unwrap().revision;
        host.tasklists
            .update_person(
                "s",
                id,
                revision,
                task_list::Change {
                    status: Some(task_list::Status::Done),
                    ..Default::default()
                },
                2,
            )
            .unwrap();
        assert_eq!(
            hold(&host, &a, "/tree", "/project", "tyller/parser"),
            Some("A worker is still attached.")
        );
        let run = host.live.remove("run").unwrap();
        let mut finished = tasks::Task::finished("run", &run, "done", 3);
        finished.checkout.as_mut().unwrap().exited = false;
        host.tasks.finish("s", finished);
        assert_eq!(
            hold(&host, &a, "/tree", "/project", "tyller/parser"),
            Some("Process exit is unknown.")
        );
        let finished = &mut host.tasks.finished.get_mut("s").unwrap()[0];
        finished.checkout.as_mut().unwrap().exited = true;
        finished.artifact = Some("result.md".into());
        assert_eq!(
            hold(&host, &a, "/tree", "/project", "tyller/parser"),
            Some("A report still uses a file here.")
        );
        host.tasks.finished.get_mut("s").unwrap()[0].artifact = None;
        assert_eq!(hold(&host, &a, "/tree", "/project", "tyller/parser"), None);
    }

    #[test]
    fn host_setting_defaults_on_and_can_be_disabled() {
        let mut settings = tyller_state::settings::Settings::default();
        assert!(settings.auto_remove_worker_worktrees);
        settings
            .apply_patch(
                json!({"autoRemoveWorkerWorktrees":false})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        assert!(!settings.auto_remove_worker_worktrees);
    }
}

//! The saved leaf owns reconnection and CLI resume. Never submit the old brief.
use super::*;
use crate::modules::agent_resume;
use task_list::Status;
use tyller_state::settings::Settings;
use tyller_state::workspace::PaneNode;

/// Check the saved run at fresh spawn, before applying worker permissions.
pub(crate) fn worker_pane(service: &WorkspaceService, tab: u32, leaf: u32, agent: &str) -> bool {
    service
        .with_session(|s| {
            let Some((term, space)) = terminal_leaf(&s.model, tab, leaf) else {
                return Ok(false);
            };
            if term.private {
                return Ok(false);
            }
            let (_, root) = usage::local_root(&s.model, &space.id)?;
            let path = team_store::tasks_path(&s.path, &space.id, &root)?;
            Ok(tasks::read(&path).iter().any(|r| {
                r.state == "running"
                    && r.provider == agent
                    && r.pane.is_some_and(|(t, l, _)| t == tab && l == leaf)
            }))
        })
        .unwrap_or(false)
}

fn pane(node: &PaneNode, id: u32) -> Option<&PaneNode> {
    match node {
        PaneNode::Leaf { id: leaf, .. } => (*leaf == id).then_some(node),
        PaneNode::Split { children, .. } => children.iter().find_map(|c| pane(c, id)),
    }
}

fn outcome(node: Option<&PaneNode>, attached: bool, settings: &Settings) -> (Status, &'static str) {
    let Some(PaneNode::Leaf {
        session, pty_id, ..
    }) = node
    else {
        return (
            Status::NeedsYou,
            "Worker tab unavailable. Check the task history before starting another worker.",
        );
    };
    if attached {
        return (
            Status::Waiting,
            "Worker terminal reconnected. Check its progress in the tab.",
        );
    }
    if pty_id.is_some() {
        return (
            Status::NeedsYou,
            "Could not reach the worker terminal. Retry connecting in its tab.",
        );
    }
    if !settings.terminal_resume_agents {
        return (
            Status::NeedsYou,
            "Agent resume is off. Open the worker tab and review the task.",
        );
    }
    if session
        .as_ref()
        .and_then(|r| agent_resume::resume_line_for_role(r, settings, "local", true))
        .is_some()
    {
        (Status::Waiting,"Open the worker tab to resume its conversation. Check the last action before continuing.")
    } else {
        (Status::NeedsYou,"No resumable worker conversation. Check the last action before assigning the task again.")
    }
}

impl Workers {
    /// Names the tab of a worker lost in a restart while it is still open, so
    /// that its task can lead there.
    pub(super) fn show_lost_tabs(&self, model: &Workspace, space: &str, response: &mut Value) {
        for row in response["finished"].as_array_mut().into_iter().flatten() {
            let lost = self
                .tasks
                .finished(space)
                .iter()
                .find(|t| t.state == "unknown" && row["taskId"] == t.task_id.as_str());
            if let Some((tab, leaf, _)) = lost.and_then(|t| t.pane) {
                if terminal_leaf(model, tab, leaf)
                    .is_some_and(|(term, owner)| !term.private && owner.id == space)
                {
                    row["tabId"] = json!(tab);
                }
            }
        }
    }
}

/// A worker that is gone needs a decision, like one that exits while Tyller runs.
fn event(name: &str, status: Status, note: &str) -> String {
    match status {
        Status::NeedsYou => format!("{name} · exited · {note}"),
        _ => note.into(),
    }
}

pub(in super::super) fn recover_terminals(app: &AppHandle, attached: &HashSet<u32>) {
    let settings = app.state::<SettingsStore>().read_settings(Clone::clone);
    let _ = app.state::<WorkspaceService>().with_session(|s| {
        for space in s.model.spaces() {
            let id = &space.meta.id;
            let Ok((meta, root)) = usage::local_root(&s.model, id) else {
                continue;
            };
            let Ok(path) = team_store::tasks_path(&s.path, id, &root) else {
                continue;
            };
            if !path.is_file() {
                continue;
            }
            let runs = tasks::read(&path);
            if !runs.iter().any(|r| r.state == "running") {
                continue;
            }
            let Ok(list_path) = task_list::tasklist_path(&s.path, id, &root) else {
                continue;
            };
            let Ok(mut list) = task_list::load(&list_path) else {
                continue;
            };
            let mut inbox = coordinator_bot::events::Inbox::default();
            let owner = Owner::Bot(
                coordinator_bot::SpaceKey {
                    id: id.clone(),
                    root,
                },
                u64::from(meta.orchestration.unwrap_or_default().activation_epoch),
            );
            let mut changed = false;
            for task in &mut list.tasks {
                if task.status != Status::InProgress
                    || task.pending()
                    || task.decision.as_ref().is_some_and(|d| d.answer.is_some())
                {
                    continue;
                }
                let Some(run) = runs
                    .iter()
                    .find(|r| r.state == "running" && task.runs.last() == Some(&r.task_id))
                else {
                    continue;
                };
                let leaf = run.pane.and_then(|(tab, leaf, _)| {
                    let (term, owner) = terminal_leaf(&s.model, tab, leaf)?;
                    if term.private || owner.id != *id {
                        return None;
                    }
                    pane(&term.tree, leaf)
                });
                let connected = run.pane.is_some_and(|(_, _, pty)| {
                    attached.contains(&pty)
                        && matches!(leaf,Some(PaneNode::Leaf{pty_id:Some(p),..}) if *p==pty)
                });
                let (status, note) = outcome(leaf, connected, &settings);
                task.status = status;
                task.note = note.into();
                task.set_by = task_list::SetBy::Tyller;
                task.revision = task.revision.saturating_add(1);
                task.updated_at = clock();
                inbox.push(
                    &run.task_id,
                    Some(task.id),
                    event(&run.tab_name, status, note),
                );
                changed = true;
            }
            if !changed {
                continue;
            }
            let Ok(bytes) = task_list::encode_list(&list) else {
                continue;
            };
            if crate::modules::fs::file::write_atomic(&list_path, &bytes).is_err() {
                continue;
            }
            if let Some(batch) = inbox.take(&s.path, &owner) {
                if let Owner::Bot(key, _) = &owner {
                    if coordinator_bot::journal::directory(&s.path, key).is_ok_and(|d| d.is_dir()) {
                        let _ = coordinator_bot::journal::open(&s.path, key)
                            .and_then(|mut j| batch.append(&mut *j));
                    }
                }
            }
        }
        Ok(())
    });
}

#[test]
fn reconnect_never_requires_a_second_prompt() {
    let mut enabled = Settings::default();
    enabled.terminal_resume_agents = true;
    let mut disabled = enabled.clone();
    disabled.terminal_resume_agents = false;
    let mut leaf = PaneNode::leaf(1, None);
    assert_eq!(outcome(Some(&leaf), true, &disabled).0, Status::Waiting);
    assert_eq!(outcome(None, false, &enabled).0, Status::NeedsYou);
    assert_eq!(outcome(Some(&leaf), false, &enabled).0, Status::NeedsYou);
    if let PaneNode::Leaf { session, .. } = &mut leaf {
        *session = Some(tyller_state::workspace::AgentSessionRef {
            agent: "codex".into(),
            session_id: "abc-123".into(),
        });
    }
    assert_eq!(outcome(Some(&leaf), false, &enabled).0, Status::Waiting);
    assert_eq!(outcome(Some(&leaf), false, &disabled).0, Status::NeedsYou);
}

#[test]
fn a_lost_worker_is_reported_as_exited_and_a_resumable_one_is_not() {
    let lost = event("oak", Status::NeedsYou, "Worker tab unavailable.");
    assert_eq!(lost.split(" · ").nth(1), Some("exited"));
    assert_eq!(
        event("oak", Status::Waiting, "Reconnected."),
        "Reconnected."
    );
}

#[test]
fn only_a_lost_worker_whose_tab_is_still_open_names_it() {
    use tyller_state::workspace::{TabKind, WorkspaceCommand};
    let mut model = Workspace::new();
    let (name, root, env) = ("A".into(), None, Default::default());
    model
        .apply(WorkspaceCommand::CreateSpace { name, root, env }, 1.)
        .unwrap();
    let space = model.active_id().unwrap().to_owned();
    let open = model.spaces().iter().find(|s| s.meta.id == space).unwrap();
    let (tab, leaf) = open
        .tabs
        .iter()
        .find_map(|t| match &t.kind {
            TabKind::Terminal(term) => Some((t.id, term.tree.leaf_ids()[0])),
            _ => None,
        })
        .unwrap();
    let entry = |id: &str, state: &str, tab: u32| {
        json!({"pane": [tab, leaf, 9], "taskId": id, "title": id, "tabName": id,
            "provider": "codex", "state": state, "startedAt": 1, "endedAt": 2})
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.json");
    let saved = json!({"tasks": [entry("lost", "running", tab),
        entry("closed", "running", tab + 100), entry("done", "done", tab)]});
    std::fs::write(&path, saved.to_string()).unwrap();
    let mut host = Workers::default();
    host.tasks.ensure(&space, path);
    let rows = |space: &str| {
        let ids = ["lost", "closed", "done"].map(|id| json!({"taskId": id}));
        let mut response = json!({ "finished": ids });
        host.show_lost_tabs(&model, space, &mut response);
        [0, 1, 2].map(|i| response["finished"][i]["tabId"].as_u64())
    };
    assert_eq!(rows(&space), [Some(u64::from(tab)), None, None]);
    assert_eq!(rows("other"), [None, None, None]);
}

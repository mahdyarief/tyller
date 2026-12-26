//! Local-only usage dashboard host: private per-workspace ledger next to the
//! team store, bound to live terminal session refs and worker runs.
use super::worker_host::{Caller, Workers};
use super::{workspace_app, WorkspaceService};
use crate::modules::agent_usage::{execute_at as run_ledger, Binding};
use crate::modules::fs;
use crate::modules::web_remote::WebRemoteState;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Webview};
use tyller_state::workspace::{AgentSessionRef, PaneNode, SpaceMeta, TabKind, Workspace};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    space_id: String,
    action: Action,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Action {
    Read,
    /// The recorded rows alone, for a panel that stays open.
    Follow,
    Refresh,
    Enable,
    Disable,
    Clear,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Read => "read",
            Action::Follow => "follow",
            Action::Refresh => "refresh",
            Action::Enable => "enable",
            Action::Disable => "disable",
            Action::Clear => "clear",
        }
    }

    fn needs_full_access(self) -> bool {
        matches!(self, Action::Enable | Action::Disable | Action::Clear)
    }
}

#[derive(Debug)]
struct Auth {
    show_quota: bool,
}

struct Plan {
    path: PathBuf,
    root: PathBuf,
    bindings: Vec<Binding>,
    show_quota: bool,
    at: u64,
}

fn parse_request(input: Value) -> Result<Request, String> {
    let request: Request = serde_json::from_value(input).map_err(|_| "invalid_request")?;
    if request.space_id.trim().is_empty() {
        return Err("invalid_request".into());
    }
    Ok(request)
}

/// Desktop callers must own the space's window; browsers need the per-device
/// `usage_read` grant, and ledger writes also need full access. Quota
/// visibility is separate (`usage_quota`) and always on for desktop.
fn authorize<R: tauri::Runtime>(
    app: &AppHandle<R>,
    caller: &Caller,
    meta: &SpaceMeta,
    action: Action,
) -> Result<Auth, String> {
    match caller {
        Caller::Desktop(label) => {
            if meta.window() != label {
                return Err("wrong workspace window".into());
            }
            Ok(Auth { show_quota: true })
        }
        Caller::Browser(scope) => {
            if !scope.space_ids.contains(&meta.id) {
                return Err("not granted".into());
            }
            let devices = app.state::<WebRemoteState>().devices();
            if action.needs_full_access() && !devices.is_full(&scope.device_id, scope.grant_epoch) {
                return Err("permission denied".into());
            }
            let grant = devices
                .orchestration_grant(&scope.device_id, scope.grant_epoch, &meta.id)
                .filter(|g| g.usage_read)
                .ok_or("usage permission required")?;
            Ok(Auth {
                show_quota: grant.usage_quota,
            })
        }
    }
}

fn local_root<'a>(model: &'a Workspace, space_id: &str) -> Result<(&'a SpaceMeta, String), String> {
    let meta = &model
        .spaces()
        .iter()
        .find(|space| space.meta.id == space_id)
        .ok_or("unknown workspace")?
        .meta;
    if !meta.env.is_local() || model.is_remote_preserved(&meta.id) {
        return Err("local workspace root required".into());
    }
    let root = meta
        .root
        .as_deref()
        .filter(|root| !root.is_empty() && Path::new(root).is_absolute())
        .ok_or("local workspace root required")?
        .to_string();
    Ok((meta, root))
}

pub(super) fn ledger_path(workspace: &Path, space_id: &str, root: &str) -> Result<PathBuf, String> {
    let key = super::worker_request::fingerprint((space_id, root))?;
    Ok(workspace.with_file_name(format!("usage-{key}.json")))
}

type Occurrence = (String, Binding);

fn leaf_binding(node: &PaneNode) -> Option<(Option<u32>, Binding)> {
    let PaneNode::Leaf {
        pty_id,
        session: Some(session),
        host_id,
        pane_id,
        ..
    } = node
    else {
        return None;
    };
    let provider = session.agent.trim().to_ascii_lowercase();
    let session = session.session_id.trim().to_string();
    (!provider.is_empty() && !session.is_empty()).then(|| {
        (
            *pty_id,
            Binding {
                provider,
                session,
                worker: None,
                worker_name: None,
                host: host_id.as_ref().map(|h| h.as_str().to_string()),
                pane: pane_id.as_ref().map(|p| p.as_str().to_string()),
                shared: false,
            },
        )
    })
}

fn each_leaf(node: &PaneNode, visit: &mut dyn FnMut(&PaneNode)) {
    match node {
        PaneNode::Leaf { .. } => visit(node),
        PaneNode::Split { children, .. } => {
            children.iter().for_each(|child| each_leaf(child, visit))
        }
    }
}

fn collect_leaf_bindings(
    node: &PaneNode,
    space_id: &str,
    run: &dyn Fn(&str, u32) -> Option<String>,
    out: &mut Vec<Occurrence>,
) {
    each_leaf(node, &mut |leaf| {
        let Some((Some(pty), mut binding)) = leaf_binding(leaf) else {
            return;
        };
        binding.worker = run(space_id, pty);
        let duplicate = out.iter().any(|(space, other)| {
            space == space_id && same_session(other, &binding) && other.worker == binding.worker
        });
        if !duplicate {
            out.push((space_id.to_string(), binding));
        }
    });
}

fn same_session(a: &Binding, b: &Binding) -> bool {
    a.provider == b.provider && a.session == b.session
}

fn collect_occurrences(model: &Workspace, workers: &Workers) -> Vec<Occurrence> {
    let run = |space: &str, pty: u32| workers.run_for_pty(space, pty);
    let mut out = Vec::new();
    for space in model.spaces() {
        for tab in &space.tabs {
            if let TabKind::Terminal(terminal) = &tab.kind {
                collect_leaf_bindings(&terminal.tree, &space.meta.id, &run, &mut out);
            }
        }
    }
    out
}

/// Same session bound in another space or to another worker cannot be
/// attributed without guessing.
fn ambiguous(all: &[Occurrence], space_id: &str, binding: &Binding) -> bool {
    all.iter().any(|(space, other)| {
        same_session(other, binding) && (space != space_id || other.worker != binding.worker)
    })
}

/// Every session the space holds; one that is ambiguous is marked shared.
fn bindings_for(all: &[Occurrence], space_id: &str) -> Vec<Binding> {
    all.iter()
        .filter(|(space, _)| space == space_id)
        .map(|(_, binding)| Binding {
            shared: ambiguous(all, space_id, binding),
            ..binding.clone()
        })
        .collect()
}

fn collect_bindings(model: &Workspace, space_id: &str, workers: &Workers) -> Vec<Binding> {
    let all = collect_occurrences(model, workers);
    let mut bindings = bindings_for(&all, space_id);
    for binding in &mut bindings {
        binding.worker_name = binding
            .worker
            .as_deref()
            .and_then(|run| workers.run_name(run));
    }
    // After a host restart a pane keeps its session before it is opened again.
    // The space still holds it, unless it already runs somewhere else.
    let trees = model
        .spaces()
        .iter()
        .filter(|space| space.meta.id == space_id);
    for tab in trees.flat_map(|space| &space.tabs) {
        let TabKind::Terminal(terminal) = &tab.kind else {
            continue;
        };
        each_leaf(&terminal.tree, &mut |leaf| {
            if let Some((None, binding)) = leaf_binding(leaf) {
                if !bindings.iter().any(|b| same_session(b, &binding)) {
                    let shared = all.iter().any(|(_, other)| same_session(other, &binding));
                    bindings.push(Binding { shared, ..binding });
                }
            }
        });
    }
    bindings
}

fn ending_leaf(node: &PaneNode, pty_id: u32) -> Option<Binding> {
    let mut found = None;
    each_leaf(node, &mut |leaf| {
        if let Some((Some(pty), binding)) = leaf_binding(leaf) {
            if pty == pty_id && found.is_none() {
                found = Some(binding);
            }
        }
    });
    found
}

#[cfg(test)]
fn ending_leaf_session(node: &PaneNode, pty_id: u32) -> Option<(String, String)> {
    ending_leaf(node, pty_id).map(|binding| (binding.provider, binding.session))
}

/// One leaf change to record in a space's ledger, stamped when it happened.
pub(super) struct LeafChange {
    path: PathBuf,
    root: PathBuf,
    binding: Binding,
    action: &'static str,
    at: u64,
}

/// The change for every local space that holds this leaf. A session that is
/// also live elsewhere cannot be attributed: it gets `shared`, or nothing.
fn leaf_changes(
    model: &Workspace,
    workspace_path: &Path,
    pty_id: u32,
    workers: &Workers,
    at: u64,
    action: &'static str,
    shared: Option<&'static str>,
) -> Vec<LeafChange> {
    let all = collect_occurrences(model, workers);
    let mut changes = Vec::new();
    for space in model.spaces() {
        let space_id = &space.meta.id;
        let Some(leaf) = space.tabs.iter().find_map(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => ending_leaf(&terminal.tree, pty_id),
            _ => None,
        }) else {
            continue;
        };
        let Ok((_, root)) = local_root(model, space_id) else {
            continue;
        };
        let Ok(path) = ledger_path(workspace_path, space_id, &root) else {
            continue;
        };
        let worker = workers.run_for_pty(space_id, pty_id);
        let worker_name = worker.as_deref().and_then(|run| workers.run_name(run));
        let binding = Binding {
            worker,
            worker_name,
            ..leaf
        };
        let action = if ambiguous(&all, space_id, &binding) {
            shared
        } else {
            Some(action)
        };
        if let Some(action) = action {
            changes.push(LeafChange {
                path,
                root: PathBuf::from(root),
                binding,
                action,
                at,
            });
        }
    }
    changes
}

/// Store the leaf's session and return the ledger changes it causes: the old
/// session finishes, then the new one binds. None when no leaf has this pty.
pub(super) fn replace_leaf_session(
    model: &mut Workspace,
    workspace_path: &Path,
    pty_id: u32,
    value: Option<AgentSessionRef>,
    workers: &Workers,
    at: u64,
) -> Option<Vec<LeafChange>> {
    let identity = |session: &Option<AgentSessionRef>| {
        session.as_ref().map(|s| {
            (
                s.agent.trim().to_ascii_lowercase(),
                s.session_id.trim().to_string(),
            )
        })
    };
    let same = identity(&super::leaf_ref_in(model, pty_id)) == identity(&value);
    let mut changes = if same {
        Vec::new()
    } else {
        leaf_changes(
            model,
            workspace_path,
            pty_id,
            workers,
            at,
            "finish",
            Some("drop"),
        )
    };
    if !super::set_leaf_session_in(model, pty_id, value) {
        return None;
    }
    let action = if same { "rebind" } else { "bind" };
    let bound = leaf_changes(model, workspace_path, pty_id, workers, at, action, None);
    if action == "bind" {
        // A pane lost without a finish leaves its window open. Another space that
        // still has one gives the session up, or both would count what follows.
        for change in &bound {
            for space in model.spaces() {
                let Some((path, root)) = local_root(model, &space.meta.id)
                    .and_then(|(_, root)| {
                        Ok((ledger_path(workspace_path, &space.meta.id, &root)?, root))
                    })
                    .ok()
                    .filter(|(path, _)| *path != change.path && path.exists())
                else {
                    continue;
                };
                changes.push(LeafChange {
                    path,
                    root: PathBuf::from(root),
                    binding: Binding {
                        worker: None,
                        worker_name: None,
                        host: None,
                        pane: None,
                        ..change.binding.clone()
                    },
                    action: "release",
                    at,
                });
            }
        }
    }
    changes.extend(bound);
    Some(changes)
}

fn should_finish(path: &Path) -> bool {
    crate::modules::agent_usage::is_enabled(path)
}

/// Record leaf changes in the background, skipping spaces with usage off.
pub(super) fn record_changes(mut changes: Vec<LeafChange>) {
    changes.retain(|change| should_finish(&change.path));
    if changes.is_empty() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let _ = fs::blocking(move || {
            for c in changes {
                if let Err(e) = run_ledger(&c.path, &c.root, vec![c.binding], c.action, false, c.at)
                {
                    log::warn!("usage {} not recorded: {e}", c.action);
                }
            }
            Ok(())
        })
        .await;
    });
}

/// Time of a leaf change in the ledger's clock. Never repeats, so two changes
/// in one millisecond keep their order. Call it under the session lock.
pub(super) fn change_time() -> u64 {
    static LAST: Mutex<u64> = Mutex::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = now.max(*last + 1);
    *last
}

fn execute_request<R: tauri::Runtime>(
    app: &AppHandle<R>,
    caller: &Caller,
    request: &Request,
) -> Result<Value, String> {
    let service = app.state::<WorkspaceService>();
    let plan = service.with_session(|session| {
        let (meta, root) = local_root(&session.model, &request.space_id)?;
        let auth = authorize(app, caller, meta, request.action)?;
        let path = ledger_path(&session.path, &request.space_id, &root)?;
        let workers = app.state::<Mutex<Workers>>();
        let host = workers.lock().map_err(|_| "worker registry unavailable")?;
        let bindings = collect_bindings(&session.model, &request.space_id, &host);
        Ok(Plan {
            path,
            root: PathBuf::from(root),
            bindings,
            show_quota: auth.show_quota,
            at: change_time(),
        })
    })?;
    // The session lock is released for disk IO.
    let result = run_ledger(
        &plan.path,
        &plan.root,
        plan.bindings,
        request.action.name(),
        plan.show_quota,
        plan.at,
    )?;
    // Recheck window ownership, grant epoch and space root after IO.
    let still_valid = service.with_session(|session| {
        Ok(match local_root(&session.model, &request.space_id) {
            Ok((meta, root)) => {
                authorize(app, caller, meta, request.action).is_ok()
                    && ledger_path(&session.path, &request.space_id, &root)
                        .ok()
                        .as_deref()
                        == Some(plan.path.as_path())
            }
            Err(_) => false,
        })
    })?;
    if !still_valid {
        return Err("stale_context".into());
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn agent_usage_snapshot(
    webview: Webview,
    request: Value,
) -> Result<Value, String> {
    let app = workspace_app(&webview)?;
    let caller = Caller::Desktop(webview.label().to_owned());
    dispatch(app, caller, request).await
}

pub(crate) async fn dispatch<R: tauri::Runtime>(
    app: AppHandle<R>,
    caller: Caller,
    input: Value,
) -> Result<Value, String> {
    let request = parse_request(input)?;
    fs::blocking(move || execute_request(&app, &caller, &request)).await
}

#[cfg(test)]
mod tests;

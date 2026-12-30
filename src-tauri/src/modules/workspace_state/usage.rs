//! Local-only usage dashboard host: private per-workspace ledger next to the
//! team store, bound to live terminal session refs and worker runs.
use super::coordinator_bot::SpaceKey;
use super::worker_host::{Caller, Workers};
use super::{workspace_app, WorkspaceService};
use crate::modules::agent_usage::profiles::{self, Change};
use crate::modules::agent_usage::{execute_at as run_ledger, Binding};
use crate::modules::fs;
use crate::modules::web_remote::WebRemoteState;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Webview};
use tyller_state::workspace::{AgentSessionRef, SpaceMeta, TabKind, Workspace};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    space_id: String,
    action: Action,
    /// What an `account` action changes.
    #[serde(default)]
    change: Option<Change>,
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
    /// Changes the extra accounts, then answers like `read`.
    Account,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Read | Action::Account => "read",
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
    change_accounts: bool,
}

struct Plan {
    path: PathBuf,
    workspace: PathBuf,
    root: PathBuf,
    bindings: Vec<Binding>,
    show_quota: bool,
    change_accounts: bool,
    at: u64,
}

fn parse_request(input: Value) -> Result<Request, String> {
    let request: Request = serde_json::from_value(input).map_err(|_| "invalid_request")?;
    if request.space_id.trim().is_empty()
        || request.change.is_some() != (request.action == Action::Account)
    {
        return Err("invalid_request".into());
    }
    Ok(request)
}

/// Desktop callers must own the space's window; browsers need the per-device
/// `usage_read` grant, and ledger writes also need full access. Quota
/// visibility is separate (`usage_quota`) and always on for desktop. An
/// account decides who a terminal runs as, so changing one also needs the
/// right to type in terminals.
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
            Ok(Auth {
                show_quota: true,
                change_accounts: true,
            })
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
            let change_accounts =
                grant.usage_quota && devices.can_type(&scope.device_id, scope.grant_epoch);
            if action == Action::Account && !change_accounts {
                return Err("permission denied".into());
            }
            Ok(Auth {
                show_quota: grant.usage_quota,
                change_accounts,
            })
        }
    }
}

pub(super) fn local_root<'a>(
    model: &'a Workspace,
    space_id: &str,
) -> Result<(&'a SpaceMeta, String), String> {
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

mod accounts;
mod bindings;
pub(super) use accounts::next_login;
use bindings::{ambiguous, collect_bindings, collect_occurrences, ending_leaf};
#[cfg(test)]
use bindings::{bindings_for, collect_leaf_bindings, ending_leaf_session};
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
        let folder = worker.as_deref().and_then(|run| workers.run_folder(run));
        let account = worker.as_deref().and_then(|run| workers.run_account(run));
        let binding = Binding {
            account,
            worker,
            worker_name,
            folder,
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
                        folder: None,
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

fn record_replies(workspace: &Path, space: &SpaceKey) -> Result<(), String> {
    let path = ledger_path(workspace, &space.id, &space.root)?;
    if !should_finish(&path) {
        return Ok(());
    }
    let replies = super::coordinator_bot::spent(workspace, space)?;
    crate::modules::agent_usage::record_replies(&path, &replies, change_time())
}

/// Record what the chat Coordinator spent, in the background.
pub(super) fn record_chat(app: &AppHandle, space: &SpaceKey) {
    let (app, space) = (app.clone(), space.clone());
    tauri::async_runtime::spawn(async move {
        let _ = fs::blocking(move || {
            let service = app.state::<WorkspaceService>();
            let recorded = service
                .with_session(|session| Ok(session.path.clone()))
                .and_then(|workspace| record_replies(&workspace, &space));
            if let Err(e) = recorded {
                log::warn!("usage of the Coordinator not recorded: {e}");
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
            workspace: session.path.clone(),
            root: PathBuf::from(root),
            bindings,
            show_quota: auth.show_quota,
            change_accounts: auth.change_accounts,
            at: change_time(),
        })
    })?;
    // The session lock is released for disk IO.
    if let Some(change) = &request.change {
        accounts::change(app, caller, &plan.workspace, change)?;
    }
    if matches!(request.action, Action::Read | Action::Refresh) {
        // Also what was spent before this was recorded at the end of a reply.
        let space = SpaceKey {
            id: request.space_id.clone(),
            root: plan.root.to_string_lossy().into_owned(),
        };
        if let Err(e) = record_replies(&plan.workspace, &space) {
            log::warn!("usage of the Coordinator not recorded: {e}");
        }
    }
    let mut result = run_ledger(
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
    if request.action != Action::Follow {
        result["canChangeAccounts"] = plan.change_accounts.into();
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
    run(app, caller, request).await
}

/// What both the desktop and a paired browser call.
pub(crate) async fn run(app: AppHandle, caller: Caller, input: Value) -> Result<Value, String> {
    let request = parse_request(input.clone())?;
    let opened = match request.change {
        Some(Change::SignIn { account }) => {
            let (app, caller) = (app.clone(), caller.clone());
            let space = request.space_id;
            let open = move || accounts::open_sign_in(&app, &caller, &space, &account);
            Some(fs::blocking(open).await?)
        }
        _ => None,
    };
    let mut result = dispatch(app, caller, input).await?;
    if let Some(tab) = opened {
        result["openedTab"] = tab.into();
    }
    Ok(result)
}

async fn dispatch<R: tauri::Runtime>(
    app: AppHandle<R>,
    caller: Caller,
    input: Value,
) -> Result<Value, String> {
    let request = parse_request(input)?;
    fs::blocking(move || execute_request(&app, &caller, &request)).await
}

#[cfg(test)]
mod tests;

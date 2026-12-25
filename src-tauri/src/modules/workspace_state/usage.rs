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
fn authorize<R: tauri::Runtime>(app: &AppHandle<R>, caller: &Caller, meta: &SpaceMeta, action: Action) -> Result<Auth, String> {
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
            Ok(Auth { show_quota: grant.usage_quota })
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
    let PaneNode::Leaf { pty_id, session: Some(session), host_id, pane_id, .. } = node else {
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
        PaneNode::Split { children, .. } => children.iter().for_each(|child| each_leaf(child, visit)),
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
        same_session(other, binding)
            && (space != space_id || other.worker != binding.worker)
    })
}

/// Every session the space holds; one that is ambiguous is marked shared.
fn bindings_for(all: &[Occurrence], space_id: &str) -> Vec<Binding> {
    all.iter()
        .filter(|(space, _)| space == space_id)
        .map(|(_, binding)| Binding { shared: ambiguous(all, space_id, binding), ..binding.clone() })
        .collect()
}

fn collect_bindings(model: &Workspace, space_id: &str, workers: &Workers) -> Vec<Binding> {
    let all = collect_occurrences(model, workers);
    let mut bindings = bindings_for(&all, space_id);
    for binding in &mut bindings {
        binding.worker_name = binding.worker.as_deref().and_then(|run| workers.run_name(run));
    }
    // After a host restart a pane keeps its session before it is opened again.
    // The space still holds it, unless it already runs somewhere else.
    let trees = model.spaces().iter().filter(|space| space.meta.id == space_id);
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
        let binding = Binding { worker, worker_name, ..leaf };
        let action = if ambiguous(&all, space_id, &binding) {
            shared
        } else {
            Some(action)
        };
        if let Some(action) = action {
            changes.push(LeafChange { path, root: PathBuf::from(root), binding, action, at });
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
        session
            .as_ref()
            .map(|s| (s.agent.trim().to_ascii_lowercase(), s.session_id.trim().to_string()))
    };
    let same = identity(&super::leaf_ref_in(model, pty_id)) == identity(&value);
    let mut changes = if same {
        Vec::new()
    } else {
        leaf_changes(model, workspace_path, pty_id, workers, at, "finish", Some("drop"))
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
                    .and_then(|(_, root)| Ok((ledger_path(workspace_path, &space.meta.id, &root)?, root)))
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
                if let Err(e) = run_ledger(&c.path, &c.root, vec![c.binding], c.action, false, c.at) {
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

fn execute_request<R: tauri::Runtime>(app: &AppHandle<R>, caller: &Caller, request: &Request) -> Result<Value, String> {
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
mod tests {
    use super::*;
    use crate::modules::web_remote::access::AccessScope;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tyller_state::workspace::pane::SplitDir;
    use tyller_state::workspace::{
        HostId, PaneId, WorkspaceCommand, WorkspaceEnv,
    };

    #[test]
    fn request_is_strict() {
        let ok = parse_request(serde_json::json!({"spaceId":"sp","action":"refresh"})).unwrap();
        assert_eq!(ok.action, Action::Refresh);
        assert_eq!(ok.action.name(), "refresh");
        for action in [
            ("read", Action::Read),
            ("follow", Action::Follow),
            ("enable", Action::Enable),
            ("disable", Action::Disable),
            ("clear", Action::Clear),
        ] {
            assert_eq!(
                parse_request(serde_json::json!({"spaceId":"sp","action":action.0}))
                    .unwrap()
                    .action,
                action.1
            );
        }
        assert!(parse_request(serde_json::json!({"action":"read"})).is_err());
        assert!(parse_request(serde_json::json!({"spaceId":"sp"})).is_err());
        assert!(parse_request(serde_json::json!({"spaceId":"sp","action":"nope"})).is_err());
        assert!(parse_request(serde_json::json!({
            "spaceId":"sp","action":"read","extra":1
        }))
        .is_err());
        assert!(parse_request(serde_json::json!({"spaceId":" ","action":"read"})).is_err());
    }

    #[test]
    fn browser_writes_need_full_access() {
        assert!(!Action::Read.needs_full_access());
        assert!(!Action::Follow.needs_full_access());
        assert!(!Action::Refresh.needs_full_access());
        for action in [Action::Enable, Action::Disable, Action::Clear] {
            assert!(action.needs_full_access());
        }
    }

    #[test]
    fn ledger_sits_next_to_team_store_with_the_same_fingerprint() {
        let workspace = Path::new("/data/workspace.json");
        let team = super::super::team_store::path(workspace, "sp-a", "/repo").unwrap();
        let usage = ledger_path(workspace, "sp-a", "/repo").unwrap();
        assert_eq!(usage.parent(), team.parent());
        let team_name = team.file_name().unwrap().to_str().unwrap();
        let usage_name = usage.file_name().unwrap().to_str().unwrap();
        assert!(team_name.starts_with("workers-"));
        assert!(usage_name.starts_with("usage-"));
        assert_eq!(&team_name["workers-".len()..], &usage_name["usage-".len()..]);
        assert_ne!(
            ledger_path(workspace, "sp-b", "/repo").unwrap(),
            usage
        );
        assert_ne!(ledger_path(workspace, "sp-a", "/other").unwrap(), usage);
    }

    fn test_leaf(pty: u32, agent: &str, session_id: &str) -> PaneNode {
        let mut leaf = PaneNode::leaf(1, None);
        if let PaneNode::Leaf {
            session, pty_id, ..
        } = &mut leaf
        {
            *session = Some(AgentSessionRef {
                agent: agent.into(),
                session_id: session_id.into(),
            });
            *pty_id = Some(pty);
        }
        leaf
    }

    fn test_binding(provider: &str, session: &str, worker: Option<&str>) -> Binding {
        Binding {
            provider: provider.into(),
            session: session.into(),
            worker: worker.map(str::to_string),
            worker_name: None,
            host: None,
            pane: None,
            shared: false,
        }
    }

    #[test]
    fn bindings_follow_live_leaf_sessions_and_worker_runs() {
        let leaf = test_leaf(7, "Claude", "sess-1");
        let duplicate = test_leaf(8, "claude", "sess-1");
        let mut out = Vec::new();
        collect_leaf_bindings(
            &leaf,
            "sp",
            &|space: &str, pty: u32| -> Option<String> {
                (space == "sp" && pty == 7).then(|| "run-1".to_string())
            },
            &mut out,
        );
        assert_eq!(out.len(), 1);
        let (space, binding) = &out[0];
        assert_eq!(space, "sp");
        assert_eq!(binding.provider, "claude");
        assert_eq!(binding.session, "sess-1");
        assert_eq!(binding.worker.as_deref(), Some("run-1"));
        let tree = PaneNode::Split {
            id: 3,
            dir: SplitDir::Row,
            children: vec![leaf, duplicate],
            ratios: vec![0.5, 0.5],
            sizes: Vec::new(),
        };
        let mut out = Vec::new();
        collect_leaf_bindings(
            &tree,
            "sp",
            &|_: &str, _: u32| -> Option<String> { None },
            &mut out,
        );
        assert_eq!(out.len(), 1, "same workspace/provider/session/worker deduped");
    }

    #[test]
    fn ambiguous_session_across_spaces_or_workers_is_marked() {
        let across_spaces = vec![
            ("sp-a".to_string(), test_binding("claude", "sess-1", None)),
            ("sp-b".to_string(), test_binding("claude", "sess-1", None)),
        ];
        assert!(bindings_for(&across_spaces, "sp-a")[0].shared);
        assert!(bindings_for(&across_spaces, "sp-b")[0].shared);

        let across_workers = vec![
            ("sp-a".to_string(), test_binding("claude", "sess-1", Some("run-1"))),
            ("sp-a".to_string(), test_binding("claude", "sess-1", Some("run-2"))),
        ];
        assert!(bindings_for(&across_workers, "sp-a").iter().all(|b| b.shared));

        let distinct = vec![
            ("sp-a".to_string(), test_binding("claude", "sess-1", Some("run-1"))),
            ("sp-b".to_string(), test_binding("claude", "sess-2", None)),
        ];
        assert!(matches!(&bindings_for(&distinct, "sp-a")[..], [b] if !b.shared));
        assert!(matches!(&bindings_for(&distinct, "sp-b")[..], [b] if !b.shared));
    }

    #[test]
    fn ending_leaf_only_returns_the_cleared_pty_session() {
        let tree = PaneNode::Split {
            id: 3,
            dir: SplitDir::Row,
            children: vec![
                test_leaf(7, "Claude", "sess-1"),
                test_leaf(8, "codex", "sess-2"),
            ],
            ratios: vec![0.5, 0.5],
            sizes: Vec::new(),
        };
        assert_eq!(
            ending_leaf_session(&tree, 7),
            Some(("claude".into(), "sess-1".into()))
        );
        assert_eq!(
            ending_leaf_session(&tree, 8),
            Some(("codex".into(), "sess-2".into()))
        );
        assert_eq!(ending_leaf_session(&tree, 9), None);
        let other = PaneNode::Split {
            id: 4,
            dir: SplitDir::Row,
            children: vec![test_leaf(7, "claude", "sess-1")],
            ratios: vec![1.0],
            sizes: Vec::new(),
        };
        let all = vec![
            ("sp-a".to_string(), test_binding("claude", "sess-1", None)),
            ("sp-b".to_string(), test_binding("claude", "sess-1", None)),
        ];
        assert!(ambiguous(&all, "sp-a", &test_binding("claude", "sess-1", None)));
        assert!(!ambiguous(
            &[("sp-a".to_string(), test_binding("claude", "sess-1", Some("run-1")))],
            "sp-a",
            &test_binding("claude", "sess-1", Some("run-1"))
        ));
        // Only the ending binding would be returned, not unrelated sibling sessions.
        assert_eq!(
            ending_leaf_session(&other, 7),
            Some(("claude".into(), "sess-1".into()))
        );
    }

    #[test]
    fn finish_records_on_a_missing_store_and_skips_a_saved_off() {
        let dir = std::env::temp_dir().join(format!(
            "tyller-usage-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.json");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        // No saved choice means recording is on.
        assert!(should_finish(&path));

        // A finish on a missing store opens it as enabled and records only the close.
        let bindings = vec![test_binding("claude", "sess-1", None)];
        run_ledger(&path, &root, bindings.clone(), "finish", false, START).unwrap();
        assert!(should_finish(&path));
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved["enabledSince"].as_u64().is_some());
        assert_eq!(saved["rows"], serde_json::json!([]));
        assert_eq!(saved["cursors"], serde_json::json!({}));
        let owned = saved["owned"].as_object().expect("close recorded");
        assert_eq!(owned.len(), 1);
        let closes = owned.values().next().unwrap().as_object().unwrap();
        assert_eq!(closes.len(), 1);
        assert_eq!(closes.values().next().unwrap(), &serde_json::json!(false));

        // A saved off stays off.
        run_ledger(&path, &root, bindings, "disable", false, START + 1).unwrap();
        assert!(!should_finish(&path));
        assert!(should_finish(&dir.join("missing.json")));
    }

    fn space_with_tab(model: &mut Workspace, name: &str, root: &str) -> String {
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: name.to_owned(),
                    root: Some(root.to_owned()),
                    env: WorkspaceEnv::Local,
                },
                1.0,
            )
            .unwrap();
        let space = model.active_id().unwrap().to_owned();
        space_tab(model, &space, root);
        space
    }

    fn space_tab(model: &mut Workspace, space: &str, root: &str) {
        model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: space.to_owned(),
                    tab: tyller_state::workspace::OpenTab::Terminal {
                        cwd: Some(root.to_owned()),
                        blocks: false,
                        private: false,
                        shell: None,
                    },
                    activate: true,
                },
                1.0,
            )
            .unwrap()
            .unwrap();
    }

    fn bind_leaf(model: &mut Workspace, space: &str, pty: u32, agent: &str, session: &str, pane: &str) {
        let mut host = None;
        for s in model.spaces_mut() {
            if s.meta.id != space {
                continue;
            }
            for tab in &mut s.tabs {
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    if let PaneNode::Leaf {
                        pty_id,
                        session: slot,
                        host_id,
                        pane_id,
                        ..
                    } = &mut terminal.tree
                    {
                        *pty_id = Some(pty);
                        *slot = Some(AgentSessionRef {
                            agent: agent.into(),
                            session_id: session.into(),
                        });
                        *host_id = Some(HostId("host-1".into()));
                        *pane_id = Some(PaneId(pane.into()));
                        host = Some(());
                    }
                }
            }
        }
        assert!(host.is_some(), "space {space} has no terminal leaf");
    }

    #[test]
    fn two_workspaces_attribute_only_their_own_leaves() {
        let mut model = Workspace::new();
        let a = space_with_tab(&mut model, "A", "/repo/a");
        let b = space_with_tab(&mut model, "B", "/repo/b");
        bind_leaf(&mut model, &a, 11, "claude", "sess-a", "pane-a");
        bind_leaf(&mut model, &b, 22, "codex", "sess-b", "pane-b");
        let workers = Workers::default();
        let a_bindings = collect_bindings(&model, &a, &workers);
        let b_bindings = collect_bindings(&model, &b, &workers);
        assert_eq!(a_bindings.len(), 1);
        assert_eq!(a_bindings[0].session, "sess-a");
        assert_eq!(a_bindings[0].host.as_deref(), Some("host-1"));
        assert_eq!(a_bindings[0].pane.as_deref(), Some("pane-a"));
        assert_eq!(b_bindings.len(), 1);
        assert_eq!(b_bindings[0].session, "sess-b");
        assert_eq!(b_bindings[0].pane.as_deref(), Some("pane-b"));
        // A does not see B's session and vice versa.
        assert!(a_bindings.iter().all(|x| x.session != "sess-b"));
        assert!(b_bindings.iter().all(|x| x.session != "sess-a"));
    }

    #[test]
    fn two_workers_same_provider_are_kept_apart_by_run_id() {
        let mut model = Workspace::new();
        let space = space_with_tab(&mut model, "A", "/repo/a");
        // Two leaves in the same tab tree, same provider, distinct worker runs.
        {
            let s = &mut model.spaces_mut()[0];
            for tab in &mut s.tabs {
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    let mut left = test_leaf(1, "claude", "sess-1");
                    let mut right = test_leaf(2, "claude", "sess-2");
                    for (leaf, pane) in [(&mut left, "p1"), (&mut right, "p2")] {
                        if let PaneNode::Leaf { pane_id, .. } = leaf {
                            *pane_id = Some(PaneId(pane.into()));
                        }
                    }
                    terminal.tree = PaneNode::Split {
                        id: 9,
                        dir: SplitDir::Row,
                        children: vec![left, right],
                        ratios: vec![0.5, 0.5],
                        sizes: Vec::new(),
                    };
                }
            }
        }
        let workers = Workers::default();
        let bindings = collect_bindings(&model, &space, &workers);
        assert_eq!(bindings.len(), 2, "same provider, distinct sessions both attributed");
        assert_eq!(bindings[0].provider, "claude");
        assert_eq!(bindings[1].provider, "claude");
        assert_ne!(bindings[0].session, bindings[1].session);
    }

    #[test]
    fn reused_session_id_alone_does_not_merge_two_workspaces() {
        // Same provider+session id live in two spaces: ambiguous, neither attributed.
        let mut model = Workspace::new();
        let a = space_with_tab(&mut model, "A", "/repo/a");
        let b = space_with_tab(&mut model, "B", "/repo/b");
        bind_leaf(&mut model, &a, 11, "claude", "same-id", "pane-a");
        bind_leaf(&mut model, &b, 22, "claude", "same-id", "pane-b");
        let workers = Workers::default();
        assert!(collect_bindings(&model, &a, &workers).iter().all(|x| x.shared));
        assert!(collect_bindings(&model, &b, &workers).iter().all(|x| x.shared));
    }

    #[test]
    fn tab_rename_does_not_change_attribution() {
        let mut model = Workspace::new();
        let space = space_with_tab(&mut model, "A", "/repo/a");
        bind_leaf(&mut model, &space, 11, "claude", "sess-a", "pane-a");
        let workers = Workers::default();
        let before = collect_bindings(&model, &space, &workers);
        let tab_id = model.spaces()[0].tabs[0].id;
        model
            .apply(
                WorkspaceCommand::RenameTab {
                    tab_id,
                    title: "renamed-title".into(),
                },
                2.0,
            )
            .unwrap();
        let after = collect_bindings(&model, &space, &workers);
        assert_eq!(before.len(), 1);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].provider, "claude");
        assert_eq!(after[0].session, "sess-a");
        assert_eq!(after[0].pane.as_deref(), Some("pane-a"));
    }

    #[test]
    fn profile_change_has_no_trustworthy_key_so_no_field_is_invented() {
        // The host exposes no account profile key; attribution must not invent
        // one. Binding carries only evidence the host actually has.
        let mut model = Workspace::new();
        let space = space_with_tab(&mut model, "A", "/repo/a");
        bind_leaf(&mut model, &space, 11, "claude", "sess-a", "pane-a");
        let workers = Workers::default();
        let bindings = collect_bindings(&model, &space, &workers);
        assert_eq!(bindings.len(), 1);
        // Provider/session/host/pane present; no profile field exists to fake.
        assert_eq!(bindings[0].provider, "claude");
        assert_eq!(bindings[0].session, "sess-a");
    }

    const S1: &str = "12345678-1234-1234-1234-123456789abc";
    const S2: &str = "12345678-1234-1234-1234-123456789abd";
    /// 2027-01-15T08:00:00Z, where every fixture below starts.
    const START: u64 = 1_800_000_000_000;

    /// Two spaces on one root, A (pty 1) and B (pty 2), with usage enabled and
    /// provider logs in a fixture home. Times are seconds after START.
    struct Rig {
        provider: &'static str,
        dir: PathBuf,
        root: PathBuf,
        model: Workspace,
        spaces: [String; 2],
        totals: std::collections::HashMap<String, u64>,
        workers: Workers,
    }

    impl Rig {
        fn new(provider: &'static str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "tyller-usage-rig-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let root = dir.join("root");
            std::fs::create_dir_all(&root).unwrap();
            let mut model = Workspace::new();
            let spaces = ["A", "B"].map(|name| space_with_tab(&mut model, name, root.to_str().unwrap()));
            for (space, pty) in spaces.iter().zip([1, 2]) {
                // A new space already has a tab; keep one leaf per pty.
                model.spaces_mut().iter_mut().find(|s| &s.meta.id == space).unwrap().tabs.truncate(1);
                bind_leaf(&mut model, space, pty, provider, S1, "pane");
                assert!(super::super::set_leaf_session_in(&mut model, pty, None));
            }
            let rig = Rig { provider, dir, root, model, spaces, totals: Default::default(), workers: Workers::default() };
            for space in [0, 1] {
                rig.run(space, "enable", 0);
            }
            rig
        }

        fn run(&self, space: usize, action: &str, at: u64) -> Value {
            let id = &self.spaces[space];
            let path = ledger_path(&self.dir.join("workspace.json"), id, self.root.to_str().unwrap()).unwrap();
            let live = collect_bindings(&self.model, id, &self.workers);
            crate::modules::agent_usage::execute_in(
                &self.dir.join("home"), &path, &self.root, live, action, START + at * 1000,
            )
        }

        fn set(&mut self, pty: u32, session: Option<&str>, at: u64) -> Vec<LeafChange> {
            let value = session.map(|id| AgentSessionRef {
                agent: self.provider.into(),
                session_id: id.into(),
            });
            replace_leaf_session(
                &mut self.model,
                &self.dir.join("workspace.json"),
                pty,
                value,
                &self.workers,
                START + at * 1000,
            )
            .unwrap()
        }

        fn record(&self, changes: Vec<LeafChange>) {
            for c in changes {
                let home = self.dir.join("home");
                crate::modules::agent_usage::execute_in(&home, &c.path, &c.root, vec![c.binding], c.action, c.at);
            }
        }

        /// Append one usage event in the provider's own log format.
        fn log(&mut self, session: &str, at: u64, input: u64) {
            use std::io::Write;
            let home = self.dir.join("home");
            let time = format!("2027-01-15T08:{:02}:{:02}.000Z", at / 60, at % 60);
            let (file, header, line) = if self.provider == "claude" {
                let project: String = self
                    .root
                    .to_string_lossy()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect();
                let line = serde_json::json!({
                    "parentUuid": null, "isSidechain": false, "userType": "external",
                    "cwd": self.root, "sessionId": session, "version": "2.0.0", "gitBranch": "main",
                    "message": {
                        "model": "claude-sonnet-4-5", "id": format!("msg_{at}"), "type": "message",
                        "role": "assistant", "content": [{ "type": "text", "text": "ok" }],
                        "stop_reason": null,
                        "usage": {
                            "input_tokens": input, "cache_creation_input_tokens": 0,
                            "cache_read_input_tokens": 0, "output_tokens": 1, "service_tier": "standard"
                        }
                    },
                    "requestId": format!("req_{at}"), "type": "assistant",
                    "uuid": format!("uuid-{at}"), "timestamp": time
                });
                (home.join(".claude/projects").join(project).join(format!("{session}.jsonl")), None, line)
            } else {
                let header = serde_json::json!({
                    "timestamp": "2027-01-15T08:00:00.000Z", "type": "session_meta",
                    "payload": {
                        "id": session, "timestamp": "2027-01-15T08:00:00.000Z", "cwd": self.root,
                        "originator": "codex_cli_rs", "cli_version": "0.80.0", "source": "cli",
                        "model_provider": "openai"
                    }
                });
                let total = self.totals.entry(session.into()).or_default();
                *total += input;
                let usage = |tokens: u64| serde_json::json!({
                    "input_tokens": tokens, "cached_input_tokens": 0, "output_tokens": 1,
                    "reasoning_output_tokens": 0, "total_tokens": tokens + 1
                });
                let line = serde_json::json!({
                    "timestamp": time, "type": "event_msg",
                    "payload": {
                        "type": "token_count",
                        "info": {
                            "total_token_usage": usage(*total), "last_token_usage": usage(input),
                            "model_context_window": 272000
                        },
                        "rate_limits": null
                    }
                });
                let name = format!("rollout-2027-01-15T08-00-00-{session}.jsonl");
                (home.join(".codex/sessions/2027/01/15").join(name), Some(header), line)
            };
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let fresh = !file.exists();
            let mut out = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
            if let Some(header) = header.filter(|_| fresh) {
                writeln!(out, "{header}").unwrap();
            }
            writeln!(out, "{line}").unwrap();
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn input_total(snapshot: &Value) -> u64 {
        let rows = snapshot["rows"].as_array().unwrap();
        rows.iter().map(|row| row["input"].as_u64().unwrap()).sum()
    }

    #[test]
    fn replaced_session_counts_once_across_two_spaces() {
        for provider in ["claude", "codex"] {
            let mut rig = Rig::new(provider);
            // Before anyone owns them: only sets the Codex running total.
            rig.log(S1, 1, 1000);
            rig.log(S2, 1, 1000);
            let steps: [(u32, Option<&str>, u64); 7] = [
                (1, Some(S1), 2),
                (1, Some(S1), 4), // repeated report, changes nothing
                (1, Some(S2), 6),
                (2, Some(S1), 8),
                (2, None, 10),
                (1, Some(S1), 12),
                (1, Some(S1), 14),
            ];
            let samples = [(S1, 3, 10), (S1, 5, 1), (S2, 7, 100), (S1, 9, 20), (S1, 11, 5000), (S1, 13, 40)];
            for (index, (pty, session, at)) in steps.into_iter().enumerate() {
                let changes = rig.set(pty, session, at);
                rig.record(changes);
                if let Some((session, at, input)) = samples.get(index) {
                    rig.log(session, *at, *input);
                }
            }
            let a = rig.run(0, "refresh", 20);
            let b = rig.run(1, "refresh", 20);
            assert_eq!(input_total(&a), 10 + 1 + 100 + 40, "{provider} A");
            assert_eq!(input_total(&b), 20, "{provider} B");
            assert_eq!((&a["partial"], &b["partial"]), (&false.into(), &false.into()), "{provider}");
        }
    }

    #[test]
    fn a_continued_session_counts_once_and_under_the_new_worker() {
        use super::super::worker_host::tests::{exit_run, start_run};
        for provider in ["claude", "codex"] {
            let mut rig = Rig::new(provider);
            let space = rig.spaces[0].clone();
            rig.log(S1, 1, 1000);
            start_run(&mut rig.workers, &space, "old", 1);
            let changes = rig.set(1, Some(S1), 2);
            rig.record(changes);
            rig.log(S1, 3, 10);
            // The old process ends, then its pane gives the session up.
            exit_run(&mut rig.workers, "old");
            let changes = rig.set(1, None, 5);
            rig.record(changes);
            // The new worker continues it in its own tab, which bind_leaf fills
            // together with the old one.
            let old = rig.model.spaces()[0].tabs[0].clone();
            space_tab(&mut rig.model, &space, rig.root.to_str().unwrap());
            bind_leaf(&mut rig.model, &space, 3, provider, S1, "pane-new");
            assert!(super::super::set_leaf_session_in(&mut rig.model, 3, None));
            rig.model.spaces_mut()[0].tabs[0] = old;
            start_run(&mut rig.workers, &space, "new", 3);
            let changes = rig.set(3, Some(S1), 7);
            rig.record(changes);
            rig.log(S1, 8, 200);
            let snap = rig.run(0, "refresh", 9);
            assert_eq!(input_total(&snap), 210, "{provider}");
            for (worker, input) in [("old", 10), ("new", 200)] {
                let rows = snap["rows"].as_array().unwrap().iter();
                let sum: u64 = rows
                    .filter(|r| r["worker"] == worker)
                    .map(|r| r["input"].as_u64().unwrap())
                    .sum();
                assert_eq!(sum, input, "{provider} {worker}");
            }
        }
    }

    #[test]
    fn queued_changes_give_the_same_totals_in_either_order() {
        for provider in ["claude", "codex"] {
            for reversed in [false, true] {
                // Clear then rebind, both still queued when the log has grown.
                let mut rig = Rig::new(provider);
                rig.log(S1, 1, 1000);
                let bind = rig.set(1, Some(S1), 2);
                rig.record(bind);
                let mut queue = vec![rig.set(1, None, 4), rig.set(1, Some(S1), 6)];
                for (at, input) in [(3, 10), (5, 5000), (7, 40)] {
                    rig.log(S1, at, input);
                }
                if reversed {
                    queue.reverse();
                }
                queue.into_iter().for_each(|changes| rig.record(changes));
                let snap = rig.run(0, "refresh", 9);
                assert_eq!(input_total(&snap), 50, "{provider} rebind, reversed {reversed}");

                // Bind then clear, both queued: nothing else will read the log.
                let mut rig = Rig::new(provider);
                rig.log(S1, 1, 1000);
                let mut queue = vec![rig.set(1, Some(S1), 2), rig.set(1, None, 4)];
                for (at, input) in [(3, 10), (5, 5000)] {
                    rig.log(S1, at, input);
                }
                if reversed {
                    queue.reverse();
                }
                queue.into_iter().for_each(|changes| rig.record(changes));
                assert_eq!(input_total(&rig.run(0, "read", 9)), 10, "{provider} clear, reversed {reversed}");
            }
        }
    }

    #[test]
    fn clearing_a_shared_session_stops_counting_without_guessing() {
        for provider in ["claude", "codex"] {
            let mut rig = Rig::new(provider);
            rig.log(S1, 1, 1000);
            let bind = rig.set(1, Some(S1), 2);
            rig.record(bind);
            let shared = rig.set(2, Some(S1), 4);
            assert!(shared.is_empty(), "a shared session opens nothing");
            rig.log(S1, 5, 10);
            let clear = rig.set(1, None, 6);
            rig.record(clear);
            rig.log(S1, 7, 20);
            let clear = rig.set(2, None, 8);
            rig.record(clear);
            let bind = rig.set(1, Some(S1), 10);
            rig.record(bind);
            rig.log(S1, 11, 40);
            let a = rig.run(0, "refresh", 12);
            assert_eq!(input_total(&a), 40, "{provider}");
            assert_eq!(a["partial"], true, "{provider}: the shared part is unknown");
        }
    }

    fn set_pty(model: &mut Workspace, space: usize, pty: Option<u32>) {
        let TabKind::Terminal(terminal) = &mut model.spaces_mut()[space].tabs[0].kind else { panic!() };
        let PaneNode::Leaf { pty_id, .. } = &mut terminal.tree else { panic!() };
        *pty_id = pty;
    }

    #[test]
    fn a_session_resumed_after_a_host_restart_is_recorded() {
        for provider in ["claude", "codex"] {
            // With resume on, typing the resume line clears the pane's session and
            // the agent's first hook sets it again. With it off, the person
            // resumes and the hook finds the session still there.
            for typed in [true, false] {
                let mut rig = Rig::new(provider);
                rig.log(S1, 1, 1000);
                let bind = rig.set(1, Some(S1), 2);
                rig.record(bind);
                rig.log(S1, 3, 10);
                // The host goes away unannounced; its pane is not open yet.
                let space = rig.model.spaces().iter().position(|s| s.meta.id == rig.spaces[0]).unwrap();
                set_pty(&mut rig.model, space, None);
                assert_eq!(input_total(&rig.run(0, "read", 4)), 10, "{provider}");
                set_pty(&mut rig.model, space, Some(7));
                if typed {
                    for (session, at) in [(None, 5), (Some(S1), 6)] {
                        let changes = rig.set(7, session, at);
                        rig.record(changes);
                    }
                }
                rig.log(S1, 8, 200);
                rig.log(S1, 9, 3);
                let snap = rig.run(0, "read", 10);
                assert_eq!(input_total(&snap), 213, "{provider}, typed {typed}");
                assert_eq!(snap["partial"], false);
            }
        }
    }

    #[test]
    fn a_session_moved_from_a_lost_pane_counts_in_one_space_only() {
        for provider in ["claude", "codex"] {
            let mut rig = Rig::new(provider);
            rig.log(S1, 1, 1000);
            let bind = rig.set(1, Some(S1), 2);
            rig.record(bind);
            rig.log(S1, 3, 10);
            // The pane disappears without a finish; the session goes on in B.
            assert!(super::super::set_leaf_session_in(&mut rig.model, 1, None));
            let moved = rig.set(2, Some(S1), 5);
            rig.record(moved);
            rig.log(S1, 6, 200);
            assert_eq!(input_total(&rig.run(0, "read", 9)), 10, "{provider} A");
            assert_eq!(input_total(&rig.run(1, "read", 9)), 200, "{provider} B");
        }
    }

    #[test]
    fn change_times_never_repeat() {
        let times: Vec<u64> = (0..100).map(|_| change_time()).collect();
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    }

    fn meta(id: &str) -> SpaceMeta {
        SpaceMeta {
            id: id.to_string(),
            name: "S".into(),
            root: None,
            env: WorkspaceEnv::Local,
            color: None,
            view: None,
            host_window_label: None,
            return_to: None,
            orchestration: None,
            created_at: 0.0,
            updated_at: 0.0,
        }
    }

    fn authorize_fixture(
        grant: crate::modules::web_remote::Grant,
        usage_read: bool,
        usage_quota: bool,
    ) -> (tauri::App<tauri::test::MockRuntime>, AccessScope) {
        use crate::modules::web_remote::devices::OrchestrationGrant;
        use crate::modules::web_remote::WebRemoteState;
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let web = WebRemoteState::default();
        let (device, token) = web
            .devices()
            .add_with_grant_and_spaces("browser", grant, ["sp-a".to_string()].into());
        let mut epoch = web.devices().authenticate(&token).unwrap().grant_epoch;
        if grant.app && usage_read {
            web.devices()
                .set_orchestration_grant(
                    &device.id,
                    epoch,
                    "sp-a",
                    OrchestrationGrant { usage_read, usage_quota, ..Default::default() },
                )
                .unwrap();
            epoch = web.devices().inventory()[0].grant_epoch;
        }
        let scope = AccessScope {
            device_id: device.id,
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: epoch,
            space_ids: ["sp-a".to_string()].into(),
        };
        let app = mock_builder()
            .manage(web)
            .build(mock_context(noop_assets()))
            .unwrap();
        (app, scope)
    }

    #[test]
    fn browser_usage_writes_need_full_access_and_usage_read() {
        use crate::modules::web_remote::devices::OrchestrationGrant;
        use crate::modules::web_remote::{Grant, WebRemoteState};
        let space = meta("sp-a");
        // Full access alone includes usage read and quota without a choice.
        let (app, scope) = authorize_fixture(Grant::ALL, false, false);
        for action in [Action::Read, Action::Refresh, Action::Enable, Action::Disable, Action::Clear] {
            let auth = authorize(
                app.handle(),
                &Caller::Browser(scope.clone()),
                &space,
                action,
            )
            .unwrap();
            assert!(auth.show_quota, "{action:?} keeps quota visibility");
        }
        // An explicit all-off still refuses.
        let devices = app.state::<WebRemoteState>().devices();
        let entry = devices.inventory().into_iter().next().unwrap();
        devices
            .set_orchestration_grant(
                &entry.id,
                entry.grant_epoch,
                "sp-a",
                OrchestrationGrant::default(),
            )
            .unwrap();
        let mut scope = scope;
        scope.grant_epoch += 1;
        for action in [Action::Read, Action::Enable] {
            assert_eq!(
                authorize(app.handle(), &Caller::Browser(scope.clone()), &space, action)
                    .unwrap_err(),
                "usage permission required",
                "{action:?}"
            );
        }
        // A device without App has no usage permission and cannot write.
        let (app, scope) = authorize_fixture(
            Grant {
                input: true,
                tabs: true,
                app: false,
            },
            true,
            false,
        );
        for action in [Action::Enable, Action::Disable, Action::Clear] {
            let err = authorize(app.handle(), &Caller::Browser(scope.clone()), &space, action)
                .unwrap_err();
            assert_eq!(err, "permission denied", "{action:?}");
        }
        assert_eq!(
            authorize(app.handle(), &Caller::Browser(scope.clone()), &space, Action::Read)
                .unwrap_err(),
            "usage permission required"
        );
        // Space not granted.
        let (app, scope) = authorize_fixture(Grant::ALL, false, false);
        let other = AccessScope {
            space_ids: ["sp-b".to_string()].into(),
            ..scope.clone()
        };
        let err = authorize(app.handle(), &Caller::Browser(other), &meta("sp-a"), Action::Read)
            .unwrap_err();
        assert_eq!(err, "not granted");
    }

    #[test]
    fn full_access_reads_usage_in_its_space_and_explicit_all_off_refuses() {
        use crate::modules::web_remote::devices::OrchestrationGrant;
        use crate::modules::web_remote::{Grant, WebRemoteState};
        let space = meta("sp-a");
        let (app, mut scope) = authorize_fixture(Grant::ALL, false, false);
        let auth = authorize(
            app.handle(),
            &Caller::Browser(scope.clone()),
            &space,
            Action::Read,
        )
        .unwrap();
        assert!(auth.show_quota);
        let other = AccessScope {
            space_ids: ["sp-b".to_string()].into(),
            ..scope.clone()
        };
        assert_eq!(
            authorize(
                app.handle(),
                &Caller::Browser(other),
                &space,
                Action::Read,
            )
            .unwrap_err(),
            "not granted"
        );
        let devices = app.state::<WebRemoteState>().devices();
        let entry = devices.inventory().into_iter().next().unwrap();
        devices
            .set_orchestration_grant(
                &entry.id,
                entry.grant_epoch,
                "sp-a",
                OrchestrationGrant::default(),
            )
            .unwrap();
        scope.grant_epoch += 1;
        assert_eq!(
            authorize(
                app.handle(),
                &Caller::Browser(scope),
                &space,
                Action::Read,
            )
            .unwrap_err(),
            "usage permission required"
        );
    }

    #[tokio::test]
    async fn browser_full_access_with_usage_read_can_enable_disable_and_clear() {
        use crate::modules::pty::PtyState;
        use crate::modules::state_stream::StateStream;
        use crate::modules::web_remote::devices::OrchestrationGrant;
        use crate::modules::web_remote::{Grant, WebRemoteState};
        use tauri::test::{mock_builder, mock_context, noop_assets};
        use tyller_state::workspace::{BootId, Stamp, Workspace, WorkspaceEnv};

        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path().join("root")).unwrap_or_else(|_| {
            std::fs::create_dir_all(dir.path().join("root")).unwrap();
            std::fs::canonicalize(dir.path().join("root")).unwrap()
        });
        let root_s = root.to_string_lossy().into_owned();
        let mut model = Workspace::new();
        tyller_state::workspace::persistence::boot_workspace(
            &mut model,
            tyller_state::workspace::persistence::BootOptions {
                explicit_launch_dir: Some(root_s),
                launch_dir: None,
                home: None,
                restored_home: None,
                default_env: WorkspaceEnv::Local,
                now: 1.0,
            },
        )
        .unwrap();
        let space_id = model.spaces()[0].meta.id.clone();
        let session = super::super::Session {
            model,
            path: dir.path().join("ws.json"),
            pending_plans: Default::default(),
            generation: 1,
            saved: 0,
            deadline: std::time::Instant::now(),
            scheduled: false,
            stamp: Stamp::new(BootId("test-boot".into())),
            pty_base: None,
        };
        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(session);
        let web = WebRemoteState::default();
        let (device, token) = web.devices().add_with_grant_and_spaces(
            "browser",
            Grant::ALL,
            [space_id.clone()].into(),
        );
        let epoch = web.devices().authenticate(&token).unwrap().grant_epoch;
        web.devices()
            .set_orchestration_grant(
                &device.id,
                epoch,
                &space_id,
                OrchestrationGrant { usage_read: true, ..Default::default() },
            )
            .unwrap();
        let epoch = web.devices().inventory()[0].grant_epoch;
        let scope = AccessScope {
            device_id: device.id,
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: epoch,
            space_ids: [space_id.clone()].into(),
        };
        let app = mock_builder()
            .manage(service)
            .manage(web)
            .manage(StateStream::default())
            .manage(PtyState::default())
            .manage(std::sync::Mutex::new(Workers::default()))
            .build(mock_context(noop_assets()))
            .unwrap();
        for action in ["enable", "disable", "clear"] {
            let value = dispatch(
                app.handle().clone(),
                Caller::Browser(scope.clone()),
                serde_json::json!({"spaceId": space_id, "action": action}),
            )
            .await
            .unwrap();
            assert!(value.is_object(), "{action}: {value}");
        }
    }
}

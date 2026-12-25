use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use tauri::{AppHandle, Manager, Webview};
use tyller_state::workspace::{SpaceId, TabId};

use super::readers::{self, Session};
use super::types::{AgentSessionRow, AgentSessionsPage, SessionAgent};
use crate::modules::{
    fs::to_canon,
    pty::PtyState,
    web_remote::app::sessions::RelayClient,
    web_remote::WebRemoteState,
    workspace::WorkspaceRegistry,
    workspace_state::{ContinuedTerminal, WorkspaceService},
};

const PAGE_SIZE: usize = 100;
const KEY_LIMIT: usize = 8_192;

#[derive(Clone, PartialEq, Eq)]
enum Caller {
    Desktop(String),
    Browser(RelayClient),
}

impl Caller {
    fn resolve(app: &AppHandle, label: &str) -> Result<Self, String> {
        if label == "main" || crate::space_id_from_label(label).is_some() {
            return Ok(Self::Desktop(label.to_owned()));
        }
        let web = app.state::<WebRemoteState>();
        let (client, _) = web
            .relay_sessions()
            .and_then(|relay| relay.client_for_label(label))
            .ok_or("Sessions are unavailable in this window.")?;
        Ok(Self::Browser(client))
    }

    fn grants(&self, app: &AppHandle) -> Result<Option<BTreeSet<String>>, String> {
        let Self::Browser(client) = self else {
            return Ok(None);
        };
        let web = app.state::<WebRemoteState>();
        let devices = web.devices();
        let live = Self::resolve(app, &client.label)?;
        if &live != self || !devices.has_app(&client.device_id) {
            return Err("Session access has changed.".into());
        }
        devices
            .granted_spaces(&client.device_id, client.grant_epoch)
            .map(Some)
            .ok_or_else(|| "Session access has changed.".into())
    }
}

struct Scope {
    selected: String,
    roots: Vec<(String, PathBuf)>,
    local: bool,
    browser: bool,
}

impl Scope {
    fn current(app: &AppHandle, caller: &Caller, selected: &str) -> Result<Self, String> {
        let grants = caller.grants(app)?;
        let workspace = app.state::<WorkspaceService>();
        match caller {
            Caller::Desktop(label) if workspace.shown_in(label)? != selected => {
                return Err("This Space is no longer open.".into());
            }
            Caller::Browser(_) if !grants.as_ref().is_some_and(|set| set.contains(selected)) => {
                return Err("Session access has changed.".into());
            }
            _ => {}
        }
        let registry = app.state::<WorkspaceRegistry>();
        let mut roots = Vec::new();
        let mut local = None;
        for meta in workspace.remote_inventory()? {
            let id = meta.id.as_str();
            if id == selected {
                local = Some(meta.env.is_local());
            }
            if !meta.env.is_local() || grants.as_ref().is_some_and(|set| !set.contains(id)) {
                continue;
            }
            if let Some(root) = meta.root {
                if let Ok(canon) = canonical_folder(Path::new(&root)) {
                    if to_canon(&canon) == root && registry.is_authorized(&canon) {
                        roots.push((id.to_owned(), canon));
                    }
                }
            }
        }
        Ok(Self {
            selected: selected.to_owned(),
            roots,
            local: local.ok_or("Space no longer exists.")?,
            browser: grants.is_some(),
        })
    }

    fn destination(&self, cwd: &Path) -> Option<(&str, Option<&Path>)> {
        let matching = self.roots.iter().filter(|(_, root)| cwd.starts_with(root));
        if let Some((id, root)) = matching.clone().find(|(id, _)| id == &self.selected) {
            return Some((id, Some(root)));
        }
        if let Some((id, root)) = matching.max_by_key(|(_, root)| root.components().count()) {
            return Some((id, Some(root)));
        }
        // History outside every registered Space can be opened only as a private desktop tab.
        (self.local && !self.browser).then_some((&self.selected, None))
    }

    fn preferred(&self, cwd: &Path) -> bool {
        self.roots
            .iter()
            .any(|(id, root)| id == &self.selected && cwd.starts_with(root))
    }
}

fn canonical_folder(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("The session folder is unavailable.".into());
    }
    let path = path
        .canonicalize()
        .map_err(|_| "The session folder is unavailable.")?;
    if !path.is_dir() || path.to_str().is_none() {
        return Err("The session folder is unavailable.".into());
    }
    Ok(path)
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Identity {
    agent: &'static str,
    id: String,
    cwd: PathBuf,
}

#[derive(Clone)]
struct Issued {
    caller: Caller,
    selected: String,
    session: Identity,
    key: String,
}

static KEYS: LazyLock<Mutex<VecDeque<Issued>>> = LazyLock::new(Mutex::default);
static CONTINUED: LazyLock<Mutex<HashMap<Identity, (TabId, u32)>>> = LazyLock::new(Mutex::default);

fn opaque_key() -> Result<String, String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| "Could not issue a session key.")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn issue(caller: &Caller, selected: &str, session: &Identity) -> Result<String, String> {
    let mut keys = KEYS.lock().unwrap();
    if let Some(index) = keys.iter().position(|issued| {
        &issued.caller == caller && issued.selected == selected && &issued.session == session
    }) {
        let issued = keys.remove(index).expect("found key");
        let key = issued.key.clone();
        keys.push_back(issued);
        return Ok(key);
    }
    let key = opaque_key()?;
    keys.push_back(Issued {
        caller: caller.clone(),
        selected: selected.to_owned(),
        session: session.clone(),
        key: key.clone(),
    });
    if keys.len() > KEY_LIMIT {
        keys.pop_front();
    }
    Ok(key)
}

fn agent_name(agent: SessionAgent) -> &'static str {
    match agent {
        SessionAgent::Claude => "claude",
        SessionAgent::Codex => "codex",
    }
}

fn history() -> Vec<Session> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let config = |variable, default| {
        std::env::var_os(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(default))
    };
    readers::scan(
        &config("CLAUDE_CONFIG_DIR", ".claude"),
        &config("CODEX_HOME", ".codex"),
    )
}

fn unchanged_history(identity: &Identity) -> bool {
    let mut matches = history()
        .into_iter()
        .filter(|session| agent_name(session.agent) == identity.agent && session.id == identity.id);
    let same_folder =
        |session: Session| canonical_folder(&session.cwd).is_ok_and(|cwd| cwd == identity.cwd);
    matches.next().is_some_and(same_folder) && matches.all(same_folder)
}

fn open_tab(
    identity: &Identity,
    space: &str,
    panes: &[tyller_state::workspace::PaneProjection],
    tracked: &HashMap<Identity, (TabId, u32)>,
    workspace: &WorkspaceService,
    ptys: &PtyState,
) -> Option<TabId> {
    panes
        .iter()
        .filter(|pane| pane.pane.space_id.0 == space)
        .find_map(|pane| {
            let pty = pane.target.as_ref()?.pty_id;
            if tracked.get(identity) != Some(&(pane.tab_id, pty))
                && !workspace.leaf_session_ref(pty).is_some_and(|reference| {
                    reference.session_id == identity.id && reference.agent == identity.agent
                })
            {
                return None;
            }
            ptys.session_handle(pty).is_some().then_some(pane.tab_id)
        })
}

fn list(
    app: &AppHandle,
    caller: &Caller,
    selected: &str,
    words: Option<&str>,
) -> Result<AgentSessionsPage, String> {
    Scope::current(app, caller, selected)?;
    let sessions = history();
    // Scanning can take time. Use current grants, including any revocation during the scan.
    let scope = Scope::current(app, caller, selected)?;
    let query: Vec<_> = words
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut candidates = Vec::new();
    for session in sessions {
        let Ok(cwd) = canonical_folder(&session.cwd) else {
            continue;
        };
        if scope.browser && scope.destination(&cwd).is_none() {
            continue;
        }
        let folder = session.public_text(&to_canon(&cwd));
        let title = session.public_text(&session.title);
        let branch = session
            .branch
            .as_ref()
            .map(|branch| session.public_text(branch));
        if !query.is_empty() {
            let text = format!(
                "{title} {folder} {} {}",
                branch.as_deref().unwrap_or(""),
                match session.agent {
                    SessionAgent::Claude => "Claude Code",
                    SessionAgent::Codex => "Codex",
                }
            )
            .to_lowercase();
            if !query.iter().all(|word| text.contains(word)) {
                continue;
            }
        }
        candidates.push((scope.preferred(&cwd), session, cwd, folder, title, branch));
    }
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.last_active_at.cmp(&a.1.last_active_at))
            .then_with(|| a.4.cmp(&b.4))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });

    let workspace = app.state::<WorkspaceService>();
    let ptys = app.state::<PtyState>();
    let (_, panes) = workspace
        .pane_snapshot()
        .map_err(|error| error.to_string())?;
    let tracked = CONTINUED.lock().unwrap();
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for (_, session, cwd, folder, title, branch) in candidates {
        let identity = Identity {
            agent: agent_name(session.agent),
            id: session.id,
            cwd,
        };
        if !seen.insert(identity.clone()) {
            continue;
        }
        if rows.len() == PAGE_SIZE {
            return Ok(AgentSessionsPage { rows, more: true });
        }
        let tab_id = scope
            .destination(&identity.cwd)
            .and_then(|(space, _)| open_tab(&identity, space, &panes, &tracked, &workspace, &ptys));
        rows.push(AgentSessionRow {
            key: issue(caller, selected, &identity)?,
            agent: session.agent,
            title,
            cwd: folder,
            branch,
            last_active_at: session.last_active_at,
            tab_id,
        });
    }
    Ok(AgentSessionsPage { rows, more: false })
}

async fn blocking<T: Send + 'static>(
    webview: Webview,
    run: impl FnOnce(&AppHandle, &Caller) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let label = webview.label().to_owned();
    let app = webview.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let caller = Caller::resolve(&app, &label)?;
        run(&app, &caller)
    })
    .await
    .map_err(|_| "Could not load sessions.")?
}

#[tauri::command]
#[specta::specta]
pub async fn agent_sessions_list(
    space_id: SpaceId,
    webview: Webview,
) -> Result<AgentSessionsPage, String> {
    blocking(webview, move |app, caller| {
        list(app, caller, &space_id, None)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_sessions_search(
    space_id: SpaceId,
    words: String,
    webview: Webview,
) -> Result<Vec<AgentSessionRow>, String> {
    if words.len() > 512 {
        return Err("Search is too long.".into());
    }
    blocking(webview, move |app, caller| {
        list(app, caller, &space_id, Some(&words)).map(|page| page.rows)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_session_continue(key: String, webview: Webview) -> Result<TabId, String> {
    if key.len() != 48 {
        return Err("Refresh the sessions list and try again.".into());
    }
    blocking(webview, move |app, caller| {
        let issued = KEYS
            .lock()
            .unwrap()
            .iter()
            .find(|issued| &issued.caller == caller && issued.key == key)
            .cloned()
            .ok_or("Refresh the sessions list and try again.")?;
        let identity = issued.session;
        Scope::current(app, caller, &issued.selected)?;
        if !unchanged_history(&identity) {
            return Err("The session history has changed. Refresh and try again.".into());
        }
        let scope = Scope::current(app, caller, &issued.selected)?;
        let cwd = canonical_folder(&identity.cwd)?;
        if cwd != identity.cwd || to_canon(&cwd).contains(&identity.id) {
            return Err("The session folder is unavailable.".into());
        }
        let (space, root) = scope
            .destination(&cwd)
            .ok_or("Open a local Space to continue this session.")?;
        let check_grant = || {
            if caller
                .grants(app)?
                .is_some_and(|grants| !grants.contains(&issued.selected) || !grants.contains(space))
            {
                return Err("Session access has changed.".into());
            }
            Ok(())
        };
        let workspace = app.state::<WorkspaceService>();
        let ptys = app.state::<PtyState>();
        let mut tracked = CONTINUED.lock().unwrap();
        let (_, panes) = workspace
            .pane_snapshot()
            .map_err(|error| error.to_string())?;
        tracked.retain(|_, (tab, pty)| {
            panes.iter().any(|pane| {
                pane.tab_id == *tab
                    && pane
                        .target
                        .as_ref()
                        .is_some_and(|target| target.pty_id == *pty)
            }) && ptys.session_handle(*pty).is_some()
        });
        check_grant()?;
        if let Some(tab) = open_tab(&identity, space, &panes, &tracked, &workspace, &ptys) {
            return Ok(tab);
        }
        if tracked.contains_key(&identity) {
            return Err("This session is already open in another Space.".into());
        }
        let agent = tyller_state::workspace::AgentSessionRef {
            agent: identity.agent.to_owned(),
            session_id: identity.id.clone(),
        };
        let request = ContinuedTerminal {
            space_id: space,
            cwd: &cwd,
            granted_root: root,
            identity: &agent,
        };
        let (tab, pty) = workspace.open_continued_terminal(app, request, check_grant)?;
        tracked.insert(identity, (tab, pty));
        Ok(tab)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_scope_checks_folder_components_and_chooses_a_granted_space() {
        let scope = Scope {
            selected: "here".into(),
            roots: vec![
                ("here".into(), "base/main".into()),
                ("there".into(), "base/other".into()),
            ],
            local: true,
            browser: true,
        };
        assert_eq!(
            scope.destination(Path::new("base/main/sub")).unwrap().0,
            "here"
        );
        assert_eq!(
            scope.destination(Path::new("base/other")).unwrap().0,
            "there"
        );
        assert!(scope.destination(Path::new("base/main-copy")).is_none());
        assert!(scope.destination(Path::new("base/secret")).is_none());
    }

    #[test]
    fn keys_are_opaque_and_caller_specific() {
        let session = Identity {
            agent: "claude",
            id: "collector-fixture".into(),
            cwd: "fixture".into(),
        };
        let desktop = Caller::Desktop("main".into());
        let other = Caller::Desktop("space-other".into());
        let key = issue(&desktop, "project", &session).unwrap();
        assert_eq!(key.len(), 48);
        assert!(!key.contains(&session.id));
        assert_eq!(key, issue(&desktop, "project", &session).unwrap());
        assert_ne!(key, issue(&other, "project", &session).unwrap());
        assert_ne!(key, issue(&desktop, "another", &session).unwrap());
    }
}

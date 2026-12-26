use super::*;

#[tauri::command]
#[specta::specta]
pub async fn scm_open(
    cwd: String,
    workspace: Option<WorkspaceEnv>,
    token: String,
    webview: Webview,
) -> Result<Option<ScmTopics>, String> {
    let app = webview.app_handle().clone();
    let label = webview.label().to_owned();
    let workspace = WorkspaceEnv::from_option(workspace);
    tauri::async_runtime::spawn_blocking(move || {
        let stream = app.state::<StateStream>();
        let is_remote = token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit());
        stream.with_open_window_or_remote(&label, &token, || ())?;
        // A repository opened through a remote document token must stay inside
        // one of the granted spaces for that document.
        if is_remote {
            let roots = app
                .state::<super::super::web_remote::WebRemoteState>()
                .access()
                .granted_space_roots_for_token(&token);
            if !repo_allowed_by_granted_roots(&roots, &cwd) {
                return Err("repository is outside the granted space".into());
            }
        }
        let registry = app.state::<WorkspaceRegistry>();
        let info = operations::resolve_repo(&registry, &cwd, &workspace).map_err(String::from)?;
        if is_remote && info.is_some() {
            let roots = app
                .state::<super::super::web_remote::WebRemoteState>()
                .access()
                .granted_space_roots_for_token(&token);
            if !info
                .as_ref()
                .is_some_and(|i| repo_allowed_by_granted_roots(&roots, &i.repo_root))
            {
                return Err("repository is outside the granted space".into());
            }
        }
        stream.with_open_window_or_remote(&label, &token, || {
            let Some(info) = info else {
                return Ok(None);
            };
            app.state::<ScmState>()
                .register(&app, info, workspace, &label, false)
                .map(|repo| Some(repo.topics.clone()))
        })?
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Scoped counterpart of `scm_open`: a remote document token (not a native
/// window token) opens a Local repository at `cwd`.
pub(crate) fn open_for_remote(
    app: &AppHandle,
    label: &str,
    token: &str,
    cwd: String,
) -> Result<Option<ScmTopics>, String> {
    let stream = app.state::<StateStream>();
    stream.with_open_window_or_remote(label, token, || ())?;
    let registry = app.state::<WorkspaceRegistry>();
    let workspace = WorkspaceEnv::Local;
    let info = operations::resolve_repo(&registry, &cwd, &workspace).map_err(String::from)?;
    stream.with_open_window_or_remote(label, token, || {
        let Some(info) = info else {
            return Ok(None);
        };
        app.state::<ScmState>()
            .register(app, info, workspace, label, false)
            .map(|repo| Some(repo.topics.clone()))
    })?
}

#[tauri::command]
#[specta::specta]
pub async fn scm_refresh(
    repo_id: String,
    mode: RefreshMode,
    token: String,
    webview: Webview,
) -> Result<(), String> {
    let app = webview.app_handle();
    app.state::<StateStream>()
        .with_open_window_or_remote(webview.label(), &token, || {
            let repo = app
                .state::<ScmState>()
                .get(&repo_id)
                .ok_or("unknown SCM repository")?;
            if !lock(&repo.live).windows.contains(webview.label()) {
                return Err("unknown SCM repository".into());
            }
            let accepted = if mode == RefreshMode::Focus {
                request_focus(&repo, webview.label(), Instant::now())
            } else {
                request(&repo, mode, false, false)
            };
            accepted
                .then_some(())
                .ok_or_else(|| "SCM repository has no matching live view".into())
        })?
}

#[tauri::command]
#[specta::specta]
pub async fn scm_get_target(
    space_id: String,
    workspace_key: String,
    state: State<'_, ScmState>,
    webview: Webview,
) -> Result<Option<String>, String> {
    Ok(lock(&state.inner).pinned_root(webview.label(), &space_id, &workspace_key))
}

#[tauri::command]
#[specta::specta]
pub async fn scm_set_target(
    space_id: String,
    workspace_key: String,
    repo_id: Option<String>,
    token: String,
    webview: Webview,
) -> Result<Option<String>, String> {
    let app = webview.app_handle();
    app.state::<StateStream>()
        .with_open_window_or_remote(webview.label(), &token, || {
            let state = app.state::<ScmState>();
            let mut inner = lock(&state.inner);
            let root = if let Some(id) = &repo_id {
                let repo = inner.repos.get(id).ok_or("unknown SCM repository")?;
                if !lock(&repo.live).windows.contains(webview.label()) {
                    return Err("unknown SCM repository".into());
                }
                let scope = match &repo.workspace {
                    WorkspaceEnv::Local => "local".to_owned(),
                    WorkspaceEnv::Wsl { distro } => format!("wsl:{distro}"),
                    WorkspaceEnv::Ssh { host } => format!("ssh:{host}"),
                };
                if scope != workspace_key {
                    return Err("SCM repository is in a different workspace".into());
                }
                Some(repo.topics.repo_root.clone())
            } else {
                None
            };
            inner
                .targets
                .entry(webview.label().to_owned())
                .or_default()
                .set(space_id, workspace_key, repo_id);
            Ok(root)
        })?
}

#[tauri::command]
#[specta::specta]
pub async fn scm_plan_context(
    space_id: String,
    workspace_key: String,
    input: tyller_state::scm::context::ContextInput,
    state: State<'_, ScmState>,
    webview: Webview,
) -> Result<tyller_state::scm::context::ContextPlan, String> {
    let pinned = lock(&state.inner).pinned_root(webview.label(), &space_id, &workspace_key);
    Ok(tyller_state::scm::context::plan_context(
        input,
        pinned.as_deref(),
    ))
}

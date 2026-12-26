//! Spaces and tabs a page opens, and the shells behind them.

use super::*;

impl SolidAccess {
    /// One main-owned `pty_open_view` for a just-created vacant leaf.
    /// Finds the leaf's pane in the current snapshot; `pty_open_view`
    /// re-validates stamp + `New` status + owner before spawning, so a
    /// leaf that gained an owner meanwhile is left untouched.
    pub(super) fn open_vacant_leaf(
        &self,
        workspace: &WorkspaceService,
        space_id: &str,
        tab_id: u32,
        blocks: bool,
    ) {
        self.open_vacant_leaves(workspace, space_id, tab_id, blocks, None, (None, None));
    }

    /// Opens every new pane of `tab_id` at 80x24 and, for an agent group,
    /// types `command` into each shell once it is open.
    pub(super) fn open_vacant_leaves(
        &self,
        workspace: &WorkspaceService,
        space_id: &str,
        tab_id: u32,
        blocks: bool,
        command: Option<String>,
        (shell, cwd_override): (Option<String>, Option<String>),
    ) {
        let app = self.app.clone();
        let space_id = space_id.to_string();
        let (space_cwd, env) = workspace.space_root_env(&space_id).unwrap_or_default();
        let cwd = cwd_override.or(space_cwd);
        tauri::async_runtime::spawn(async move {
            let service = app.state::<WorkspaceService>();
            let Ok(Some(meta)) = service.remote_space_meta(&space_id) else {
                return;
            };
            let Some(window) = app.get_webview_window(meta.terminal_window()) else {
                return;
            };
            let mut tried = Vec::new();
            // One pane at a time: each open publishes a new stamp.
            loop {
                let Ok((stamp, panes)) = service.pane_snapshot() else {
                    return;
                };
                let Some(proj) = panes.iter().find(|p| {
                    p.tab_id == tab_id
                        && p.pane.space_id.as_str() == space_id
                        && p.status == tyller_state::workspace::PaneStatus::New
                        && !tried.contains(&p.pane)
                }) else {
                    return;
                };
                tried.push(proj.pane.clone());
                let request = super::super::pty::OpenViewRequest {
                    base: stamp,
                    pane: proj.pane.clone(),
                    cols: 80,
                    rows: 24,
                    cwd: cwd.clone(),
                    workspace: Some(env.clone()),
                    blocks: Some(blocks),
                    shell: shell.clone(),
                    // Web reads raw replay. Keep a native model from the first
                    // byte so a desktop taking over this space can render it.
                    presentation: Some(super::super::pty::PtyOpenPresentation::Options {
                        class: super::super::pty::PresentationClass::Hidden,
                        native_vt: cfg!(feature = "native-vt"),
                    }),
                    colors: None,
                };
                let state = app.state::<PtyState>();
                let Ok(attached) =
                    super::super::pty::pty_open_view(window.as_ref().clone(), state, request).await
                else {
                    continue;
                };
                if let Some(command) = &command {
                    // The shell reads it as type-ahead once its prompt is up.
                    let state = app.state::<PtyState>();
                    let bytes = format!("{command}\r").into_bytes();
                    if let Err(error) =
                        super::super::pty::write_session(&state, attached.target.pty_id, bytes)
                            .await
                    {
                        log::warn!(
                            "agent launch into pty {} failed: {error}",
                            attached.target.pty_id
                        );
                    }
                }
            }
        });
    }

    pub(super) fn create_space_at(
        &self,
        scope: &AccessScope,
        name: &str,
        root: &std::path::Path,
        stamp: Option<&tyller_state::workspace::Stamp>,
    ) -> Result<(String, u64), AccessError> {
        let label = self.relay_label_of(scope)?;
        if let Some(registry) = self
            .app
            .try_state::<super::super::workspace::WorkspaceRegistry>()
        {
            let _ = registry.authorize(root);
        }
        let root = crate::modules::fs::to_canon(root);
        self.workspace_service().remote_create_space(
            &self.app,
            scope,
            name,
            (&root, WorkspaceEnv::Local),
            &label,
            stamp,
        )
    }

    /// A page that shows no space would put new tabs where nothing shows them.
    /// It takes main's spaces on a headless host or those of a closed tab of
    /// its device, else gets one of its own, once. Returns the grants to build its frames with.
    pub(super) fn host_page_spaces(
        &self,
        token: &str,
        scope: &AccessScope,
    ) -> Result<AccessScope, AccessError> {
        let mut scope = scope.clone();
        let state = self.app.state::<WebRemoteState>();
        // A waiting poll began before this page was granted the space it made.
        if let Some(spaces) = state
            .devices()
            .granted_spaces(&scope.device_id, scope.grant_epoch)
        {
            scope.space_ids = spaces;
        }
        let Ok(label) = self.relay_label_of(&scope) else {
            return Ok(scope);
        };
        let shown = match self.documents.lock().unwrap().get(token) {
            Some(doc) if !doc.leaving => doc.shown_space.clone(),
            _ => return Ok(scope),
        };
        if !state.devices().has_app(&scope.device_id) {
            return Ok(scope);
        }
        let closed = state
            .relay_sessions()
            .map(|relay| relay.closed_tabs(&scope.device_id, std::time::Instant::now()))
            .unwrap_or_default();
        let page = PageLooks {
            label: &label,
            device_id: &scope.device_id,
            headless: super::super::web_remote::is_headless(),
            closed: &closed,
            shown: shown.as_deref(),
        };
        let found = self.workspace_service().remote_host_spaces(
            &self.app,
            &scope,
            &page,
            &self.seen_spaces,
        )?;
        let taken = if let PageSpaces::Taken(id) = &found {
            Some(id.clone())
        } else {
            None
        };
        if let Some(doc) = self.documents.lock().unwrap().get_mut(token) {
            doc.taken = taken;
        }
        if found != PageSpaces::None {
            return Ok(scope);
        }
        let Some(home) = dirs::home_dir() else {
            return Ok(scope);
        };
        {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Ok(scope);
            };
            if !doc.subscriptions.contains("workspace") || doc.own_space {
                return Ok(scope);
            }
            doc.own_space = true;
        }
        let name = state.devices().name(&scope.device_id);
        let (id, _) =
            self.create_space_at(&scope, name.as_deref().unwrap_or("Browser"), &home, None)?;
        if let Some(doc) = self.documents.lock().unwrap().get_mut(token) {
            doc.selected_space = Some(id.clone());
        }
        scope.space_ids.insert(id);
        Ok(scope)
    }

    pub(super) fn workspace_path_open(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let env = match args.get("env") {
            Some(value) if !value.is_null() => {
                serde_json::from_value::<WorkspaceEnv>(value.clone())
                    .map_err(|_| AccessError::invalid_request("invalid env"))?
            }
            _ => WorkspaceEnv::Local,
        };
        let path = args
            .get("path")
            .and_then(|value| value.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing path"))?;
        let answer = self
            .workspace_service()
            .remote_path_open(scope, &env, path)?;
        Ok(serde_json::json!({
            "open": answer.open,
            "anotherSpace": answer.another_space,
        }))
    }

    /// The `focusTab` command of `workspace_command`.
    pub(super) fn focus_tab_command(
        &self,
        scope: &AccessScope,
        command: &serde_json::Value,
    ) -> Result<(), AccessError> {
        let tab_id = command
            .get("tabId")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| AccessError::invalid_request("missing tabId"))?
            as u32;
        let tokens = self.scoped_doc_tokens(scope)?;
        let shown = self.shown_space(scope, &tokens)?;
        let Some((owned_space, view)) = space_with_tab(&shown, &scope.space_ids, tab_id, |id| {
            self.workspace_service()
                .remote_space_view(scope, id, Some(tab_id))
        })?
        else {
            return Err(self.workspace_service().remote_missing_tab(tab_id));
        };
        let tabs = view["tabs"].as_array().cloned().unwrap_or_default();
        let id_of =
            |tab: &serde_json::Value| tab["id"].as_u64().and_then(|id| u32::try_from(id).ok());
        self.workspace_service()
            .remote_use_card(owned_space, tab_id)?;
        let mut front = vec![tab_id];
        let group = view["tabGroups"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|group| {
                group["tabs"]
                    .as_array()
                    .is_some_and(|tabs| tabs.contains(&tab_id.into()))
            });
        if let Some(Ok(cards)) = group.map(|group| {
            serde_json::from_value::<tyller_state::workspace::cards::WorkspaceLayout>(
                group["layout"].clone(),
            )
        }) {
            front.extend(cards.front().into_iter().filter(|id| *id != tab_id));
        }
        // A restored pane in a space no window shows stays new; the
        // browser looking at it opens it, as React's browser app did.
        // So does every other card of its main tab.
        for listed in tabs
            .iter()
            .filter(|tab| id_of(tab).is_some_and(|id| front.contains(&id)))
        {
            if listed["kind"] != "terminal" {
                continue;
            }
            let shell = listed
                .get("shell")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let blocks = listed.get("blocks").and_then(|v| v.as_bool()) == Some(true);
            let cwd = listed
                .get("cwd")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            self.open_vacant_leaves(
                &self.workspace_service(),
                owned_space,
                id_of(listed).unwrap_or(tab_id),
                blocks,
                None,
                (shell, cwd),
            );
        }
        {
            let mut docs = self.documents.lock().unwrap();
            for token in &tokens {
                if let Some(doc) = docs.get_mut(token) {
                    if owned_space != shown {
                        doc.selected_space = Some(owned_space.to_string());
                    }
                    doc.focus_tab(tab_id);
                    doc.needs_snapshot = true;
                    doc.bump();
                }
            }
        }
        self.touch();
        Ok(())
    }

    /// The `setSpaceRoot` command of `workspace_command`.
    pub(super) fn set_space_root_command(
        &self,
        scope: &AccessScope,
        command: &serde_json::Value,
        stamp: tyller_state::workspace::Stamp,
    ) -> Result<(), AccessError> {
        let space_id = command
            .get("spaceId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        // A missing or empty root is never accepted: changing a space
        // root always points at a real folder (clearing is not a
        // supported operation through the remote relay).
        let root = command
            .get("root")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .filter(|r| !r.trim().is_empty())
            .ok_or_else(|| AccessError::invalid_request("missing root"))?;
        let meta = self
            .workspace_service()
            .remote_space_meta(space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        // The check follows the target space's own environment: a local
        // space is vouched for by a local granted root, an SSH space by
        // an SSH granted root on the same host.
        let verified_root = if meta.env.is_local() {
            // A local space root may point at any existing folder for
            // devices that may create spaces; monitor-only devices stay
            // restricted to their granted spaces.
            let can_create = self
                .app
                .try_state::<WebRemoteState>()
                .map(|state| state.devices().has_app(&scope.device_id))
                .unwrap_or(false);
            let granted_local_roots = if can_create {
                Vec::new()
            } else {
                let mut roots = Vec::new();
                for sid in &scope.space_ids {
                    if let Ok((_display, canonical)) = self.granted_local_root(scope, sid) {
                        roots.push(canonical);
                    }
                }
                roots
            };
            let verified = decide_local_folder_access(can_create, &root, &granted_local_roots)?;
            if let Some(registry) = self
                .app
                .try_state::<super::super::workspace::WorkspaceRegistry>()
            {
                let _ = registry.authorize(std::path::Path::new(&verified));
            }
            verified
        } else if let super::super::workspace::WorkspaceEnv::Ssh { host } = &meta.env {
            let target_host = host.as_str();
            if !ssh_space_root_allows(target_host, &root, &self.granted_ssh_space_roots(scope)) {
                return Err(AccessError::denied("path is outside this space"));
            }
            root
        } else {
            return Err(AccessError::invalid_request(
                "unsupported space environment",
            ));
        };
        self.workspace_service().remote_set_space_root(
            &self.app,
            scope,
            space_id,
            Some(verified_root),
            &stamp,
        )?;
        Ok(())
    }

    /// The tabs `/app/` may open from its `+` menu: an editor, Markdown or
    /// Git graph inside the space's own folder, a terminal whose shell is
    /// started on the host in the tab's `cwd` (confined under the space),
    /// or a preview URL the browser loads itself. Agent groups come through
    /// the tab feed, which starts their shells on the host.
    pub(super) fn remote_tab(
        &self,
        scope: &AccessScope,
        space_id: &str,
        tab: tyller_state::workspace::OpenTab,
    ) -> Result<tyller_state::workspace::OpenTab, AccessError> {
        use tyller_state::workspace::OpenTab;
        let inside = |path: &str| -> Result<(), AccessError> {
            let (display, canonical) = self.granted_local_root(scope, space_id)?;
            scoped::confine(&display, &canonical, path)
                .map(|_| ())
                .map_err(|_| AccessError::denied("path is outside this space"))
        };
        if let OpenTab::Terminal {
            shell: Some(shell), ..
        } = &tab
        {
            if !super::super::pty::pty_list_shells()
                .iter()
                .any(|s| s.path == *shell)
            {
                return Err(AccessError::invalid_request("Unknown shell."));
            }
        }
        match &tab {
            OpenTab::Editor { path, .. } | OpenTab::Markdown { path } => inside(path)?,
            OpenTab::Terminal {
                cwd: Some(path), ..
            } => inside(path)?,
            OpenTab::Terminal { cwd: None, .. } => {}
            OpenTab::GitHistory { repo_root, .. }
            | OpenTab::Review { repo_root }
            | OpenTab::GitCommitFile { repo_root, .. }
            | OpenTab::GitDiff { repo_root, .. } => inside(repo_root)?,
            OpenTab::Preview { .. } => {}
            _ => {
                return Err(AccessError::invalid_request(
                    "this tab opens through the tab feed",
                ))
            }
        }
        Ok(tab)
    }
}

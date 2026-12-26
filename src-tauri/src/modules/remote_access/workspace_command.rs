//! `workspace_command`: what a page may change in its spaces and tabs.

use super::*;

impl SolidAccess {
    pub(super) fn workspace_command(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let base = args
            .get("base")
            .ok_or_else(|| AccessError::invalid_request("missing base"))?;
        let (boot, rev) = scoped::parse_base(base)?;
        let command = args
            .get("command")
            .ok_or_else(|| AccessError::invalid_request("missing command"))?;
        let kind = command
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing command.kind"))?;
        let stamp = self.workspace_service().remote_stamp()?;
        let stamp_rev: u64 = stamp
            .rev
            .parse()
            .map_err(|_| AccessError::invalid_request("workspace stamp rev"))?;
        let stamp_boot = stamp.boot_id.as_str().to_string();
        if boot != stamp_boot {
            return Err(AccessError::stale_revision("base boot changed"));
        }
        // setOrchestration checks its own expected revision against the
        // space's orchestration counter; every other command uses stamp rev.
        if kind != "setOrchestration" && rev != stamp_rev {
            return Err(AccessError::stale_revision("base rev is stale"));
        }
        match kind {
            "switchSpace" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                let meta = self.workspace_service().remote_space_meta(space_id)?;
                if meta.is_none() {
                    return Err(AccessError::not_found("No such space."));
                }
                let tokens = self.scoped_doc_tokens(scope)?;
                {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            doc.selected_space = Some(space_id.to_string());
                            doc.needs_snapshot = true;
                            doc.bump();
                        }
                    }
                }
                self.touch();
            }
            "focusTab" => self.focus_tab_command(scope, command)?,
            "setOrchestration" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid setOrchestration"))?;
                let tyller_state::workspace::WorkspaceCommand::SetOrchestration {
                    space_id,
                    enabled,
                    expected_revision,
                    activation_epoch,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid setOrchestration"));
                };
                self.workspace_service().remote_set_orchestration(
                    &self.app,
                    scope,
                    &space_id,
                    enabled,
                    expected_revision,
                    activation_epoch,
                    &stamp,
                )?;
            }
            "renameSpace" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                let name = command
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing name"))?;
                self.workspace_service()
                    .remote_rename_space(&self.app, scope, space_id, name, &stamp)?;
            }
            "setSpaceRoot" => self.set_space_root_command(scope, command, stamp)?,
            "reorderSpaces" => {
                let ordered_ids = command
                    .get("orderedIds")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| AccessError::invalid_request("missing orderedIds"))?
                    .iter()
                    .map(|v| v.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| AccessError::invalid_request("invalid orderedIds"))?;
                self.workspace_service().remote_reorder_spaces(
                    &self.app,
                    scope,
                    &ordered_ids,
                    &stamp,
                )?;
            }
            "retargetPath" => {
                let from = command
                    .get("from")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing from"))?;
                let to = command
                    .get("to")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing to"))?;
                let env: WorkspaceEnv = command
                    .get("env")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or(WorkspaceEnv::Local);
                // Confine both paths under granted spaces and require same grant.
                let mut allowed = false;
                for sid in &scope.space_ids {
                    if let Ok((display, canonical)) = self.granted_local_root(scope, sid) {
                        let from_ok = scoped::confine(&display, &canonical, from).is_ok();
                        let to_ok = scoped::confine(&display, &canonical, to).is_ok();
                        if from_ok && to_ok {
                            allowed = true;
                            break;
                        }
                    }
                }
                if !allowed {
                    return Err(AccessError::denied("path is outside this space"));
                }
                self.workspace_service()
                    .remote_retarget_path(&self.app, scope, env, from, to, &stamp)?;
            }
            "createSpace" => {
                let name = command
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing name"))?;
                let root = command
                    .get("root")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing root"))?;
                let env: WorkspaceEnv = command
                    .get("env")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or_else(|| {
                        AccessError::invalid_request(
                            "space creation requires a local or SSH folder",
                        )
                    })?;
                if matches!(env, WorkspaceEnv::Wsl { .. }) {
                    return Err(AccessError::invalid_request(
                        "space creation requires a local or SSH folder",
                    ));
                }
                // Permission to create a space is the same gate as browsing
                // outside a granted space: the device must hold the app grant.
                let can_create = self
                    .app
                    .try_state::<WebRemoteState>()
                    .map(|state| state.devices().has_app(&scope.device_id))
                    .unwrap_or(false);
                if !can_create {
                    return Err(AccessError::denied(
                        "folder is outside the spaces this device can use",
                    ));
                }
                if !std::path::Path::new(root).is_absolute()
                    || std::path::Path::new(root)
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
                {
                    return Err(AccessError::invalid_request("path must be absolute"));
                }
                // Store the verified canonical root, never the caller's alias:
                // a symlink retargeted later must not re-canonicalize elsewhere.
                let (space_id, grant_epoch) = if env.is_ssh() {
                    // The server resolves it, and only while it is connected.
                    let verified = self
                        .app
                        .state::<super::super::workspace::WorkspaceRegistry>()
                        .authorize_in(&env, root)
                        .map_err(|error| AccessError::invalid_request(&error.to_string()))?;
                    let label = self.relay_label_of(scope)?;
                    self.workspace_service().remote_create_space(
                        &self.app,
                        scope,
                        name,
                        (&verified, env),
                        &label,
                        Some(&stamp),
                    )?
                } else {
                    let verified = std::fs::canonicalize(root)
                        .ok()
                        .filter(|path| path.is_dir())
                        .ok_or_else(|| AccessError::invalid_request("folder unavailable"))?;
                    self.create_space_at(scope, name, &verified, Some(&stamp))?
                };
                // Shown right away: a second command from the page would carry
                // the stamp from before this one.
                let tokens = self.scoped_doc_tokens(scope)?;
                {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            doc.selected_space = Some(space_id.clone());
                            doc.focused_tab = None;
                        }
                    }
                }
                self.touch();
                return Ok(serde_json::json!({
                    "spaceId": space_id,
                    "grantEpoch": grant_epoch,
                }));
            }
            "openTab" | "openWorkspace" => {
                let own = command["kind"] == "openWorkspace";
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                let tab: tyller_state::workspace::OpenTab = own
                    .then(|| {
                        let cwd = &command["cwd"];
                        serde_json::json!({ "kind": "terminal", "cwd": cwd, "blocks": false, "private": false })
                    })
                    .or_else(|| command.get("tab").cloned())
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("invalid tab"))?;
                let activate = command
                    .get("activate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let terminal_info = match &tab {
                    tyller_state::workspace::OpenTab::Terminal {
                        cwd, blocks, shell, ..
                    } => Some((cwd.clone(), *blocks, shell.clone())),
                    _ => None,
                };
                let tab = self.remote_tab(scope, space_id, tab)?;
                self.use_shown_tab(scope, space_id)?;
                let id = match tab {
                    tyller_state::workspace::OpenTab::Terminal { cwd, .. } if own => {
                        let command = tyller_state::workspace::WorkspaceCommand::OpenWorkspace {
                            space_id: space_id.to_string(),
                            cwd,
                        };
                        self.workspace_service()
                            .remote_open(&self.app, space_id, command, &stamp)?
                    }
                    tab => self
                        .workspace_service()
                        .remote_open_scoped_tab(&self.app, space_id, tab, activate, &stamp)?,
                };
                if let Some(tab_id) = id {
                    if let Some((cwd, blocks, shell)) = &terminal_info {
                        self.open_vacant_leaves(
                            &self.workspace_service(),
                            space_id,
                            tab_id,
                            *blocks,
                            None,
                            (shell.clone(), cwd.clone()),
                        );
                    }
                }
                if let (true, Some(tab_id)) = (activate, id) {
                    self.select_for_scope(scope, space_id, tab_id)?;
                }
                self.touch();
                return Ok(serde_json::json!(id));
            }
            "removeSpace" => {
                let space_id = command
                    .get("spaceId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                let result = self.workspace_service().remote_remove_space(
                    &self.app,
                    scope,
                    space_id,
                    command["confirmed"] == true,
                    &stamp,
                )?;
                return Ok(result);
            }
            "reorderTabByGap" => {
                let tab_id = command
                    .get("tabId")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("missing tabId"))?;
                let gap = command
                    .get("gap")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("missing gap"))?;
                self.workspace_service()
                    .remote_reorder_tab(&self.app, scope, tab_id, gap, &stamp)?;
            }
            "reorderWorkspaceByGap" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone()).map_err(|_| {
                        AccessError::invalid_request("invalid reorderWorkspaceByGap")
                    })?;
                let tyller_state::workspace::WorkspaceCommand::ReorderWorkspaceByGap {
                    tab_id, ..
                } = parsed
                else {
                    return Err(AccessError::invalid_request(
                        "invalid reorderWorkspaceByGap",
                    ));
                };
                // shortcut: a page sees every kind of tab, so its gap is the Space's;
                // map it as `remote_reorder_tab` does once a kind is hidden from pages.
                self.workspace_service()
                    .remote_edit_tab(&self.app, scope, tab_id, parsed, &stamp)?;
            }
            "moveTab" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid moveTab"))?;
                let tyller_state::workspace::WorkspaceCommand::MoveTab {
                    tab_id,
                    target_space_id,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid moveTab"));
                };
                self.workspace_service().remote_move_tab(
                    &self.app,
                    scope,
                    tab_id,
                    &target_space_id,
                    &stamp,
                )?;
            }
            "placeTab" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid placeTab"))?;
                let tyller_state::workspace::WorkspaceCommand::PlaceTab {
                    tab_id,
                    target_tab_id,
                    edge,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid placeTab"));
                };
                self.workspace_service().remote_place_tab(
                    &self.app,
                    scope,
                    tab_id,
                    target_tab_id,
                    edge,
                    &stamp,
                )?;
            }
            "splitCard" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid splitCard"))?;
                let tyller_state::workspace::WorkspaceCommand::SplitCard {
                    tab_id,
                    target_tab_id,
                    edge,
                } = parsed
                else {
                    return Err(AccessError::invalid_request("invalid splitCard"));
                };
                self.workspace_service().remote_split_card(
                    &self.app,
                    scope,
                    tab_id,
                    target_tab_id,
                    edge,
                    &stamp,
                )?;
            }
            "joinCard" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid joinCard"))?;
                let tyller_state::workspace::WorkspaceCommand::JoinCard { tab_id, activate } =
                    parsed
                else {
                    return Err(AccessError::invalid_request("invalid joinCard"));
                };
                let service = self.workspace_service();
                if activate {
                    let tokens = self.scoped_doc_tokens(scope)?;
                    let shown = self.shown_space(scope, &tokens)?;
                    let view = |id: &str| service.remote_space_view(scope, id, Some(tab_id));
                    let Some((space_id, _)) =
                        space_with_tab(&shown, &scope.space_ids, tab_id, view)?
                    else {
                        return Err(service.remote_missing_tab(tab_id));
                    };
                    // Before the join, so that the page gets both in one picture.
                    service.remote_use_card(space_id, tab_id)?;
                    let mut docs = self.documents.lock().unwrap();
                    select_docs_for_scope(&mut docs, scope, space_id, tab_id)?;
                }
                // The tab in front of the desktop stays as it is.
                let join = tyller_state::workspace::WorkspaceCommand::JoinCard {
                    tab_id,
                    activate: false,
                };
                service.remote_edit_tab(&self.app, scope, tab_id, join, &stamp)?;
            }
            "resizeCards" => {
                let parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid resizeCards"))?;
                let tyller_state::workspace::WorkspaceCommand::ResizeCards { space_id, .. } =
                    &parsed
                else {
                    return Err(AccessError::invalid_request("invalid resizeCards"));
                };
                // Refuses a Space this page may not see.
                let view = self
                    .workspace_service()
                    .remote_space_view(scope, space_id, None)?;
                let tab_id = view["activeTabId"]
                    .as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                    .ok_or_else(|| AccessError::not_found("No such space."))?;
                self.workspace_service()
                    .remote_edit_tab(&self.app, scope, tab_id, parsed, &stamp)?;
            }
            "setEditorDirty"
            | "setPreviewUrl"
            | "setMarkdownView"
            | "setOverrideLanguage"
            | "pinTab"
            | "renameTab" => {
                let tab_id = command
                    .get("tabId")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| AccessError::invalid_request("missing tabId"))?;
                let mut parsed: tyller_state::workspace::WorkspaceCommand =
                    serde_json::from_value(command.clone())
                        .map_err(|_| AccessError::invalid_request("invalid tab edit"))?;
                if let tyller_state::workspace::WorkspaceCommand::RenameTab { title, .. } =
                    &mut parsed
                {
                    *title = crate::modules::workspace_state::remote_spaces::remote_name(title)?;
                }
                self.workspace_service()
                    .remote_edit_tab(&self.app, scope, tab_id, parsed, &stamp)?;
            }
            _ => return Err(AccessError::invalid_request("unknown workspace command")),
        }
        Ok(serde_json::Value::Null)
    }
}

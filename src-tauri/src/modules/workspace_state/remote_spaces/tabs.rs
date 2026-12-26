//! What a paired browser may do with the tabs of a Space.

use super::*;

impl WorkspaceService {
    /// Opens a tab in a granted space for `/app/`, as the desktop's `+`
    /// menu does. The caller has already checked the grant and the path.
    pub(crate) fn remote_open_scoped_tab(
        &self,
        app: &AppHandle,
        space_id: &str,
        tab: tyller_state::workspace::OpenTab,
        activate: bool,
        expected_stamp: &Stamp,
    ) -> Result<Option<u32>, AccessError> {
        let command = WorkspaceCommand::OpenTab {
            space_id: space_id.to_string(),
            tab,
            activate,
        };
        self.remote_open(app, space_id, command, expected_stamp)
    }

    /// Applies a command that opens a tab in `space_id`, which the caller checked.
    pub(crate) fn remote_open<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        space_id: &str,
        command: WorkspaceCommand,
        expected_stamp: &Stamp,
    ) -> Result<Option<u32>, AccessError> {
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let before = view_bytes(&session.model);
            let id = session
                .model
                .apply_for_browser(command, now())
                .map_err(apply_error)?;
            if session
                .commit_publish(
                    &app.state::<StateStream>(),
                    &[space_id.to_string()],
                    &before,
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(id)
        })
    }

    /// Opens an agent group at the space root for `/app/`'s Agents launcher.
    pub(crate) fn remote_open_agent_group(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        space_id: &str,
        title: &str,
        instances: u8,
        expected_stamp: &Stamp,
    ) -> Result<u32, AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("No such workspace."));
        }
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let cwd = session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .ok_or_else(|| AccessError::not_found("No such workspace."))?
                .meta
                .root
                .clone();
            let before = view_bytes(&session.model);
            let id = session
                .model
                .apply_for_browser(
                    WorkspaceCommand::OpenTab {
                        space_id: space_id.to_string(),
                        activate: true,
                        tab: tyller_state::workspace::OpenTab::AgentGroup {
                            cwd,
                            title: title.to_string(),
                            instances,
                        },
                    },
                    now(),
                )
                .map_err(apply_error)?
                .ok_or_else(|| AccessError::new("workspace_unavailable", "Tab was not created"))?;
            if session
                .commit_publish(
                    &app.state::<StateStream>(),
                    &[space_id.to_string()],
                    &before,
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(id)
        })
    }

    /// [`missing_tab`] for a tab the shown Space does not list.
    pub(crate) fn remote_missing_tab(&self, tab_id: u32) -> AccessError {
        self.with_session_access(|session| Ok(missing_tab(&session.model, tab_id)))
            .unwrap_or_else(|error| error)
    }

    /// Moves a tab within its space for `/app/`, whose gap counts only the
    /// tabs it sees.
    pub(crate) fn remote_reorder_tab(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        tab_id: u32,
        gap: usize,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let full = self.with_session_access(|session: &mut Session| {
            let space = session
                .model
                .spaces()
                .iter()
                .filter(|space| scope.space_ids.contains(space.meta.id.as_str()))
                .find(|space| space.tabs.iter().any(|tab| tab.id == tab_id))
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let visible: Vec<usize> = space
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, tab)| super::super::remote_visible(&tab.kind))
                .map(|(index, _)| index)
                .collect();
            full_gap(&visible, gap).ok_or_else(|| AccessError::invalid_request("invalid gap"))
        })?;
        let gap = i32::try_from(full).map_err(|_| AccessError::invalid_request("invalid gap"))?;
        self.remote_edit_tab(
            app,
            scope,
            tab_id,
            WorkspaceCommand::ReorderTabByGap { tab_id, gap },
            expected_stamp,
        )
    }

    /// Applies a pane action from `/app/` on a visible terminal tab in a
    /// granted Space. Splits need the device's tabs grant; `SetCwd` is refused.
    pub(crate) fn remote_pane<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        tab_id: u32,
        action: PaneAction,
        expected_stamp: &Stamp,
    ) -> Result<RemotePaneOutcome, AccessError> {
        if matches!(action, PaneAction::SetCwd { .. }) {
            return Err(AccessError::invalid_request(
                "cwd cannot be set from a browser",
            ));
        }
        let split = matches!(action, PaneAction::Split { .. });
        if split {
            let devices = app.state::<WebRemoteState>().devices();
            let granted = devices
                .inventory()
                .into_iter()
                .find(|device| {
                    device.id == scope.device_id && device.grant_epoch == scope.grant_epoch
                })
                .is_some_and(|device| device.grant.tabs);
            if !granted {
                return Err(AccessError::denied("tabs permission required"));
            }
        }
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let space = session
                .model
                .spaces()
                .iter()
                .filter(|space| scope.space_ids.contains(space.meta.id.as_str()))
                .find(|space| {
                    space
                        .tabs
                        .iter()
                        .any(|tab| tab.id == tab_id && super::super::remote_visible(&tab.kind))
                })
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let tab = space
                .tabs
                .iter()
                .find(|tab| tab.id == tab_id)
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let super::super::TabKind::Terminal(terminal) = &tab.kind else {
                return Err(AccessError::invalid_request("tab is not a terminal"));
            };
            let outcome = RemotePaneOutcome {
                space_id: space.meta.id.clone(),
                blocks: terminal.blocks,
                shell: terminal.shell.clone(),
                cwd: terminal.cwd.clone(),
                split,
                leaf: None,
            };
            let leaf = self
                .apply_pane(session, &app.state::<StateStream>(), tab_id, action)
                .map_err(|error| AccessError::new("workspace_unavailable", &error))?;
            Ok(RemotePaneOutcome { leaf, ..outcome })
        })
    }

    /// Applies a `MoveTab` between granted Spaces for `/app/`.
    pub(crate) fn remote_move_tab<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        tab_id: u32,
        target_space_id: &str,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let command = WorkspaceCommand::MoveTab {
            tab_id,
            target_space_id: target_space_id.to_string(),
        };
        self.remote_transfer_tab(
            app,
            scope,
            command,
            tab_id,
            Some(target_space_id),
            None,
            expected_stamp,
        )
    }

    /// Moves a tab into a new card beside another card of its Space.
    pub(crate) fn remote_split_card<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        tab_id: u32,
        target_tab_id: u32,
        edge: tyller_state::workspace::pane::PaneDirection,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let command = WorkspaceCommand::SplitCard {
            tab_id,
            target_tab_id,
            edge,
        };
        self.remote_transfer_tab(
            app,
            scope,
            command,
            tab_id,
            None,
            Some(target_tab_id),
            expected_stamp,
        )
    }

    /// Remembers the tab a page uses, so that its next new tab joins that card.
    pub(crate) fn remote_use_card(&self, space_id: &str, tab_id: u32) -> Result<(), AccessError> {
        self.with_session_access(|session: &mut Session| {
            if let Some(space) = session
                .model
                .spaces_mut()
                .iter_mut()
                .find(|space| space.meta.id == space_id)
            {
                space.use_card_of(tab_id);
            }
            Ok(())
        })
    }

    /// Applies a `PlaceTab` within or across granted Spaces for `/app/`.
    pub(crate) fn remote_place_tab<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        tab_id: u32,
        target_tab_id: u32,
        edge: tyller_state::workspace::TabEdge,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let command = WorkspaceCommand::PlaceTab {
            tab_id,
            target_tab_id,
            edge,
        };
        self.remote_transfer_tab(
            app,
            scope,
            command,
            tab_id,
            None,
            Some(target_tab_id),
            expected_stamp,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_transfer_tab<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        command: WorkspaceCommand,
        tab_id: u32,
        target_space_id: Option<&str>,
        target_tab_id: Option<u32>,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let source = session
                .model
                .spaces()
                .iter()
                .filter(|space| scope.space_ids.contains(space.meta.id.as_str()))
                .find(|space| {
                    space
                        .tabs
                        .iter()
                        .any(|tab| tab.id == tab_id && super::super::remote_visible(&tab.kind))
                })
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let source_id = source.meta.id.clone();
            let source_env = source.meta.env.clone();
            let target = if let Some(target_space_id) = target_space_id {
                if !scope.space_ids.contains(target_space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
                session
                    .model
                    .spaces()
                    .iter()
                    .find(|space| space.meta.id.as_str() == target_space_id)
                    .ok_or_else(|| AccessError::not_found("No such space."))?
            } else {
                let target_tab_id = target_tab_id
                    .ok_or_else(|| AccessError::invalid_request("missing targetTabId"))?;
                session
                    .model
                    .spaces()
                    .iter()
                    .filter(|space| scope.space_ids.contains(space.meta.id.as_str()))
                    .find(|space| {
                        space.tabs.iter().any(|tab| {
                            tab.id == target_tab_id && super::super::remote_visible(&tab.kind)
                        })
                    })
                    .ok_or_else(|| missing_tab(&session.model, target_tab_id))?
            };
            let target_id = target.meta.id.clone();
            let target_env = target.meta.env.clone();
            if source_env != target_env {
                return Err(AccessError::invalid_request(
                    "tab cannot move between environments",
                ));
            }
            let before = view_bytes(&session.model);
            session
                .model
                .apply_for_browser(command, now())
                .map_err(apply_error)?;
            if source_id != target_id {
                if let Some(space) = session
                    .model
                    .spaces()
                    .iter()
                    .find(|space| space.meta.id == target_id)
                {
                    super::super::move_pane_records(app, space, &source_id, Some(tab_id));
                }
            }
            let mut affected = vec![source_id];
            if affected[0] != target_id {
                affected.push(target_id);
            }
            if session
                .commit_publish(&app.state::<StateStream>(), &affected, &before)
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(())
        })
    }

    /// Applies a per-tab edit from `/app/` (dirty flag, preview URL,
    /// Markdown view, language, pin) to a tab it can see in a granted space.
    pub(crate) fn remote_edit_tab<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        tab_id: u32,
        command: WorkspaceCommand,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let space_id = session
                .model
                .spaces()
                .iter()
                .filter(|space| scope.space_ids.contains(space.meta.id.as_str()))
                .find(|space| {
                    space
                        .tabs
                        .iter()
                        .any(|tab| tab.id == tab_id && super::super::remote_visible(&tab.kind))
                })
                .map(|space| space.meta.id.to_string())
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let before = view_bytes(&session.model);
            session.model.apply(command, now()).map_err(apply_error)?;
            if session
                .commit_publish(&app.state::<StateStream>(), &[space_id], &before)
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(())
        })
    }
}

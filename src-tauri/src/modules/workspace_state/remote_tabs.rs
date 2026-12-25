//! Opening and closing a tab from a paired browser.

use super::*;

impl WorkspaceService {
    pub(crate) fn remote_open_tab(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        space_id: &str,
        mode: &str,
        shell: Option<String>,
        expected_stamp: &Stamp,
    ) -> Result<u32, AccessError> {
        if mode != "terminal" && mode != "blocks" && mode != "private" {
            return Err(AccessError::invalid_request("Unknown tab mode."));
        }
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("No such workspace."));
        }
        let service = self.clone();
        self.with_session_access(|session| {
            // Device/grant validated by caller BEFORE this lock; membership checked here on locked model.
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let space = session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .ok_or_else(|| AccessError::not_found("No such workspace."))?;
            let cwd = space.meta.root.clone();
            let before = view_bytes(&session.model);
            let result = session
                .model
                .apply(
                    WorkspaceCommand::OpenTab {
                        space_id: space_id.to_string(),
                        activate: false,
                        tab: OpenTab::Terminal {
                            cwd,
                            blocks: mode == "blocks",
                            private: mode == "private",
                            shell,
                        },
                    },
                    now(),
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &format!("{e:?}")))?;
            let tab_id = result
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
            Ok(tab_id)
        })
    }

    pub(crate) fn remote_close_tab<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        scope: &AccessScope,
        space_id: Option<&str>,
        tab_id: u32,
        expected_stamp: &Stamp,
        confirmed: bool,
    ) -> Result<(), AccessError> {
        let target = CloseTarget::Tab { tab_id };
        self.remote_close(app, scope, space_id, tab_id, target, expected_stamp, confirmed)
    }

    /// Closes `target`, which is `tab_id` or the main tab that holds it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn remote_close<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        scope: &AccessScope,
        space_id: Option<&str>,
        tab_id: u32,
        target: CloseTarget,
        expected_stamp: &Stamp,
        confirmed: bool,
    ) -> Result<(), AccessError> {
        let service = self.clone();
        let ptys = app.state::<PtyState>();
        let policy = app.state::<SettingsStore>().read_settings(|settings| ClosePolicy {
            confirm_running_terminal: settings.confirm_close_running_terminal,
        });
        let dispose = self
            .with_session_access(|session| {
                if &session.stamp != expected_stamp {
                    return Err(AccessError::stale_revision("Workspace changed."));
                }
                let actual_space = session
                    .model
                    .space_for_tab(tab_id)
                    .map(|space| space.meta.id.clone())
                    .ok_or_else(|| remote_spaces::missing_tab(&session.model, tab_id))?;
                if let Some(requested) = space_id {
                    if requested != actual_space {
                        return Err(remote_spaces::missing_tab(&session.model, tab_id));
                    }
                }
                if !scope.space_ids.contains(&actual_space) {
                    return Err(remote_spaces::missing_tab(&session.model, tab_id));
                }
                let plan = session
                    .model
                    .close_plan(target, policy, |leaf| {
                        ptys.pane_has_process("main", leaf)
                    })
                    .map_err(|e| match e {
                        tyller_state::workspace::WorkspaceError::UnknownTab
                        | tyller_state::workspace::WorkspaceError::UnknownSpace => {
                            AccessError::tab_gone()
                        }
                        tyller_state::workspace::WorkspaceError::LastTab => {
                            AccessError::denied("Closing the last tab would close the window.")
                        }
                        other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
                    })?;
                if plan.requires_confirmation() && !confirmed {
                    return Err(AccessError::confirmation_required(
                        "The tab needs local confirmation to close.",
                    ));
                }
                if plan.close_window {
                    return Err(AccessError::denied(
                        "Closing the window is not allowed remotely.",
                    ));
                }
                let before = view_bytes(&session.model);
                let outcome = session
                    .model
                    .apply_close(plan, policy, |leaf| ptys.pane_has_process("main", leaf))
                    .map_err(|e| AccessError::new("workspace_unavailable", &format!("{e:?}")))?;
                if outcome.close_window {
                    return Err(AccessError::denied(
                        "Closing the window is not allowed remotely.",
                    ));
                }
                if session
                    .commit_publish(
                        &app.state::<StateStream>(),
                        &outcome.affected_space_ids,
                        &before,
                    )
                    .map_err(|e| AccessError::new("workspace_unavailable", &e))?
                {
                    service.changed(session);
                }
                Ok(outcome.dispose_leaf_ids)
            })?;
        for leaf in dispose {
            ptys.stop_leaf("main", leaf);
        }
        Ok(())
    }
}

//! What a paired browser may do with a Space itself.

use super::super::coordinator_bot;
use super::*;

impl Session {
    pub(in super::super) fn has_coordinator_data(&self, space_id: &str) -> bool {
        // Check the directory removed by saving. On uncertainty, ask.
        self.model
            .spaces()
            .iter()
            .find(|s| s.meta.id == space_id)
            .is_none_or(|s| {
                let key = coordinator_bot::SpaceKey {
                    id: space_id.to_owned(),
                    root: s.meta.root.clone().unwrap_or_default(),
                };
                coordinator_bot::journal::directory(&self.path, &key)
                    .map_or(true, |dir| dir.try_exists().unwrap_or(true))
            })
    }
}

impl WorkspaceService {
    pub(crate) fn remote_path_open(
        &self,
        scope: &AccessScope,
        env: &WorkspaceEnv,
        path: &str,
    ) -> Result<PathOpenAnswer, AccessError> {
        self.with_session_access(|session| {
            path_open_answer(&session.model, &scope.space_ids, env, path)
        })
    }

    pub(crate) fn remote_rename_space(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        space_id: &str,
        name: &str,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let name = remote_name(name)?;
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let before = view_bytes(&session.model);
            session
                .model
                .apply(
                    WorkspaceCommand::RenameSpace {
                        space_id: space_id.to_string(),
                        name,
                    },
                    now(),
                )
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
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn remote_set_orchestration<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        scope: &AccessScope,
        space_id: &str,
        enabled: bool,
        expected_revision: u32,
        activation_epoch: u32,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if session.stamp.boot_id != expected_stamp.boot_id {
                return Err(AccessError::stale_revision("stale_context"));
            }
            let manage = app
                .state::<WebRemoteState>()
                .devices()
                .orchestration_grant(&scope.device_id, scope.grant_epoch, space_id)
                .is_some_and(|grant| grant.manage);
            if !manage {
                return Err(AccessError::denied("manage permission required"));
            }
            let before = view_bytes(&session.model);
            session
                .model
                .apply(
                    WorkspaceCommand::SetOrchestration {
                        space_id: space_id.to_owned(),
                        enabled,
                        expected_revision,
                        activation_epoch,
                    },
                    now(),
                )
                .map_err(|error| match error {
                    WorkspaceError::InvalidValue => AccessError::stale_revision("stale_context"),
                    other => apply_error(other),
                })?;
            if session
                .commit_orchestration(
                    &app.state::<StateStream>(),
                    &[space_id.to_string()],
                    &before,
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(())
        })
    }

    pub(crate) fn remote_set_space_root(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        space_id: &str,
        root: Option<String>,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let service = self.clone();
        self.with_session_access(|session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let before = view_bytes(&session.model);
            session
                .model
                .apply(
                    WorkspaceCommand::SetSpaceRoot {
                        space_id: space_id.to_string(),
                        root,
                    },
                    now(),
                )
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
            Ok(())
        })
    }

    pub(crate) fn remote_retarget_path(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        env: WorkspaceEnv,
        from: &str,
        to: &str,
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        use tyller_state::workspace::WorkspaceCommand;
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let command = WorkspaceCommand::RetargetPath {
                env: env.clone(),
                from: from.to_string(),
                to: to.to_string(),
            };
            let affected = session.model.affected_spaces(&command);
            for sid in &affected {
                if !scope.space_ids.contains(sid) {
                    return Err(AccessError::not_found("space not granted"));
                }
            }
            let before = view_bytes(&session.model);
            session.model.apply(command, now()).map_err(apply_error)?;
            if session
                .commit_publish(&app.state::<StateStream>(), &affected, &before)
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(())
        })
    }

    pub(crate) fn remote_reorder_spaces(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        ordered_ids: &[String],
        expected_stamp: &Stamp,
    ) -> Result<(), AccessError> {
        let service = self.clone();
        self.with_session_access(|session: &mut Session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let live: Vec<String> = session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.clone())
                .collect();
            let full = reorder_full(&live, &scope.space_ids, ordered_ids)?;
            let before = view_bytes(&session.model);
            session
                .model
                .apply(
                    WorkspaceCommand::ReorderSpaces {
                        ordered_ids: full.clone(),
                    },
                    now(),
                )
                .map_err(apply_error)?;
            if session
                .commit_publish(&app.state::<StateStream>(), &full, &before)
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(())
        })
    }

    pub(crate) fn is_deleted(&self, space_id: &str) -> bool {
        self.with_session(|s| {
            Ok(!s
                .model
                .spaces()
                .iter()
                .any(|space| space.meta.id == space_id))
        })
        .unwrap_or(false)
    }

    /// Finds the spaces for the page `label`, see [`page_spaces`].
    pub(crate) fn remote_host_spaces(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        page: &PageLooks<'_>,
        seen: &std::sync::Mutex<HashMap<String, String>>,
    ) -> Result<PageSpaces, AccessError> {
        self.with_session_access(|session| {
            let before = view_bytes(&session.model);
            let found = page_spaces(&mut session.model, page, &mut seen.lock().unwrap(), |id| {
                scope.space_ids.contains(id)
            });
            if let PageSpaces::Took(ids) = &found {
                if session
                    .commit_publish(&app.state::<StateStream>(), ids, &before)
                    .map_err(|e| AccessError::new("workspace_unavailable", &e))?
                {
                    self.changed(session);
                }
            }
            Ok(found)
        })
    }

    /// Returns the page's spaces to main, or how many tabs hold it back.
    pub(crate) fn remote_leave_page(
        &self,
        app: &AppHandle,
        label: &str,
    ) -> Result<u32, AccessError> {
        self.with_session_access(|session| {
            let before = view_bytes(&session.model);
            let ids = match session.model.leave_page(label) {
                Ok(ids) => ids,
                Err(stay) => return Ok(stay),
            };
            if session
                .commit_publish(&app.state::<StateStream>(), &ids, &before)
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                self.changed(session);
            }
            Ok(0)
        })
    }

    /// Applies `CreateSpace` at a root the caller has already confined under a
    /// granted space, then adds the new space to the device's grants without
    /// bumping its epoch, so the creating session stays alive.
    pub(crate) fn remote_create_space(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        name: &str,
        (root, env): (&str, WorkspaceEnv),
        label: &str,
        expected_stamp: Option<&Stamp>,
    ) -> Result<(String, u64), AccessError> {
        let name = remote_name(name)?;
        let service = self.clone();
        let space_id = self.with_session_access(|session: &mut Session| {
            if expected_stamp.is_some_and(|stamp| stamp != &session.stamp) {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let before_ids: BTreeSet<String> = session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.clone())
                .collect();
            let before = view_bytes(&session.model);
            session
                .model
                .apply_for_browser(
                    WorkspaceCommand::CreateSpace {
                        name,
                        root: Some(root.to_string()),
                        env,
                    },
                    now(),
                )
                .map_err(apply_error)?;
            let new_id = session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.clone())
                .find(|id| !before_ids.contains(id))
                .ok_or_else(|| {
                    AccessError::new("workspace_unavailable", "Space was not created")
                })?;
            // A space belongs to the page that made it.
            if let Some(space) = session
                .model
                .spaces_mut()
                .iter_mut()
                .find(|s| s.meta.id == new_id)
            {
                space.meta.view = Some(label.to_string());
            }
            if session
                .commit_publish(
                    &app.state::<StateStream>(),
                    std::slice::from_ref(&new_id),
                    &before,
                )
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(new_id)
        })?;
        app.state::<WebRemoteState>()
            .devices()
            .add_space(&scope.device_id, &space_id, scope.grant_epoch)
            .map_err(|error| {
                if error.starts_with("stale_epoch") {
                    AccessError::grant_changed()
                } else if error.starts_with("unknown_device") {
                    AccessError::unauthenticated()
                } else {
                    AccessError::new("workspace_unavailable", &error)
                }
            })?;
        log::info!(
            "remote createSpace device={} space={}",
            scope.device_id,
            space_id
        );
        Ok((space_id, scope.grant_epoch))
    }

    pub(crate) fn remote_remove_space<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        scope: &AccessScope,
        space_id: &str,
        confirmed: bool,
        expected_stamp: &Stamp,
    ) -> Result<serde_json::Value, AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        // Validate the grant epoch before touching anything, so a stale
        // scope fails without deleting the space.
        if !app
            .state::<WebRemoteState>()
            .devices()
            .device_epoch_ok(&scope.device_id, scope.grant_epoch)
        {
            return Err(AccessError::grant_changed());
        }
        let ptys = app.state::<crate::modules::pty::PtyState>();
        let policy = ClosePolicy {
            confirm_running_terminal: true,
        };
        // Apply.
        let service = self.clone();
        let outcome = self.with_session_access(|session| {
            if &session.stamp != expected_stamp {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            let mut plan = session
                .model
                .close_plan(
                    CloseTarget::Space {
                        space_id: space_id.to_string(),
                    },
                    policy,
                    |leaf| ptys.pane_has_process("main", leaf),
                )
                .map_err(|error| match error {
                    WorkspaceError::LastSpace => {
                        AccessError::invalid_request("last space cannot be removed")
                    }
                    other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
                })?;
            let open = plan.close_tab_ids.len();
            if !confirmed && session.confirm_space(&plan.target, open) {
                // The page reads the number from the front.
                return Err(AccessError::confirmation_required(&format!(
                    "{open} open tabs"
                )));
            }
            plan.base = Some(session.stamp.clone());
            let before = view_bytes(&session.model);
            let outcome = session
                .model
                .apply_close(plan, policy, |leaf| ptys.pane_has_process("main", leaf))
                .map_err(|error| match error {
                    WorkspaceError::LastSpace => {
                        AccessError::invalid_request("last space cannot be removed")
                    }
                    other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
                })?;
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
            Ok(outcome)
        })?;
        for leaf in outcome.dispose_leaf_ids {
            ptys.stop_leaf("main", leaf);
        }
        // Update device grant: remove space from granted set without bumping
        // the epoch, so the deleting session stays alive. Revocation from the
        // desktop still bumps the epoch via assign_checked and disconnects.
        app.state::<WebRemoteState>()
            .devices()
            .remove_space(&scope.device_id, space_id, scope.grant_epoch)
            .map_err(|error| {
                if error.starts_with("stale_epoch") {
                    AccessError::grant_changed()
                } else if error.starts_with("unknown_device") {
                    AccessError::unauthenticated()
                } else {
                    AccessError::new("workspace_unavailable", &error)
                }
            })?;
        log::info!(
            "remote removeSpace device={} space={}",
            scope.device_id,
            space_id
        );
        Ok(serde_json::Value::Null)
    }
}

//! Scoped space management for a paired browser (`workspace_command`
//! `renameSpace` / `reorderSpaces` / `createSpace`). Modelled on
//! `remote_open_tab`: validate under the grant, apply, publish, autosave.

use std::collections::{BTreeSet, HashMap};

use tauri::{AppHandle, Manager as _};
use tyller_state::workspace::close::{ClosePolicy, CloseTarget};
use tyller_state::workspace::pane::PaneAction;
use tyller_state::workspace::{Stamp, Workspace, WorkspaceCommand, WorkspaceEnv, WorkspaceError};

use super::{now, view_bytes, Session, WorkspaceService};
use crate::modules::state_stream::StateStream;
use crate::modules::web_remote::access::{AccessError, AccessScope};
use crate::modules::web_remote::app::sessions::label_is_of_device;
use crate::modules::web_remote::WebRemoteState;

/// The gap among all of a space's tabs for a gap among the ones `/app/`
/// sees (`visible`, in order, as indexes into the full list).
pub(crate) fn full_gap(visible: &[usize], gap: usize) -> Option<usize> {
    match visible.get(gap) {
        Some(&index) => Some(index),
        None if gap == visible.len() => visible.last().map(|&last| last + 1),
        None => None,
    }
}

/// `1..=64` chars after trim, no control characters.
pub(crate) fn remote_name(name: &str) -> Result<String, AccessError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
        return Err(AccessError::invalid_request("invalid space name"));
    }
    Ok(trimmed.to_string())
}

/// Full order from the granted subset: ungranted ids keep their slot,
/// granted slots take the next requested id. `requested` must be exactly
/// {granted ∩ live}, without duplicates.
pub(crate) fn reorder_full(
    live: &[String],
    granted: &BTreeSet<String>,
    requested: &[String],
) -> Result<Vec<String>, AccessError> {
    let granted_live: BTreeSet<&str> = live
        .iter()
        .map(String::as_str)
        .filter(|id| granted.contains(*id))
        .collect();
    let requested_set: BTreeSet<&str> = requested.iter().map(String::as_str).collect();
    if requested_set.len() != requested.len() || requested_set != granted_live {
        return Err(AccessError::invalid_request(
            "orderedIds must list exactly the granted spaces",
        ));
    }
    let mut next = requested.iter();
    Ok(live
        .iter()
        .map(|id| {
            if granted.contains(id) {
                next.next().cloned().unwrap_or_else(|| id.clone())
            } else {
                id.clone()
            }
        })
        .collect())
}

fn apply_error(error: WorkspaceError) -> AccessError {
    match error {
        WorkspaceError::UnknownSpace | WorkspaceError::UnknownTab => {
            AccessError::not_found("No such space.")
        }
        other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
    }
}

/// Why a browser may not act on the tab it named. `tab_gone` only when no Space
/// holds it: the browser drops that action without a word.
pub(super) fn missing_tab(model: &tyller_state::workspace::Workspace, tab_id: u32) -> AccessError {
    if model.space_for_tab(tab_id).is_none() {
        return AccessError::tab_gone();
    }
    AccessError::not_found("That tab is in another Space, or this device may not use it.")
}

/// Result of a browser pane action: `leaf` is the new leaf for `Split`.
#[derive(Debug)]
pub(crate) struct RemotePaneOutcome {
    pub space_id: String,
    pub blocks: bool,
    pub shell: Option<String>,
    pub cwd: Option<String>,
    pub split: bool,
    pub leaf: Option<u32>,
}

/// What the host tells a browser about a Replace target: whether the path is
/// open as an editor or markdown tab, and whether any such tab is in a Space
/// the device is not granted. Only these booleans leave the host; no titles,
/// paths or Space names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathOpenAnswer {
    pub open: bool,
    pub another_space: bool,
}

/// Answers whether `path` is open for `env`, reusing the desktop's close plan
/// query. A tab in a Space outside `granted` is reported only as another Space.
pub(crate) fn path_open_answer(
    model: &tyller_state::workspace::Workspace,
    granted: &BTreeSet<String>,
    env: &WorkspaceEnv,
    path: &str,
) -> Result<PathOpenAnswer, AccessError> {
    let policy = ClosePolicy {
        confirm_running_terminal: false,
    };
    let mut answer = PathOpenAnswer {
        open: false,
        another_space: false,
    };
    for dirty in [false, true] {
        let plan = model
            .close_plan(
                CloseTarget::DeletedPaths {
                    env: env.clone(),
                    paths: vec![path.to_string()],
                    dirty,
                },
                policy,
                |_| false,
            )
            .map_err(|error| match error {
                WorkspaceError::InvalidValue => AccessError::invalid_request("invalid path"),
                other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
            })?;
        for space_id in &plan.affected_space_ids {
            answer.open = true;
            if !granted.contains(space_id) {
                answer.another_space = true;
            }
        }
    }
    Ok(answer)
}

/// A page that asks which spaces it shows.
pub(crate) struct PageLooks<'a> {
    pub label: &'a str,
    pub device_id: &'a str,
    pub headless: bool,
    /// The device's closed or sleeping tabs, the last one first.
    pub closed: &'a [String],
    /// The space the page shows now.
    pub shown: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum PageSpaces {
    Shown,
    Took(Vec<String>),
    /// Another tab of the device has the space this page showed.
    Taken(String),
    None,
}

/// A page that shows no space takes main's on a headless host, where nobody
/// sees them, else those of a closed tab of the same device. A page that finds
/// its own space in another tab of the device takes nothing: `seen` holds what
/// each page showed last.
fn page_spaces(
    model: &mut Workspace,
    page: &PageLooks<'_>,
    seen: &mut HashMap<String, String>,
    allowed: impl Fn(&str) -> bool,
) -> PageSpaces {
    let mut hosted =
        model.spaces().iter().filter(|s| s.meta.window() == page.label && allowed(&s.meta.id));
    if let Some(first) = hosted.next() {
        let id = std::iter::once(first)
            .chain(hosted)
            .find(|s| Some(s.meta.id.as_str()) == page.shown)
            .unwrap_or(first)
            .meta
            .id
            .clone();
        seen.retain(|_, id| model.spaces().iter().any(|s| &s.meta.id == id));
        seen.insert(page.label.to_owned(), id);
        return PageSpaces::Shown;
    }
    let elsewhere = seen.get(page.label).filter(|id| {
        allowed(id)
            && model.spaces().iter().any(|s| {
                &s.meta.id == *id && label_is_of_device(s.meta.window(), page.device_id)
            })
    });
    if let Some(id) = elsewhere {
        return PageSpaces::Taken(id.clone());
    }
    let from = page.headless.then_some("main").into_iter().chain(page.closed.iter().map(String::as_str));
    for from in from.filter(|from| *from != page.label) {
        let ids = model.host_spaces_of(from, page.label, &allowed);
        if !ids.is_empty() {
            return PageSpaces::Took(ids);
        }
    }
    PageSpaces::None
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
                .commit_publish(&app.state::<StateStream>(), &[space_id.to_string()], &before)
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
                    WorkspaceError::InvalidValue => {
                        AccessError::stale_revision("stale_context")
                    }
                    other => apply_error(other),
                })?;
            if session
                .commit_orchestration(&app.state::<StateStream>(), &[space_id.to_string()], &before)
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
                .commit_publish(&app.state::<StateStream>(), &[space_id.to_string()], &before)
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
            session
                .model
                .apply(command, now())
                .map_err(apply_error)?;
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
        self.with_session(|s| Ok(!s.model.spaces().iter().any(|space| space.meta.id == space_id)))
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
            let found = page_spaces(
                &mut session.model,
                page,
                &mut seen.lock().unwrap(),
                |id| scope.space_ids.contains(id),
            );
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
    pub(crate) fn remote_leave_page(&self, app: &AppHandle, label: &str) -> Result<u32, AccessError> {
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
                .ok_or_else(|| AccessError::new("workspace_unavailable", "Space was not created"))?;
            // A space belongs to the page that made it.
            if let Some(space) = session.model.spaces_mut().iter_mut().find(|s| s.meta.id == new_id) {
                space.meta.view = Some(label.to_string());
            }
            if session
                .commit_publish(&app.state::<StateStream>(), std::slice::from_ref(&new_id), &before)
                .map_err(|e| AccessError::new("workspace_unavailable", &e))?
            {
                service.changed(session);
            }
            Ok(new_id)
        })?;
        app
            .state::<WebRemoteState>()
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
        app.state::<crate::modules::web_remote::WebRemoteState>()
            .devices()
            .assign_checked(&scope.device_id, scope.grant_epoch, scope.space_ids.clone())
            .map_err(|error| {
                if error.starts_with("stale_epoch") {
                    AccessError::grant_changed()
                } else {
                    AccessError::new("workspace_unavailable", &error)
                }
            })?;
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
            if open > 0 && !confirmed {
                // The page reads the number from the front.
                return Err(AccessError::confirmation_required(&format!("{open} open tabs")));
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
                .commit_publish(&app.state::<StateStream>(), &outcome.affected_space_ids, &before)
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
        let command = WorkspaceCommand::OpenTab { space_id: space_id.to_string(), tab, activate };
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
                .commit_publish(&app.state::<StateStream>(), &[space_id.to_string()], &before)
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
                .commit_publish(&app.state::<StateStream>(), &[space_id.to_string()], &before)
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
                .filter(|(_, tab)| super::remote_visible(&tab.kind))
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
            return Err(AccessError::invalid_request("cwd cannot be set from a browser"));
        }
        let split = matches!(action, PaneAction::Split { .. });
        if split {
            let devices = app.state::<WebRemoteState>().devices();
            let granted = devices
                .inventory()
                .into_iter()
                .find(|device| device.id == scope.device_id && device.grant_epoch == scope.grant_epoch)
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
                    space.tabs.iter().any(|tab| {
                        tab.id == tab_id && super::remote_visible(&tab.kind)
                    })
                })
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let tab = space
                .tabs
                .iter()
                .find(|tab| tab.id == tab_id)
                .ok_or_else(|| missing_tab(&session.model, tab_id))?;
            let super::TabKind::Terminal(terminal) = &tab.kind else {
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
        self.remote_transfer_tab(app, scope, command, tab_id, Some(target_space_id), None, expected_stamp)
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
        let command = WorkspaceCommand::SplitCard { tab_id, target_tab_id, edge };
        self.remote_transfer_tab(app, scope, command, tab_id, None, Some(target_tab_id), expected_stamp)
    }

    /// Remembers the tab a page uses, so that its next new tab joins that card.
    pub(crate) fn remote_use_card(&self, space_id: &str, tab_id: u32) -> Result<(), AccessError> {
        self.with_session_access(|session: &mut Session| {
            if let Some(space) =
                session.model.spaces_mut().iter_mut().find(|space| space.meta.id == space_id)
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
        self.remote_transfer_tab(app, scope, command, tab_id, None, Some(target_tab_id), expected_stamp)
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
                    space.tabs.iter().any(|tab| {
                        tab.id == tab_id && super::remote_visible(&tab.kind)
                    })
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
                            tab.id == target_tab_id && super::remote_visible(&tab.kind)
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
                    super::move_pane_records(app, space, &source_id, Some(tab_id));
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
                        .any(|tab| tab.id == tab_id && super::remote_visible(&tab.kind))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn session(path: PathBuf) -> Session {
        let mut model = tyller_state::workspace::Workspace::new();
        tyller_state::workspace::persistence::boot_workspace(
            &mut model,
            tyller_state::workspace::persistence::BootOptions {
                explicit_launch_dir: Some("/launch".into()),
                launch_dir: None,
                home: None,
                restored_home: None,
                default_env: WorkspaceEnv::Local,
                now: 1.0,
            },
        )
        .unwrap();
        Session {
            model,
            path,
            pending_plans: Default::default(),
            generation: 1,
            saved: 0,
            deadline: std::time::Instant::now(),
            scheduled: false,
            stamp: tyller_state::workspace::Stamp::new(tyller_state::workspace::BootId("test-boot".into())),
            pty_base: None,
        }
    }

    #[test]
    fn path_open_answer_uses_close_plan_and_hides_other_spaces() {
        use tyller_state::workspace::{OpenTab, WorkspaceCommand};
        let temp = tempfile::tempdir().unwrap();
        let mut sess = session(temp.path().join("ws.json"));
        let a = sess.model.spaces()[0].meta.id.clone();
        sess.model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: a.clone(),
                    tab: OpenTab::Editor {
                        path: "/a".into(),
                        pin: true,
                    },
                    activate: true,
                },
                1.0,
            )
            .unwrap();
        sess.model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Other".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                2.0,
            )
            .unwrap();
        let b = sess.model.spaces()[1].meta.id.clone();
        sess.model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: b.clone(),
                    tab: OpenTab::Markdown {
                        path: "/work/notes.md".into(),
                    },
                    activate: false,
                },
                3.0,
            )
            .unwrap();
        sess.model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Dirty".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                4.0,
            )
            .unwrap();
        let c = sess.model.spaces()[2].meta.id.clone();
        sess.model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: c.clone(),
                    tab: OpenTab::Editor {
                        path: "/dirty.ts".into(),
                        pin: true,
                    },
                    activate: false,
                },
                5.0,
            )
            .unwrap();
        let dirty_tab = sess.model.spaces()[2]
            .tabs
            .iter()
            .find(|tab| matches!(tab.kind, tyller_state::workspace::TabKind::Editor { .. }))
            .unwrap()
            .id;
        sess.model
            .apply(
                WorkspaceCommand::SetEditorDirty {
                    tab_id: dirty_tab,
                    dirty: true,
                },
                6.0,
            )
            .unwrap();
        sess.model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Remote".into(),
                    root: None,
                    env: WorkspaceEnv::Ssh {
                        host: tyller_state::workspace::SshHost::try_from("box".to_string()).unwrap(),
                    },
                },
                7.0,
            )
            .unwrap();
        let d = sess.model.spaces()[3].meta.id.clone();
        sess.model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: d.clone(),
                    tab: OpenTab::Editor {
                        path: "/remote.ts".into(),
                        pin: true,
                    },
                    activate: false,
                },
                8.0,
            )
            .unwrap();

        let granted: BTreeSet<String> = [a.clone(), b.clone()].into_iter().collect();
        assert_eq!(
            path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/a").unwrap(),
            PathOpenAnswer { open: true, another_space: false }
        );
        assert_eq!(
            path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/work").unwrap(),
            PathOpenAnswer { open: true, another_space: false }
        );
        assert_eq!(
            path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/dirty.ts").unwrap(),
            PathOpenAnswer { open: true, another_space: true }
        );
        assert_eq!(
            path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "/remote.ts").unwrap(),
            PathOpenAnswer { open: false, another_space: false }
        );
        let ssh_env = WorkspaceEnv::Ssh {
            host: tyller_state::workspace::SshHost::try_from("box".to_string()).unwrap(),
        };
        assert_eq!(
            path_open_answer(&sess.model, &granted, &ssh_env, "/a").unwrap(),
            PathOpenAnswer { open: false, another_space: false }
        );
        assert_eq!(
            path_open_answer(&sess.model, &granted, &ssh_env, "/remote.ts").unwrap(),
            PathOpenAnswer { open: true, another_space: true }
        );
        let ssh_granted: BTreeSet<String> = [d.clone()].into_iter().collect();
        assert_eq!(
            path_open_answer(&sess.model, &ssh_granted, &ssh_env, "/remote.ts").unwrap(),
            PathOpenAnswer { open: true, another_space: false }
        );
        assert_eq!(
            path_open_answer(&sess.model, &granted, &WorkspaceEnv::Local, "").unwrap_err().code,
            "invalid_request"
        );

        let unbooted = WorkspaceService::default();
        let scope = AccessScope {
            device_id: "d1".into(),
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: 0,
            space_ids: granted,
        };
        assert_eq!(
            unbooted
                .remote_path_open(&scope, &WorkspaceEnv::Local, "/a")
                .unwrap_err()
                .code,
            "workspace_unavailable"
        );
    }

    #[test]
    fn app_gap_maps_past_hidden_tabs() {
        // Full list: 0 visible, 1 private, 2 visible, 3 private.
        let visible = [0, 2];
        assert_eq!(full_gap(&visible, 0), Some(0));
        assert_eq!(full_gap(&visible, 1), Some(2));
        assert_eq!(full_gap(&visible, 2), Some(3));
        assert_eq!(full_gap(&visible, 3), None);
        assert_eq!(full_gap(&[], 0), None);
    }

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn reorder_must_list_exactly_granted() {
        let live = ids(&["a", "b", "c", "d"]);
        let granted: BTreeSet<String> = ids(&["a", "c"]).into_iter().collect();
        // Missing one granted, extra ungranted, duplicate -> all invalid.
        let err = reorder_full(&live, &granted, &ids(&["a"])).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let err = reorder_full(&live, &granted, &ids(&["a", "b", "c"])).unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let err = reorder_full(&live, &granted, &ids(&["a", "a"])).unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn reorder_keeps_ungranted_slots() {
        let live = ids(&["a", "b", "c", "d"]);
        let granted: BTreeSet<String> = ids(&["a", "c"]).into_iter().collect();
        let full = reorder_full(&live, &granted, &ids(&["c", "a"])).unwrap();
        assert_eq!(full, ids(&["c", "b", "a", "d"]));
    }

    #[test]
    fn a_page_takes_the_spaces_of_a_closed_tab_of_its_device_only() {
        let (old, new, other) = ("remote-aa-1", "remote-aa-2", "remote-bb-1");
        let mut model = Workspace::new();
        for name in ["one", "two", "three"] {
            let (name, root, env) = (name.into(), None, WorkspaceEnv::Local);
            model.apply(WorkspaceCommand::CreateSpace { name, root, env }, 1.0).unwrap();
        }
        let id: Vec<String> = model.spaces().iter().map(|s| s.meta.id.clone()).collect();
        let mut views = [None, Some(old), Some(other)].into_iter();
        for space in model.spaces_mut() {
            space.meta.view = views.next().flatten().map(String::from);
        }
        let mut seen = HashMap::new();
        let mut look = |model: &mut Workspace, label: &str, closed: &[&str]| {
            let closed = ids(closed);
            let page = PageLooks { label, device_id: "aa", headless: false, closed: &closed, shown: None };
            page_spaces(model, &page, &mut seen, |_| true)
        };
        assert_eq!(look(&mut model, old, &[]), PageSpaces::Shown);
        // The first tab is still connected: nothing of it, main or the other device.
        assert_eq!(look(&mut model, new, &[]), PageSpaces::None);
        assert_eq!(look(&mut model, new, &[old]), PageSpaces::Took(vec![id[1].clone()]));
        assert_eq!(look(&mut model, new, &[]), PageSpaces::Shown);
        // The first tab wakes: it is told, also when the new one sleeps by now.
        assert_eq!(look(&mut model, old, &[new]), PageSpaces::Taken(id[1].clone()));
        // Back on main it is nobody's in particular: no question any more.
        model.reset_space_views_of(new);
        assert_eq!(look(&mut model, old, &[]), PageSpaces::None);
        let windows: Vec<&str> = model.spaces().iter().map(|s| s.meta.window()).collect();
        assert_eq!(windows, ["main", "main", other]);
    }

    #[test]
    fn remote_remove_space_stale_epoch_deletes_nothing() {
        use crate::modules::web_remote::WebRemoteState;
        use crate::modules::pty::PtyState;
        use crate::modules::state_stream::StateStream;
        use crate::modules::web_remote::access::AccessScope;
        use tauri::test::{mock_builder, mock_context, noop_assets};
        use tyller_state::workspace::{BootId, Stamp, WorkspaceCommand, WorkspaceEnv};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ws.json");
        let mut sess = session(path.clone());
        // Add a second space so removal is not "last space".
        sess.model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Other".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                2.0,
            )
            .unwrap();
        let space_id = sess.model.spaces()[0].meta.id.clone();
        let stamp = sess.stamp.clone();

        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(sess);

        let web_state = WebRemoteState::default();
        let (device, _) = web_state
            .devices()
            .add_with_grant_and_spaces(
                "phone",
                crate::modules::web_remote::Grant::ALL,
                std::collections::BTreeSet::from([space_id.clone()]),
            );

        let app = mock_builder()
            .manage(service.clone())
            .manage(web_state)
            .manage(StateStream::default())
            .manage(PtyState::default())
            .build(mock_context(noop_assets()))
            .unwrap();

        let scope = AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: 0, // stale
            space_ids: std::collections::BTreeSet::from([space_id.clone()]),
        };
        let err = service
            .remote_remove_space(app.handle(), &scope, &space_id, true, &stamp)
            .unwrap_err();
        assert_eq!(err.code, "grant_changed");
        // space still present
        let present = service
            .with_session(|s| Ok(s.model.spaces().iter().any(|sp| sp.meta.id == space_id)))
            .unwrap();
        assert!(present);

        let scope_ok = AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: 1,
            space_ids: std::collections::BTreeSet::from([space_id.clone()]),
        };
        let err = service
            .remote_remove_space(app.handle(), &scope_ok, &space_id, false, &stamp)
            .unwrap_err();
        assert_eq!((err.code.as_str(), err.message.as_str()), ("confirmation_required", "1 open tabs"));
        let result = service
            .remote_remove_space(app.handle(), &scope_ok, &space_id, true, &stamp)
            .unwrap();
        assert_eq!(result, serde_json::Value::Null);
        let present = service
            .with_session(|s| Ok(s.model.spaces().iter().any(|sp| sp.meta.id == space_id)))
            .unwrap();
        assert!(!present);
        // epoch rose
        let epoch = app
            .state::<WebRemoteState>()
            .devices()
            .authenticate("")
            .map(|c| c.grant_epoch);
        // device epoch via inventory
        let inv = app.state::<WebRemoteState>().devices().inventory();
        // Self-deletion keeps the grant epoch unchanged.
        assert_eq!(inv[0].grant_epoch, 1);
        let _ = epoch;
        let _ = Stamp::new(BootId("x".into()));
    }

    #[test]
    fn remote_close_tab_confirmation_contract() {
        use crate::modules::pty::PtyState;
        use crate::modules::state_stream::StateStream;
        use crate::modules::web_remote::WebRemoteState;
        use crate::modules::web_remote::access::AccessScope;
        use tauri::test::{mock_builder, mock_context, noop_assets};
        use tyller_state::workspace::WorkspaceCommand;
        use tempfile::tempdir;

        let temp = tempdir().unwrap();
        let path = temp.path().join("ws.json");
        let mut sess = session(path.clone());
        // open a file so there is an editor tab
        let space_id = sess.model.spaces()[0].meta.id.clone();
        sess.model
            .apply(
                WorkspaceCommand::OpenTab {
                    space_id: space_id.clone(),
                    tab: tyller_state::workspace::OpenTab::Editor {
                        path: "/launch/main.rs".to_owned(),
                        pin: true,
                    },
                    activate: true,
                },
                1.0,
            )
            .unwrap();
        let tab_id = sess.model.spaces()[0]
            .tabs
            .iter()
            .find(|t| matches!(t.kind, tyller_state::workspace::TabKind::Editor { .. }))
            .unwrap()
            .id;
        sess.model
            .apply(WorkspaceCommand::SetEditorDirty { tab_id, dirty: true }, 0.0)
            .unwrap();
        let stamp = sess.stamp.clone();

        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(sess);

        let web_state = WebRemoteState::default();
        let (device, token) = web_state
            .devices()
            .add_with_grant_and_spaces(
                "phone",
                crate::modules::web_remote::Grant::ALL,
                std::collections::BTreeSet::from([space_id.clone()]),
            );
        let caller = web_state.devices().authenticate(&token).unwrap();
        let grant_epoch = caller.grant_epoch;

        let settings_dir = tempdir().unwrap();
        let settings_store = tyller_state::settings_store::SettingsStore::load(settings_dir.path(), |_, _| {}).unwrap();
        let app = mock_builder()
            .manage(service.clone())
            .manage(web_state)
            .manage(StateStream::default())
            .manage(PtyState::default())
            .manage(settings_store)
            .build(mock_context(noop_assets()))
            .unwrap();

        let scope = AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch,
            space_ids: std::collections::BTreeSet::from([space_id.clone()]),
        };

        // tab in a space not granted to the device is rejected even with confirmed
        let err = service
            .remote_close_tab(app.handle(), &scope, Some("space-other"), tab_id, &stamp, true)
            .unwrap_err();
        assert_eq!(err.code, "not_found");

        // without confirmed: rejected, tab remains
        let err = service
            .remote_close_tab(app.handle(), &scope, Some(&space_id), tab_id, &stamp, false)
            .unwrap_err();
        assert_eq!(err.code, "confirmation_required");
        let still_there = service
            .with_session(|s| Ok(s.model.spaces()[0].tabs.iter().any(|t| t.id == tab_id)))
            .unwrap();
        assert!(still_there);

        // with confirmed: closed
        service
            .remote_close_tab(app.handle(), &scope, Some(&space_id), tab_id, &stamp, true)
            .unwrap();
        let gone = !service
            .with_session(|s| Ok(s.model.spaces()[0].tabs.iter().any(|t| t.id == tab_id)))
            .unwrap();
        assert!(gone);

        // a second page closes the same tab: nothing is left to close
        let stamp = service.remote_stamp().unwrap();
        let err = service
            .remote_close_tab(app.handle(), &scope, Some(&space_id), tab_id, &stamp, true)
            .unwrap_err();
        assert_eq!(err.code, "tab_gone");
    }

    #[test]
    fn remote_name_trims_and_rejects_bad_names() {
        assert_eq!(remote_name("  Space 1 ").unwrap(), "Space 1");
        for bad in ["", "   ", &"x".repeat(65), "bad\nname"] {
            assert_eq!(remote_name(bad).unwrap_err().code, "invalid_request");
        }
        assert_eq!(remote_name(&"x".repeat(64)).unwrap().len(), 64);
    }

    struct PaneFixture {
        app: tauri::App<tauri::test::MockRuntime>,
        service: WorkspaceService,
        scope: AccessScope,
        space_a: String,
        space_b: String,
        tab_a: u32,
        tab_b: u32,
        stamp: Stamp,
        _dir: tempfile::TempDir,
    }

    fn pane_fixture(grant: crate::modules::web_remote::Grant) -> PaneFixture {
        use crate::modules::pty::PtyState;
        use crate::modules::web_remote::WebRemoteState;
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ws.json");
        let mut sess = session(path);
        let space_a = sess.model.spaces()[0].meta.id.clone();
        let tab_a = sess.model.spaces()[0].tabs[0].id;
        sess.model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Other".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                2.0,
            )
            .unwrap();
        let space_b = sess.model.spaces()[1].meta.id.clone();
        let tab_b = sess.model.spaces()[1].tabs[0].id;
        let stamp = sess.stamp.clone();
        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(sess);
        let web = WebRemoteState::default();
        let (device, token) = web.devices().add_with_grant_and_spaces(
            "browser",
            grant,
            [space_a.clone(), space_b.clone()].into(),
        );
        let epoch = web.devices().authenticate(&token).unwrap().grant_epoch;
        let scope = AccessScope {
            device_id: device.id,
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: epoch,
            space_ids: [space_a.clone(), space_b.clone()].into(),
        };
        let app = mock_builder()
            .manage(service.clone())
            .manage(web)
            .manage(StateStream::default())
            .manage(PtyState::default())
            .build(mock_context(noop_assets()))
            .unwrap();
        PaneFixture {
            app,
            service,
            scope,
            space_a,
            space_b,
            tab_a,
            tab_b,
            stamp,
            _dir: dir,
        }
    }

    #[test]
    fn a_closed_tab_is_gone_and_one_out_of_reach_is_not() {
        let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
        let app = fixture.app.handle();
        let focus = PaneAction::Cycle { forward: true };
        let only_b = AccessScope {
            space_ids: [fixture.space_b.clone()].into(),
            ..fixture.scope.clone()
        };
        for (scope, tab, code) in [
            (&fixture.scope, 999, "tab_gone"),
            (&only_b, fixture.tab_a, "not_found"),
        ] {
            let (service, stamp) = (&fixture.service, &fixture.stamp);
            let edge = tyller_state::workspace::TabEdge::Before;
            for error in [
                service.remote_pane(app, scope, tab, focus.clone(), stamp).unwrap_err(),
                service.remote_move_tab(app, scope, tab, &fixture.space_b, stamp).unwrap_err(),
                service.remote_place_tab(app, scope, tab, fixture.tab_b, edge, stamp).unwrap_err(),
                service.remote_place_tab(app, scope, fixture.tab_b, tab, edge, stamp).unwrap_err(),
                service.remote_missing_tab(tab),
            ] {
                assert_eq!(error.code, code, "{}", error.message);
                assert!(error.message.ends_with('.'), "{}", error.message);
            }
        }
    }

    #[test]
    fn remote_pane_splits_with_tabs_grant_and_refuses_without_it() {
        use tyller_state::workspace::pane::SplitDir;
        let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
        let leaf = fixture
            .service
            .remote_pane(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                PaneAction::Split { direction: SplitDir::Row },
                &fixture.stamp,
            )
            .unwrap();
        assert!(leaf.split);
        assert!(leaf.leaf.is_some());
        let leaves = fixture
            .service
            .with_session(|s| {
                let space = s.model.spaces().iter().find(|s| s.meta.id == fixture.space_a).unwrap();
                let tyller_state::workspace::TabKind::Terminal(terminal) = &space.tabs[0].kind else {
                    panic!("terminal tab");
                };
                Ok(terminal.tree.leaf_ids().len())
            })
            .unwrap();
        assert_eq!(leaves, 2);

        let refused = pane_fixture(crate::modules::web_remote::Grant {
            input: true,
            tabs: false,
            app: false,
        });
        let err = refused
            .service
            .remote_pane(
                refused.app.handle(),
                &refused.scope,
                refused.tab_a,
                PaneAction::Split { direction: SplitDir::Row },
                &refused.stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "forbidden");
        let leaves = refused
            .service
            .with_session(|s| {
                let space = s.model.spaces().iter().find(|s| s.meta.id == refused.space_a).unwrap();
                let tyller_state::workspace::TabKind::Terminal(terminal) = &space.tabs[0].kind else {
                    panic!("terminal tab");
                };
                Ok(terminal.tree.leaf_ids().len())
            })
            .unwrap();
        assert_eq!(leaves, 1);
    }

    #[test]
    fn remote_pane_refuses_ungranted_space_stale_stamp_and_set_cwd() {
        use tyller_state::workspace::pane::SplitDir;
        let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
        let other_only = AccessScope {
            space_ids: [fixture.space_b.clone()].into_iter().collect(),
            ..fixture.scope.clone()
        };
        let err = fixture
            .service
            .remote_pane(
                fixture.app.handle(),
                &other_only,
                fixture.tab_a,
                PaneAction::Cycle { forward: true },
                &fixture.stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "not_found");
        let stale = Stamp { rev: "999".into(), ..fixture.stamp.clone() };
        let err = fixture
            .service
            .remote_pane(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                PaneAction::Cycle { forward: true },
                &stale,
            )
            .unwrap_err();
        assert_eq!(err.code, "stale_revision");
        let err = fixture
            .service
            .remote_pane(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                PaneAction::SetCwd { leaf_id: 1, cwd: "/elsewhere".into() },
                &fixture.stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_request");
        assert!(fixture
            .service
            .remote_pane(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                PaneAction::Cycle { forward: true },
                &fixture.stamp,
            )
            .is_ok());
        let _ = SplitDir::Row;
    }

    #[test]
    fn a_page_splits_cards_of_granted_spaces_only() {
        use tyller_state::workspace::pane::PaneDirection;
        let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
        let (service, app) = (&fixture.service, fixture.app.handle());
        service
            .remote_move_tab(app, &fixture.scope, fixture.tab_a, &fixture.space_b, &fixture.stamp)
            .unwrap();
        let stamp = service.with_session(|s| Ok(s.stamp.clone())).unwrap();
        let edge = PaneDirection::Right;
        let only_a = AccessScope {
            space_ids: [fixture.space_a.clone()].into_iter().collect(),
            ..fixture.scope.clone()
        };
        for (scope, stamp, code) in
            [(&only_a, &stamp, "not_found"), (&fixture.scope, &fixture.stamp, "stale_revision")]
        {
            let refused =
                service.remote_split_card(app, scope, fixture.tab_a, fixture.tab_b, edge, stamp);
            assert_eq!(refused.unwrap_err().code, code);
        }
        service
            .remote_split_card(app, &fixture.scope, fixture.tab_a, fixture.tab_b, edge, &stamp)
            .unwrap();
        let view = service.remote_space_view(&fixture.scope, &fixture.space_b, Some(fixture.tab_a)).unwrap();
        assert_eq!(view["activeTabId"], fixture.tab_a);
        let group = &view["tabGroups"][0];
        assert_eq!(group["activeTabId"], fixture.tab_a);
        assert_eq!(group["layout"]["children"][1]["activeTabId"], fixture.tab_a);
        assert_eq!(group["layout"]["children"][0]["activeTabId"], fixture.tab_b);

        let stamp = service.with_session(|s| Ok(s.stamp.clone())).unwrap();
        let join = || WorkspaceCommand::JoinCard { tab_id: fixture.tab_a, activate: false };
        let refused = service.remote_edit_tab(app, &only_a, fixture.tab_a, join(), &stamp);
        assert_eq!(refused.unwrap_err().code, "not_found");
        service.remote_edit_tab(app, &fixture.scope, fixture.tab_a, join(), &stamp).unwrap();
        let view = service.remote_space_view(&fixture.scope, &fixture.space_b, Some(fixture.tab_a)).unwrap();
        assert!(view["tabGroups"][0].get("layout").is_none());
        assert_eq!(view["tabGroups"][0]["tabs"], serde_json::json!([fixture.tab_b, fixture.tab_a]));
    }

    #[test]
    fn a_page_orders_and_closes_main_tabs_of_granted_spaces_only() {
        let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
        let (service, app) = (&fixture.service, fixture.app.handle());
        let stamp = || service.with_session(|s| Ok(s.stamp.clone())).unwrap();
        let settings_dir = tempfile::tempdir().unwrap();
        app.manage(tyller_state::settings_store::SettingsStore::load(settings_dir.path(), |_, _| {}).unwrap());
        let (space, tab) = (fixture.space_a.as_str(), fixture.tab_a);
        let own = WorkspaceCommand::OpenWorkspace { space_id: space.into(), cwd: None };
        let own = service.remote_open(app, space, own, &stamp()).unwrap().unwrap();
        service.remote_use_card(space, tab).unwrap();
        let shell = tyller_state::workspace::OpenTab::Terminal {
            cwd: None, blocks: false, private: false, shell: None,
        };
        let sub = WorkspaceCommand::OpenTab { space_id: space.into(), tab: shell, activate: false };
        let sub = service.remote_open(app, space, sub, &stamp()).unwrap().unwrap();
        service
            .with_session(|s| {
                s.model.apply(WorkspaceCommand::FocusTab { tab_id: tab }, 0.0).unwrap();
                Ok(())
            })
            .unwrap();
        // A page whose tab is gone comes back on the sub tab it had, not the desktop's.
        let back = |focused, shown: &[u32]| {
            service.remote_page_view(&fixture.scope, space, focused, shown).unwrap()["activeTabId"].clone()
        };
        assert_eq!(back(Some(999), &[]), tab);
        assert_eq!(back(Some(999), &[999, own, sub, tab]), sub);
        assert_eq!(back(Some(own), &[own, sub]), own);
        let order = || -> Vec<u64> {
            let view = service.remote_space_view(&fixture.scope, space, Some(tab)).unwrap();
            view["tabs"].as_array().unwrap().iter().filter_map(|tab| tab["id"].as_u64()).collect()
        };
        let ids = |tabs: &[u32]| tabs.iter().map(|id| u64::from(*id)).collect::<Vec<_>>();
        assert_eq!(order(), ids(&[tab, sub, own]));

        let only_b = AccessScope {
            space_ids: [fixture.space_b.clone()].into_iter().collect(),
            ..fixture.scope.clone()
        };
        let reorder = WorkspaceCommand::ReorderWorkspaceByGap { tab_id: tab, gap: 2 };
        let close = CloseTarget::Group { tab_id: tab };
        assert!(service.remote_edit_tab(app, &only_b, tab, reorder.clone(), &stamp()).is_err());
        assert!(service.remote_close(app, &only_b, None, tab, close.clone(), &stamp(), true).is_err());
        assert_eq!(order(), ids(&[tab, sub, own]), "nothing changed");

        service.remote_edit_tab(app, &fixture.scope, tab, reorder, &stamp()).unwrap();
        assert_eq!(order(), ids(&[own, tab, sub]));
        service.remote_close(app, &fixture.scope, None, tab, close, &stamp(), true).unwrap();
        assert_eq!(order(), ids(&[own]));
    }

    #[test]
    fn remote_move_and_place_tab_succeed_and_refuse_ungranted_stale_and_env() {
        use tyller_state::workspace::TabEdge;
        let fixture = pane_fixture(crate::modules::web_remote::Grant::ALL);
        // moveTab across granted spaces
        fixture
            .service
            .remote_move_tab(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                &fixture.space_b,
                &fixture.stamp,
            )
            .unwrap();
        let (in_a, in_b, moved_stamp) = fixture
            .service
            .with_session(|s| {
                Ok((
                    s.model.spaces().iter().find(|s| s.meta.id == fixture.space_a).unwrap()
                        .tabs.iter().any(|t| t.id == fixture.tab_a),
                    s.model.spaces().iter().find(|s| s.meta.id == fixture.space_b).unwrap()
                        .tabs.iter().any(|t| t.id == fixture.tab_a),
                    s.stamp.clone(),
                ))
            })
            .unwrap();
        assert!(!in_a);
        assert!(in_b);

        // placeTab next to tab_b (both in space B now)
        fixture
            .service
            .remote_place_tab(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                fixture.tab_b,
                TabEdge::Before,
                &moved_stamp,
            )
            .unwrap();
        let order = fixture
            .service
            .with_session(|s| {
                Ok(s.model.spaces().iter().find(|s| s.meta.id == fixture.space_b).unwrap()
                    .tabs.iter().map(|t| t.id).collect::<Vec<_>>())
            })
            .unwrap();
        assert_eq!(order, vec![fixture.tab_a, fixture.tab_b]);

        // target space not granted
        let only_a = AccessScope {
            space_ids: [fixture.space_a.clone()].into_iter().collect(),
            ..fixture.scope.clone()
        };
        let err = fixture
            .service
            .remote_move_tab(
                fixture.app.handle(),
                &only_a,
                fixture.tab_a,
                &fixture.space_b,
                &moved_stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "not_found");
        // source tab/space not granted
        let only_b = AccessScope {
            space_ids: [fixture.space_b.clone()].into_iter().collect(),
            ..fixture.scope.clone()
        };
        let err = fixture
            .service
            .remote_move_tab(
                fixture.app.handle(),
                &only_b,
                fixture.tab_b,
                &fixture.space_a,
                &moved_stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "not_found");
        // stale stamp
        let err = fixture
            .service
            .remote_place_tab(
                fixture.app.handle(),
                &fixture.scope,
                fixture.tab_a,
                fixture.tab_b,
                TabEdge::After,
                &fixture.stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "stale_revision");

        // cross-environment move is refused even for a non-terminal tab
        let cross = pane_fixture(crate::modules::web_remote::Grant::ALL);
        cross
            .service
            .with_session(|s| {
                s.model.spaces_mut().iter_mut().find(|s| s.meta.id == cross.space_b).unwrap()
                    .meta.env = WorkspaceEnv::Ssh {
                        host: tyller_state::workspace::SshHost::try_from("host-b".to_string()).unwrap(),
                    };
                Ok(())
            })
            .unwrap();
        let err = cross
            .service
            .remote_move_tab(
                cross.app.handle(),
                &cross.scope,
                cross.tab_a,
                &cross.space_b,
                &cross.stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_request");
        let err = cross
            .service
            .remote_place_tab(
                cross.app.handle(),
                &cross.scope,
                cross.tab_a,
                cross.tab_b,
                TabEdge::After,
                &cross.stamp,
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn protected_hosted_ids_includes_a_private_hosted_shell() {
        use crate::modules::pty::hosted_client::HOSTED_HOST;
        use tyller_state::workspace::{HostId, PtyInstanceId, SessionId};
        let mut sess = session(PathBuf::from("unused"));
        sess.model.ensure_pane_ids().unwrap();
        {
            let space = &mut sess.model.spaces_mut()[0];
            let tyller_state::workspace::TabKind::Terminal(terminal) = &mut space.tabs[0].kind else {
                panic!("terminal tab");
            };
            terminal.private = true;
            let tyller_state::workspace::PaneNode::Leaf {
                host_id,
                session_id,
                pty_instance,
                pty_id,
                ..
            } = &mut terminal.tree
            else {
                panic!("leaf pane");
            };
            *host_id = Some(HostId(HOSTED_HOST.to_owned()));
            *session_id = Some(SessionId("host-123".into()));
            *pty_instance = Some(PtyInstanceId("inst".into()));
            *pty_id = Some(123);
        }
        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(sess);
        assert!(service.protected_hosted_ids().contains(&123));
    }

    #[test]
    fn moving_only_tab_of_active_space_from_browser_keeps_active_id() {
        use crate::modules::pty::PtyState;
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ws.json");
        let mut sess = session(path);
        let a = sess.model.spaces()[0].meta.id.clone();
        sess.model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Other".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                2.0,
            )
            .unwrap();
        let b = sess.model.spaces()[1].meta.id.clone();
        sess.model
            .apply(WorkspaceCommand::SwitchSpace { space_id: a.clone() }, 3.0)
            .unwrap();
        let tab = sess.model.spaces()[0].tabs[0].id;
        let stamp = sess.stamp.clone();

        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(sess);
        let app = mock_builder()
            .manage(service.clone())
            .manage(StateStream::default())
            .manage(PtyState::default())
            .build(mock_context(noop_assets()))
            .unwrap();
        let scope = AccessScope {
            device_id: "d1".into(),
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: 0,
            space_ids: [a.clone(), b.clone()].into(),
        };

        service
            .remote_move_tab(app.handle(), &scope, tab, &b, &stamp)
            .unwrap();
        let (active, holding) = service
            .with_session(|session| {
                Ok((
                    session.model.active_id().map(str::to_owned),
                    session.model.space_for_tab(tab).map(|space| space.meta.id.clone()),
                ))
            })
            .unwrap();
        assert_eq!(active, Some(a));
        assert_eq!(holding, Some(b));
    }
}

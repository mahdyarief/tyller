//! Creates, selects and orders Spaces.

use std::collections::HashSet;

use tyller_workspace_core::env::WorkspaceEnv;

use super::command::Step;
use super::{
    touch, LeafId, Orchestration, Space, SpaceId, SpaceMeta, TabId, TabKind, Workspace,
    WorkspaceError,
};

impl Workspace {
    /// Every space shown in `label` goes back to main. Returns their ids.
    pub fn reset_space_views_of(&mut self, label: &str) -> Vec<String> {
        let mut ids = Vec::new();
        for space in &mut self.spaces {
            if space.meta.view.as_deref() == Some(label) {
                space.meta.view = None;
                space.meta.host_window_label = None;
                ids.push(space.meta.id.clone());
            }
        }
        ids
    }

    pub(crate) fn select_space(&mut self, id: &str) -> Result<(), WorkspaceError> {
        let index = self.space_index(id)?;
        let space = &mut self.spaces[index];
        if let Some(tab_id) = space.active_tab_id {
            space.select_tab(tab_id);
        }
        if space.meta.terminal_window() != "main" {
            return Ok(());
        }
        self.active_id = Some(id.to_owned());
        touch(&mut self.space_mru, id.to_owned());
        Ok(())
    }

    pub(super) fn switch_space(&mut self, id: &str) -> Result<(), WorkspaceError> {
        let index = self.space_index(id)?;
        if self.active_id() != Some(id) {
            let space = &mut self.spaces[index];
            if let Some(last) = space.last_front() {
                space.remember_tab(last);
            }
        }
        self.select_space(id)
    }

    pub fn environment_change_needed(
        &self,
        space_id: &str,
        env: &WorkspaceEnv,
    ) -> Result<bool, WorkspaceError> {
        let space = &self.spaces[self.space_index(space_id)?];
        if self.active_for_window(space.meta.window()) != Some(space_id) {
            return Err(WorkspaceError::InvalidValue);
        }
        validate_env(env)?;
        if &space.meta.env == env {
            return Ok(false);
        }
        if self
            .spaces
            .iter()
            .filter(|s| s.meta.window() == space.meta.window())
            .flat_map(|space| &space.tabs)
            .any(|tab| matches!(tab.kind, TabKind::Editor { dirty: true, .. }))
        {
            return Err(WorkspaceError::DirtyEditors);
        }
        Ok(true)
    }

    pub fn switch_environment(
        &mut self,
        space_id: &str,
        env: WorkspaceEnv,
        resolved_home: String,
        now: f64,
    ) -> Result<Vec<LeafId>, WorkspaceError> {
        if !self.environment_change_needed(space_id, &env)? {
            return Ok(Vec::new());
        }
        validate_name(&resolved_home)?;
        validate_time(now)?;
        let active = self.space_index(space_id)?;
        // Invalidate pending settings writes even if the old environment was OFF.
        let prior = self.spaces[active].meta.orchestration.unwrap_or_default();
        let reset = Orchestration {
            enabled: false,
            revision: prior
                .revision
                .checked_add(1)
                .ok_or(WorkspaceError::InvalidValue)?,
            activation_epoch: prior
                .activation_epoch
                .checked_add(u32::from(prior.enabled))
                .ok_or(WorkspaceError::InvalidValue)?,
        };
        let terminal = self.fresh_terminal(Some(resolved_home), false, false, false, None)?;
        if let Some(raw) = self.retained.raw_env.remove(space_id) {
            let _ = raw;
        }
        let id = terminal.id;
        let mut disposed = Vec::new();
        let window = self.spaces[active].meta.window().to_owned();
        for tab in self
            .spaces
            .iter_mut()
            .filter(|s| s.meta.window() == window)
            .flat_map(|space| &mut space.tabs)
        {
            if !tab.cold {
                if let TabKind::Terminal(terminal) = &tab.kind {
                    disposed.extend(terminal.tree.leaf_ids());
                }
                tab.cold = true;
            }
        }
        let space = &mut self.spaces[active];
        space.meta.orchestration = Some(reset);
        space.meta.env = env;
        space.meta.updated_at = now;
        space.tabs = vec![terminal];
        space.active_tab_id = Some(id);
        space.tab_mru = vec![id];
        space.persisted_active_tab_id = Some(id);
        space.tab_groups.clear();
        self.prune_tab_order();
        Ok(disposed)
    }

    pub(super) fn create_space(
        &mut self,
        name: String,
        root: Option<String>,
        env: WorkspaceEnv,
        now: f64,
    ) -> Result<TabId, WorkspaceError> {
        validate_name(&name)?;
        validate_env(&env)?;
        if let Some(root) = &root {
            validate_name(root)?;
        }
        let id = loop {
            // Counts from the clock: an id of a deleted Space never comes back,
            // also after a restart, so data still kept under it stays unread.
            self.next_space_id = self
                .next_space_id
                .checked_add(1)
                .ok_or(WorkspaceError::IdExhausted)?
                .max(now as u64);
            let id = format!("sp-{}", self.next_space_id);
            if self.space_index(&id).is_err() {
                break id;
            }
        };
        let terminal = self.fresh_terminal(root.clone(), false, false, false, None)?;
        let tab_id = terminal.id;
        self.spaces.push(Space {
            meta: SpaceMeta {
                id: id.clone(),
                name,
                root,
                env,
                color: None,
                view: None,
                host_window_label: None,
                return_to: None,
                orchestration: None,
                created_at: now,
                updated_at: now,
            },
            tabs: vec![terminal],
            active_tab_id: Some(tab_id),
            tab_mru: vec![tab_id],
            persisted_active_tab_id: Some(tab_id),
            tab_groups: Vec::new(),
            page_tab: None,
        });
        self.select_space(&id)?;
        Ok(tab_id)
    }

    pub(super) fn reorder_spaces(&mut self, ordered_ids: &[SpaceId]) -> Result<(), WorkspaceError> {
        let mut seen = HashSet::new();
        for id in ordered_ids {
            self.space_index(id)?;
            if !seen.insert(id) {
                return Err(WorkspaceError::InvalidValue);
            }
        }
        self.spaces.sort_by_key(|space| {
            ordered_ids
                .iter()
                .position(|id| *id == space.meta.id)
                .unwrap_or(usize::MAX)
        });
        Ok(())
    }

    pub(super) fn meta_mut(&mut self, id: &str) -> Result<&mut SpaceMeta, WorkspaceError> {
        let index = self.space_index(id)?;
        Ok(&mut self.spaces[index].meta)
    }

    pub(super) fn cycle_target(&self, step: Step) -> Option<&str> {
        let len = self.spaces.len();
        if len < 2 {
            return self.active_id();
        }
        let active = self.active_id().and_then(|id| self.space_index(id).ok());
        (1..=len)
            .map(|offset| match step {
                Step::Previous => (active.unwrap_or(0) + len - offset) % len,
                Step::Next => (active.unwrap_or(len - 1) + offset) % len,
            })
            .map(|i| &self.spaces[i].meta)
            .find(|m| m.terminal_window() == "main")
            .map(|m| m.id.as_str())
    }
}

pub(super) fn validate_name(value: &str) -> Result<(), WorkspaceError> {
    if value.is_empty() || value.contains('\0') {
        return Err(WorkspaceError::InvalidValue);
    }
    Ok(())
}

pub(super) fn validate_time(value: f64) -> Result<(), WorkspaceError> {
    if !value.is_finite() || value < 0.0 {
        return Err(WorkspaceError::InvalidValue);
    }
    Ok(())
}

fn validate_env(env: &WorkspaceEnv) -> Result<(), WorkspaceError> {
    if let WorkspaceEnv::Wsl { distro } = env {
        validate_name(distro)?;
    }
    Ok(())
}

//! Closes what a plan lists.

use super::super::{LeafId, TabId, TabKind, Workspace, WorkspaceError};
use super::{CloseOutcome, ClosePlan, ClosePolicy, CloseTarget};

impl Workspace {
    pub fn apply_close(
        &mut self,
        confirmed: ClosePlan,
        policy: ClosePolicy,
        foreground: impl FnMut(LeafId) -> bool,
    ) -> Result<CloseOutcome, WorkspaceError> {
        let mut foreground = foreground;
        let mut approved_scope = confirmed.clone();
        let current = match confirmed.target {
            CloseTarget::OtherTabs { anchor_id } | CloseTarget::TabsToRight { anchor_id } => {
                let (space, _) = self.tab_location(anchor_id)?;
                let space = &self.spaces[space];
                let mut current = ClosePlan {
                    target: confirmed.target.clone(),
                    close_tab_ids: Vec::new(),
                    leaf_ids: Vec::new(),
                    dirty_tab_ids: Vec::new(),
                    busy_leaf_ids: Vec::new(),
                    affected_space_ids: Vec::new(),
                    close_window: false,
                    confirm_space: false,
                    base: confirmed.base.clone(),
                };
                if confirmed.affected_space_ids.contains(&space.meta.id) {
                    for tab in &space.tabs {
                        if tab.id != anchor_id && confirmed.close_tab_ids.contains(&tab.id) {
                            current.add_tab(space, tab);
                        }
                    }
                }
                current.probe_foreground(policy, &mut foreground);
                approved_scope
                    .close_tab_ids
                    .clone_from(&current.close_tab_ids);
                approved_scope
                    .affected_space_ids
                    .clone_from(&current.affected_space_ids);
                approved_scope
                    .leaf_ids
                    .retain(|leaf| current.leaf_ids.contains(leaf));
                current
            }
            _ => self.close_plan(confirmed.target.clone(), policy, foreground)?,
        };
        if !approved_scope.accepts(&current) {
            return Err(WorkspaceError::StaleClosePlan);
        }

        let ClosePlan {
            target,
            close_tab_ids,
            leaf_ids,
            mut affected_space_ids,
            close_window,
            ..
        } = current;
        match target {
            _ if close_window => {}
            CloseTarget::Leaf { leaf_id } | CloseTarget::ExitedLeaf { leaf_id }
                if close_tab_ids.is_empty() =>
            {
                let (space, tab) = self.leaf_location(leaf_id)?;
                let TabKind::Terminal(terminal) = &mut self.spaces[space].tabs[tab].kind else {
                    unreachable!()
                };
                terminal.close_leaf(leaf_id);
            }
            CloseTarget::Space { ref space_id } => {
                self.close_space(space_id, &mut affected_space_ids)?;
            }
            _ => self.close_tabs(&target, &close_tab_ids)?,
        }
        if !close_window
            && (!close_tab_ids.is_empty() || matches!(target, CloseTarget::Space { .. }))
        {
            self.prune_tab_order();
        }
        self.sync_groups();
        Ok(CloseOutcome {
            dispose_leaf_ids: if close_window { Vec::new() } else { leaf_ids },
            affected_space_ids,
            close_window,
        })
    }

    pub(super) fn leaf_location(&self, leaf: LeafId) -> Result<(usize, usize), WorkspaceError> {
        self.spaces
            .iter()
            .enumerate()
            .find_map(|(space_index, space)| {
                space.tabs.iter().position(|tab| {
                matches!(&tab.kind, TabKind::Terminal(terminal) if terminal.tree.has_leaf(leaf))
            }).map(|tab_index| (space_index, tab_index))
            })
            .ok_or(WorkspaceError::InvalidValue)
    }

    fn close_space(
        &mut self,
        id: &str,
        affected_space_ids: &mut Vec<String>,
    ) -> Result<(), WorkspaceError> {
        let remove = self.space_index(id)?;
        if self.active_id.as_deref() == Some(id) {
            // On a headless host a browser page shows every space, so main may
            // have none left; a focus window's space is never main's to show.
            let fallback = self
                .spaces
                .iter()
                .filter(|s| s.meta.id != id && s.meta.terminal_window() == "main")
                .min_by_key(|s| s.meta.window() != "main")
                .ok_or(WorkspaceError::LastSpace)?;
            let fallback_id = fallback.meta.id.clone();
            let fallback_index = self.space_index(&fallback_id)?;
            if self.spaces[fallback_index].tabs.is_empty() {
                let cwd = self.spaces[fallback_index].meta.root.clone();
                let terminal = self.fresh_terminal(cwd, false, false, true, None)?;
                self.spaces[fallback_index].tabs.push(terminal);
            }
            let next = self.spaces[fallback_index]
                .last_front()
                .expect("fallback has a tab");
            self.spaces[fallback_index].remember_tab(next);
            self.select_space(&fallback_id)?;
            self.active_id = Some(fallback_id.clone());
            affected_space_ids.push(fallback_id);
        }
        self.spaces.remove(remove);
        self.space_mru.retain(|space_id| space_id != id);
        Ok(())
    }

    pub(super) fn close_tabs(
        &mut self,
        target: &CloseTarget,
        close_ids: &[TabId],
    ) -> Result<(), WorkspaceError> {
        if close_ids.is_empty() {
            return Ok(());
        }

        let mut replacements = Vec::new();
        for index in 0..self.spaces.len() {
            let space = &self.spaces[index];
            if space.tabs.is_empty() || !space.tabs.iter().all(|tab| close_ids.contains(&tab.id)) {
                continue;
            }
            let (cwd, replaced_id) = match (&space.tabs[0].kind, target) {
                (
                    TabKind::GitHistory { repo_root } | TabKind::Review { repo_root },
                    CloseTarget::Tab { .. },
                ) => (Some(repo_root.clone()), Some(space.tabs[0].id)),
                _ => (space.meta.root.clone(), None),
            };
            let tab = self.fresh_terminal(cwd, false, false, true, None)?;
            replacements.push((index, tab, replaced_id));
        }

        let anchor = match *target {
            CloseTarget::OtherTabs { anchor_id } | CloseTarget::TabsToRight { anchor_id } => {
                Some(anchor_id)
            }
            _ => None,
        };
        for space in &mut self.spaces {
            if let Some(active) = space.active_tab_id.filter(|id| close_ids.contains(id)) {
                let next = anchor.or_else(|| space.fallback(active, close_ids));
                if let Some(next) = next {
                    if self.active_id.as_deref() == Some(&space.meta.id) {
                        space.select_tab(next);
                    } else {
                        space.remember_tab(next);
                    }
                } else {
                    space.active_tab_id = None;
                }
            }
            space.tabs.retain(|tab| !close_ids.contains(&tab.id));
            space.tab_mru.retain(|id| !close_ids.contains(id));
        }
        for (index, replacement, replaced_id) in replacements {
            let id = replacement.id;
            if let Some(replaced_id) = replaced_id {
                self.replace_tab_order(replaced_id, id);
            }
            let space = &mut self.spaces[index];
            space.tabs.push(replacement);
            if self.active_id.as_deref() == Some(&space.meta.id) {
                space.select_tab(id);
            } else {
                space.remember_tab(id);
            }
        }
        Ok(())
    }
}

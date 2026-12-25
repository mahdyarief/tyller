use serde::{Deserialize, Serialize};
use specta::Type;

use super::{LeafId, Space, Stamp, Tab, TabId, TabKind, Workspace, WorkspaceEnv, WorkspaceError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CloseTarget {
    Tab {
        tab_id: TabId,
    },
    Leaf {
        leaf_id: LeafId,
    },
    ExitedLeaf {
        leaf_id: LeafId,
    },
    OtherTabs {
        anchor_id: TabId,
    },
    TabsToRight {
        anchor_id: TabId,
    },
    /// The main tab that holds `tab_id`, with all its tabs.
    Group {
        tab_id: TabId,
    },
    Space {
        space_id: String,
    },
    Window,
    DeletedPaths {
        env: WorkspaceEnv,
        paths: Vec<String>,
        dirty: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct ClosePolicy {
    pub confirm_running_terminal: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClosePlan {
    pub target: CloseTarget,
    pub close_tab_ids: Vec<TabId>,
    pub leaf_ids: Vec<LeafId>,
    pub dirty_tab_ids: Vec<TabId>,
    pub busy_leaf_ids: Vec<LeafId>,
    pub affected_space_ids: Vec<String>,
    pub close_window: bool,
    /// Stamp the plan was computed against; `workspace_close` rejects a
    /// plan whose stamp no longer matches the current revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Stamp>,
}

impl ClosePlan {
    pub fn requires_confirmation(&self) -> bool {
        !self.dirty_tab_ids.is_empty() || !self.busy_leaf_ids.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CloseOutcome {
    pub dispose_leaf_ids: Vec<LeafId>,
    pub affected_space_ids: Vec<String>,
    pub close_window: bool,
}

fn same_members<T: PartialEq>(left: &[T], right: &[T]) -> bool {
    left.len() == right.len() && left.iter().all(|value| right.contains(value))
}

pub(crate) fn path_at_or_under(path: &str, root: &str) -> bool {
    crate::explorer::relative_to(&super::normalize_path(path), &super::normalize_path(root))
        .is_some()
}

impl ClosePlan {
    fn probe_foreground(
        &mut self,
        policy: ClosePolicy,
        foreground: &mut impl FnMut(LeafId) -> bool,
    ) {
        if policy.confirm_running_terminal {
            self.busy_leaf_ids = self
                .leaf_ids
                .iter()
                .copied()
                .filter(|id| foreground(*id))
                .collect();
        }
    }

    fn add_tab(&mut self, space: &Space, tab: &Tab) {
        if !self.affected_space_ids.contains(&space.meta.id) {
            self.affected_space_ids.push(space.meta.id.clone());
        }
        self.close_tab_ids.push(tab.id);
        match &tab.kind {
            TabKind::Terminal(terminal) => self.leaf_ids.extend(terminal.tree.leaf_ids()),
            TabKind::Editor { dirty: true, .. } => self.dirty_tab_ids.push(tab.id),
            _ => {}
        }
    }

    fn accepts(&self, current: &Self) -> bool {
        same_members(&current.close_tab_ids, &self.close_tab_ids)
            && same_members(&current.leaf_ids, &self.leaf_ids)
            && same_members(&current.affected_space_ids, &self.affected_space_ids)
            && current.close_window == self.close_window
            && current
                .dirty_tab_ids
                .iter()
                .all(|id| self.dirty_tab_ids.contains(id))
            && current
                .busy_leaf_ids
                .iter()
                .all(|id| self.busy_leaf_ids.contains(id))
    }
}

impl Workspace {
    pub fn close_target_for_exited_leaf(
        &self,
        leaf_id: LeafId,
    ) -> Result<CloseTarget, WorkspaceError> {
        let (space, tab) = self.leaf_location(leaf_id)?;
        let TabKind::Terminal(terminal) = &self.spaces[space].tabs[tab].kind else {
            unreachable!()
        };
        if matches!(terminal.tree, super::PaneNode::Leaf { .. })
            && self
                .spaces
                .iter()
                .map(|space| space.tabs.len())
                .sum::<usize>()
                == 1
        {
            Ok(CloseTarget::Window)
        } else {
            Ok(CloseTarget::Leaf { leaf_id })
        }
    }

    /// Only private shells and unsaved buffers have a lifetime tied to
    /// this window. The other tabs (including busy shells) remain live.
    pub fn focus_window_plan(&self, id: &str) -> ClosePlan {
        let mut plan = ClosePlan {
            target: CloseTarget::Window, close_tab_ids: Vec::new(), leaf_ids: Vec::new(),
            dirty_tab_ids: Vec::new(), busy_leaf_ids: Vec::new(), affected_space_ids: Vec::new(),
            close_window: true, base: None,
        };
        if let Some(space) = self.spaces.iter().find(|s| s.meta.id == id) {
            for tab in &space.tabs {
                if matches!(&tab.kind, TabKind::Terminal(t) if t.private)
                    || matches!(tab.kind, TabKind::Editor { dirty: true, .. }) {
                    plan.add_tab(space, tab);
                }
            }
        }
        plan
    }

    pub fn close_focus_window(&mut self, id: &str, plan: &ClosePlan) -> Result<CloseOutcome, WorkspaceError> {
        let current = self.focus_window_plan(id);
        if !plan.accepts(&current) {
            return Err(WorkspaceError::StaleClosePlan);
        }
        self.close_tabs(&CloseTarget::Window, &current.close_tab_ids)?;
        self.prune_tab_order();
        Ok(CloseOutcome {
            close_window: true,
            affected_space_ids: current.affected_space_ids,
            dispose_leaf_ids: current.leaf_ids,
        })
    }

    pub fn close_plan(
        &self,
        target: CloseTarget,
        policy: ClosePolicy,
        mut foreground: impl FnMut(LeafId) -> bool,
    ) -> Result<ClosePlan, WorkspaceError> {
        let mut plan = ClosePlan {
            target: target.clone(),
            close_tab_ids: Vec::new(),
            leaf_ids: Vec::new(),
            dirty_tab_ids: Vec::new(),
            busy_leaf_ids: Vec::new(),
            affected_space_ids: Vec::new(),
            close_window: false,
            base: None,
        };
        match target {
            CloseTarget::Tab { tab_id } => {
                let (space, index) = self.tab_location(tab_id)?;
                let space = &self.spaces[space];
                let tab = &space.tabs[index];
                if space.tabs.len() == 1 && !matches!(tab.kind, TabKind::GitHistory { .. } | TabKind::Review { .. }) {
                    return Err(WorkspaceError::LastTab);
                }
                plan.add_tab(space, tab);
            }
            CloseTarget::Leaf { leaf_id } | CloseTarget::ExitedLeaf { leaf_id } => {
                let (space, tab) = self.leaf_location(leaf_id)?;
                let space = &self.spaces[space];
                let tab = &space.tabs[tab];
                let TabKind::Terminal(terminal) = &tab.kind else {
                    unreachable!()
                };
                if terminal.tree.leaf_ids().len() == 1 {
                    if matches!(target, CloseTarget::ExitedLeaf { .. }) {
                        plan.close_window =
                            self.close_target_for_exited_leaf(leaf_id)? == CloseTarget::Window;
                    } else if space.tabs.len() == 1 {
                        return Err(WorkspaceError::LastTab);
                    }
                    plan.add_tab(space, tab);
                } else {
                    plan.leaf_ids.push(leaf_id);
                    plan.affected_space_ids.push(space.meta.id.clone());
                }
            }
            CloseTarget::OtherTabs { anchor_id } | CloseTarget::TabsToRight { anchor_id } => {
                let (space, anchor) = self.tab_location(anchor_id)?;
                let space = &self.spaces[space];
                for (index, tab) in space.tabs.iter().enumerate() {
                    if space.same_card(anchor_id, tab.id)
                        && (index > anchor
                            || (index < anchor && matches!(target, CloseTarget::OtherTabs { .. })))
                    {
                        plan.add_tab(space, tab);
                    }
                }
            }
            CloseTarget::Group { tab_id } => {
                let (space, _) = self.tab_location(tab_id)?;
                let space = &self.spaces[space];
                let members = space.main_tab_members(tab_id);
                // As when they close one by one: the last tab of a Space stays.
                if members.len() == space.tabs.len()
                    && !space.tabs.iter().all(|tab| {
                        matches!(tab.kind, TabKind::GitHistory { .. } | TabKind::Review { .. })
                    })
                {
                    return Err(WorkspaceError::LastTab);
                }
                for tab in space.tabs.iter().filter(|tab| members.contains(&tab.id)) {
                    plan.add_tab(space, tab);
                }
            }
            CloseTarget::Space { space_id } => {
                let space = &self.spaces[self.space_index(&space_id)?];
                if self.spaces.len() == 1 {
                    return Err(WorkspaceError::LastSpace);
                }
                plan.affected_space_ids.push(space_id);
                for tab in &space.tabs {
                    plan.add_tab(space, tab);
                }
            }
            CloseTarget::Window => {
                plan.close_window = true;
                for space in &self.spaces {
                    for tab in &space.tabs {
                        plan.add_tab(space, tab);
                    }
                }
            }
            CloseTarget::DeletedPaths { env, paths, dirty } => {
                if paths
                    .iter()
                    .any(|path| path.is_empty() || path.contains('\0'))
                {
                    return Err(WorkspaceError::InvalidValue);
                }
                for space in self.spaces.iter().filter(|space| space.meta.env == env) {
                    for tab in &space.tabs {
                        let path = match &tab.kind {
                            TabKind::Editor {
                                path,
                                dirty: tab_dirty,
                                ..
                            } if dirty == *tab_dirty => path,
                            TabKind::Markdown { path, .. } if !dirty => path,
                            _ => continue,
                        };
                        if paths.iter().any(|deleted| path_at_or_under(path, deleted)) {
                            plan.add_tab(space, tab);
                        }
                    }
                }
            }
        }
        plan.probe_foreground(policy, &mut foreground);
        Ok(plan)
    }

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

    fn leaf_location(&self, leaf: LeafId) -> Result<(usize, usize), WorkspaceError> {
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
            let next = self.spaces[fallback_index].last_front().expect("fallback has a tab");
            self.spaces[fallback_index].remember_tab(next);
            self.select_space(&fallback_id)?;
            self.active_id = Some(fallback_id.clone());
            affected_space_ids.push(fallback_id);
        }
        self.spaces.remove(remove);
        self.space_mru.retain(|space_id| space_id != id);
        Ok(())
    }

    fn close_tabs(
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
                (TabKind::GitHistory { repo_root } | TabKind::Review { repo_root }, CloseTarget::Tab { .. }) => {
                    (Some(repo_root.clone()), Some(space.tabs[0].id))
                }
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

#[cfg(test)]
#[path = "tests/close.rs"]
mod tests;

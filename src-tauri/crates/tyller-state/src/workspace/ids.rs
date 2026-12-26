//! Allocates tab, leaf and pane ids and keeps the order of tabs.

use std::collections::HashSet;

use super::command::TabEdge;
use super::pane::PaneNode;
use super::{LeafId, TabId, TabKind, Workspace, WorkspaceError};

impl Workspace {
    pub(crate) fn note_pane_id(&mut self, pane_id: &str) {
        if let Some(n) = pane_id
            .strip_prefix("pane_")
            .and_then(|suffix| suffix.parse::<u64>().ok())
        {
            self.next_pane_id = self.next_pane_id.max(n);
        }
    }

    fn alloc_id(&mut self) -> Result<u32, WorkspaceError> {
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(WorkspaceError::IdExhausted)?;
        Ok(self.next_id)
    }

    pub(crate) fn alloc_pane_id(&mut self) -> Result<crate::workspace::PaneId, WorkspaceError> {
        self.next_pane_id = self
            .next_pane_id
            .checked_add(1)
            .ok_or(WorkspaceError::IdExhausted)?;
        Ok(crate::workspace::PaneId(format!(
            "pane_{}",
            self.next_pane_id
        )))
    }

    /// Allocate exactly once for every leaf still missing a durable pane
    /// id. Callers persist (flush) before attaching any PTY to them.
    pub fn ensure_pane_ids(&mut self) -> Result<(), WorkspaceError> {
        fn walk(node: &mut PaneNode, alloc: &mut Workspace) -> Result<(), WorkspaceError> {
            match node {
                PaneNode::Leaf { pane_id, .. } => {
                    if pane_id.is_none() {
                        *pane_id = Some(alloc.alloc_pane_id()?);
                    }
                    Ok(())
                }
                PaneNode::Split { children, .. } => {
                    for child in children {
                        walk(child, alloc)?;
                    }
                    Ok(())
                }
            }
        }
        for si in 0..self.spaces.len() {
            for ti in 0..self.spaces[si].tabs.len() {
                let needs = matches!(&self.spaces[si].tabs[ti].kind, TabKind::Terminal(_));
                if !needs {
                    continue;
                }
                let mut tree = std::mem::replace(
                    &mut self.spaces[si].tabs[ti].kind,
                    TabKind::Preview { url: String::new() },
                );
                if let TabKind::Terminal(terminal) = &mut tree {
                    walk(&mut terminal.tree, self)?;
                }
                self.spaces[si].tabs[ti].kind = tree;
            }
        }
        Ok(())
    }

    pub(crate) fn alloc_tab_id(&mut self) -> Result<TabId, WorkspaceError> {
        let id = self.alloc_id()?;
        self.tab_order.push(id);
        Ok(id)
    }

    pub(crate) fn alloc_leaf_id(&mut self) -> Result<LeafId, WorkspaceError> {
        self.alloc_id()
    }

    pub(crate) fn prune_tab_order(&mut self) {
        let live: HashSet<_> = self
            .spaces
            .iter()
            .flat_map(|space| &space.tabs)
            .map(|tab| tab.id)
            .collect();
        self.tab_order.retain(|id| live.contains(id));
    }

    pub(crate) fn replace_tab_order(&mut self, old_id: TabId, new_id: TabId) {
        self.tab_order.retain(|id| *id != new_id);
        if let Some(slot) = self.tab_order.iter_mut().find(|id| **id == old_id) {
            *slot = new_id;
        }
    }

    pub(super) fn place_tab_order(&mut self, id: TabId, anchor: TabId, edge: TabEdge) {
        self.tab_order.retain(|entry| *entry != id);
        if let Some(slot) = self.tab_order.iter().position(|entry| *entry == anchor) {
            self.tab_order
                .insert(slot + usize::from(edge == TabEdge::After), id);
        }
    }

    pub(super) fn move_tab_index(&self, tab_id: TabId, target: usize) -> usize {
        let mut members = self.spaces[target].tabs.iter();
        let mut next = members.next();
        let mut index = 0;
        for id in &self.tab_order {
            if *id == tab_id {
                break;
            }
            if next.is_some_and(|tab| tab.id == *id) {
                index += 1;
                next = members.next();
            }
        }
        index
    }
}

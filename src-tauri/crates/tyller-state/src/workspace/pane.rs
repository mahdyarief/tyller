mod tree;

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;

use super::{
    HostId, LeafId, PaneId, PtyInstanceId, SessionId, TabId, TabKind, Workspace, WorkspaceError,
};

pub const MAX_PANES_PER_TAB: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionRef {
    pub agent: String,
    pub session_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TerminalTab {
    pub tree: PaneNode,
    pub active_leaf_id: LeafId,
    pub cwd: Option<String>,
    pub blocks: bool,
    pub private: bool,
    pub custom_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SplitDir {
    Row,
    Col,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PaneDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PaneNode {
    Leaf {
        id: LeafId,
        slot_id: Option<LeafId>,
        cwd: Option<String>,
        /// Durable per-leaf pane id; `None` until allocated (and persisted
        /// before any attach). Serialized as part of the runtime view only
        /// when present; the on-disk form uses `pane_<n>` strings.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane_id: Option<crate::workspace::PaneId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<AgentSessionRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<HostId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<SessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pty_instance: Option<PtyInstanceId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pty_id: Option<u32>,
    },
    Split {
        id: LeafId,
        dir: SplitDir,
        children: Vec<PaneNode>,
        ratios: Vec<f64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sizes: Vec<f64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PaneBounds {
    pub id: LeafId,
    #[specta(type = Number)]
    pub left: f64,
    #[specta(type = Number)]
    pub right: f64,
    #[specta(type = Number)]
    pub top: f64,
    #[specta(type = Number)]
    pub bottom: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PaneAction {
    Split {
        direction: SplitDir,
    },
    Focus {
        leaf_id: LeafId,
    },
    Cycle {
        forward: bool,
    },
    Swap {
        direction: PaneDirection,
        bounds: Option<Vec<PaneBounds>>,
    },
    Resize {
        split_id: LeafId,
        #[specta(type = Vec<Number>)]
        ratios: Vec<f64>,
    },
    SetCwd {
        leaf_id: LeafId,
        cwd: String,
    },
}

pub(crate) fn equal_ratios(count: usize) -> Vec<f64> {
    vec![1.0 / count as f64; count]
}

pub(crate) fn normalized_ratios(ratios: &[f64], count: usize) -> Option<Vec<f64>> {
    if ratios.len() != count
        || ratios
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return None;
    }
    let sum: f64 = ratios.iter().sum();
    if !sum.is_finite() {
        return None;
    }
    let normalized: Vec<_> = ratios.iter().map(|ratio| ratio / sum).collect();
    normalized
        .iter()
        .all(|ratio| *ratio > 0.0)
        .then_some(normalized)
}

pub(crate) fn normalized_sizes(sizes: &[f64], count: usize) -> Option<Vec<f64>> {
    if sizes.len() != count
        || count < 2
        || sizes
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return None;
    }
    let sum: f64 = sizes.iter().sum();
    if !sum.is_finite() || sum <= 0.0 {
        return None;
    }
    let normalized: Vec<_> = sizes.iter().map(|s| s / sum * 100.0).collect();
    if normalized.iter().all(|v| v.is_finite() && *v > 0.0) {
        Some(normalized)
    } else {
        None
    }
}

pub(crate) fn ratios_equivalent(left: &[f64], right: &[f64]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-6)
}

impl TerminalTab {
    fn focus(&mut self, leaf: LeafId) {
        self.active_leaf_id = leaf;
        if let Some(cwd) = self.tree.leaf_cwd(leaf) {
            self.cwd = Some(cwd.to_owned());
        }
    }

    pub(crate) fn close_leaf(&mut self, leaf: LeafId) {
        let next = self.tree.sibling_leaf(leaf);
        self.tree = self
            .tree
            .clone()
            .remove_leaf(leaf)
            .expect("tab retains a leaf");
        if self.active_leaf_id == leaf {
            self.focus(next.unwrap_or_else(|| self.tree.leaf_ids()[0]));
        }
    }
}

impl Workspace {
    /// Puts a new pane where `leaf` is: the tab, its title, its place and any
    /// split stay, and nothing that belonged to the old process is kept.
    pub fn renew_leaf(
        &mut self,
        tab_id: TabId,
        leaf: LeafId,
        cwd: Option<String>,
    ) -> Result<LeafId, WorkspaceError> {
        fn put(node: &mut PaneNode, leaf: LeafId, fresh: &PaneNode) {
            match node {
                PaneNode::Leaf { id, .. } if *id == leaf => *node = fresh.clone(),
                PaneNode::Leaf { .. } => {}
                PaneNode::Split { children, .. } => {
                    children
                        .iter_mut()
                        .for_each(|child| put(child, leaf, fresh));
                }
            }
        }
        let (space, tab) = self.tab_location(tab_id)?;
        match &self.spaces[space].tabs[tab].kind {
            TabKind::Terminal(terminal) if terminal.tree.has_leaf(leaf) => {}
            TabKind::Terminal(_) => return Err(WorkspaceError::InvalidValue),
            _ => return Err(WorkspaceError::WrongTabKind),
        }
        let id = self.alloc_leaf_id()?;
        let fresh = PaneNode::leaf(id, cwd).with_pane_id(self.alloc_pane_id()?);
        let TabKind::Terminal(terminal) = &mut self.spaces[space].tabs[tab].kind else {
            return Err(WorkspaceError::WrongTabKind);
        };
        put(&mut terminal.tree, leaf, &fresh);
        if terminal.active_leaf_id == leaf {
            terminal.focus(id);
        }
        Ok(id)
    }

    pub fn pane_cwd_matches(&self, tab_id: TabId, leaf_id: LeafId, cwd: &str) -> bool {
        let Ok((space, tab)) = self.tab_location(tab_id) else {
            return false;
        };
        matches!(
            &self.spaces[space].tabs[tab].kind,
            TabKind::Terminal(terminal)
                if terminal.tree.leaf_cwd(leaf_id) == Some(cwd)
                    && (terminal.active_leaf_id != leaf_id || terminal.cwd.as_deref() == Some(cwd))
        )
    }

    pub fn apply_pane(
        &mut self,
        tab_id: TabId,
        action: PaneAction,
    ) -> Result<Option<LeafId>, WorkspaceError> {
        let (space, tab) = self.tab_location(tab_id)?;
        let terminal = match &self.spaces[space].tabs[tab].kind {
            TabKind::Terminal(terminal) => terminal,
            _ => return Err(WorkspaceError::WrongTabKind),
        };
        let new_ids = if matches!(&action, PaneAction::Split { .. }) {
            if terminal.blocks || terminal.tree.leaf_ids().len() >= MAX_PANES_PER_TAB {
                return Err(WorkspaceError::InvalidValue);
            }
            Some((
                self.alloc_leaf_id()?,
                self.alloc_leaf_id()?,
                self.alloc_pane_id()?,
            ))
        } else {
            None
        };
        let TabKind::Terminal(terminal) = &mut self.spaces[space].tabs[tab].kind else {
            unreachable!("validated terminal tab");
        };
        match action {
            PaneAction::Split { direction } => {
                let (split_id, leaf_id, pane_id) = new_ids.expect("split IDs allocated");
                let new_leaf = PaneNode::leaf(leaf_id, terminal.cwd.clone()).with_pane_id(pane_id);
                terminal
                    .tree
                    .split_leaf(terminal.active_leaf_id, split_id, new_leaf, direction);
                terminal.active_leaf_id = leaf_id;
                return Ok(Some(leaf_id));
            }
            PaneAction::Focus { leaf_id } => {
                if !terminal.tree.has_leaf(leaf_id) {
                    return Err(WorkspaceError::InvalidValue);
                }
                terminal.focus(leaf_id);
            }
            PaneAction::Cycle { forward } => {
                let ids = terminal.tree.leaf_ids();
                let current = ids
                    .iter()
                    .position(|id| *id == terminal.active_leaf_id)
                    .expect("valid active leaf");
                let step = if forward { 1 } else { ids.len() - 1 };
                terminal.focus(ids[(current + step) % ids.len()]);
            }
            PaneAction::Swap { direction, bounds } => {
                terminal
                    .tree
                    .directional_swap(terminal.active_leaf_id, direction, bounds);
            }
            PaneAction::Resize { split_id, ratios } => {
                let current = terminal
                    .tree
                    .split_ratios_mut(split_id)
                    .ok_or(WorkspaceError::InvalidValue)?;
                *current = normalized_ratios(&ratios, current.len())
                    .ok_or(WorkspaceError::InvalidValue)?;
            }
            PaneAction::SetCwd { leaf_id, cwd } => {
                if cwd.contains('\0') || !terminal.tree.set_leaf_cwd(leaf_id, &cwd) {
                    return Err(WorkspaceError::InvalidValue);
                }
                if terminal.active_leaf_id == leaf_id && terminal.cwd.as_deref() != Some(&cwd) {
                    terminal.cwd = Some(cwd);
                }
            }
        }
        Ok(None)
    }
}

pub(crate) fn create_agent_pane_plan(
    instances: u8,
    mut alloc: impl FnMut() -> Result<LeafId, WorkspaceError>,
    mut alloc_pane: impl FnMut() -> Result<PaneId, WorkspaceError>,
    cwd: Option<String>,
) -> Result<PaneNode, WorkspaceError> {
    if !(1..=MAX_PANES_PER_TAB).contains(&usize::from(instances)) {
        return Err(WorkspaceError::InvalidValue);
    }
    let mut leaves = (0..instances)
        .map(|_| {
            let id = alloc()?;
            let pane_id = alloc_pane()?;
            Ok(PaneNode::leaf(id, cwd.clone()).with_pane_id(pane_id))
        })
        .collect::<Result<Vec<_>, WorkspaceError>>()?
        .into_iter();
    let mut split = |dir, children: Vec<_>| {
        let ratios = equal_ratios(children.len());
        alloc().map(|id| PaneNode::Split {
            id,
            dir,
            children,
            ratios,
            sizes: Vec::new(),
        })
    };
    let first = leaves.next().expect("valid instance count");
    match instances {
        1 => Ok(first),
        2 => split(
            SplitDir::Row,
            std::iter::once(first).chain(leaves).collect(),
        ),
        3 => {
            let second = leaves.next().expect("valid instance count");
            let right = split(
                SplitDir::Col,
                std::iter::once(second).chain(leaves).collect(),
            )?;
            split(SplitDir::Row, vec![first, right])
        }
        4 => {
            let second = leaves.next().expect("valid instance count");
            let left = split(SplitDir::Col, vec![first, second])?;
            let right = split(SplitDir::Col, leaves.collect())?;
            split(SplitDir::Row, vec![left, right])
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
#[path = "tests/pane.rs"]
mod tests;

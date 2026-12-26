//! The tree of panes in one terminal tab.

use super::super::{HostId, LeafId, PaneId, PtyInstanceId, SessionId};
use super::{equal_ratios, normalized_ratios, PaneBounds, PaneDirection, PaneNode, SplitDir};

impl PaneNode {
    pub fn leaf(id: LeafId, cwd: Option<String>) -> Self {
        Self::Leaf {
            id,
            slot_id: None,
            cwd,
            pane_id: None,
            session: None,
            host_id: None,
            session_id: None,
            pty_instance: None,
            pty_id: None,
        }
    }

    pub fn with_pane_id(mut self, pane_id: PaneId) -> Self {
        if let Self::Leaf { pane_id: slot, .. } = &mut self {
            *slot = Some(pane_id);
        }
        self
    }

    pub fn pane_id(&self) -> Option<&PaneId> {
        match self {
            Self::Leaf { pane_id, .. } => pane_id.as_ref(),
            Self::Split { .. } => None,
        }
    }

    pub fn pane_id_of_first_leaf(&self) -> Option<String> {
        match self {
            Self::Leaf { pane_id, .. } => pane_id.as_ref().map(|p| p.as_str().to_owned()),
            Self::Split { children, .. } => children.first().and_then(Self::pane_id_of_first_leaf),
        }
    }

    /// Complete four-field identity hint, if present. Partial hints are
    /// preserved on disk but never projected as a target.
    pub fn target_hint(&self) -> Option<(HostId, SessionId, PtyInstanceId, u32)> {
        match self {
            Self::Leaf {
                host_id: Some(h),
                session_id: Some(s),
                pty_instance: Some(p),
                pty_id: Some(id),
                ..
            } => Some((h.clone(), s.clone(), p.clone(), *id)),
            _ => None,
        }
    }

    pub fn first_leaf_slot_id(&self) -> LeafId {
        match self {
            Self::Leaf { id, slot_id, .. } => slot_id.unwrap_or(*id),
            Self::Split { children, .. } => children[0].first_leaf_slot_id(),
        }
    }

    pub fn leaf_ids(&self) -> Vec<LeafId> {
        match self {
            Self::Leaf { id, .. } => vec![*id],
            Self::Split { children, .. } => children.iter().flat_map(Self::leaf_ids).collect(),
        }
    }

    pub fn has_leaf(&self, id: LeafId) -> bool {
        match self {
            Self::Leaf { id: current, .. } => *current == id,
            Self::Split { children, .. } => children.iter().any(|child| child.has_leaf(id)),
        }
    }

    pub fn leaf_cwd(&self, target: LeafId) -> Option<&str> {
        match self {
            Self::Leaf { id, cwd, .. } if *id == target => cwd.as_deref(),
            Self::Leaf { .. } => None,
            Self::Split { children, .. } => {
                children.iter().find_map(|child| child.leaf_cwd(target))
            }
        }
    }

    pub(super) fn set_leaf_cwd(&mut self, target: LeafId, cwd: &str) -> bool {
        match self {
            Self::Leaf { id, cwd: path, .. } if *id == target => {
                if path.as_deref() != Some(cwd) {
                    *path = Some(cwd.to_owned());
                }
                true
            }
            Self::Leaf { .. } => false,
            Self::Split { children, .. } => children
                .iter_mut()
                .any(|child| child.set_leaf_cwd(target, cwd)),
        }
    }

    pub(super) fn split_leaf(
        &mut self,
        target: LeafId,
        split_id: LeafId,
        leaf: Self,
        direction: SplitDir,
    ) {
        match self {
            Self::Split {
                dir,
                children,
                ratios,
                sizes,
                ..
            } => {
                let index = children
                    .iter()
                    .position(|child| child.has_leaf(target))
                    .expect("validated target leaf");
                if *dir == direction && matches!(children[index], Self::Leaf { .. }) {
                    children.insert(index + 1, leaf);
                    *ratios = equal_ratios(children.len());
                    sizes.clear();
                } else {
                    children[index].split_leaf(target, split_id, leaf, direction);
                }
            }
            Self::Leaf { .. } => {
                *self = Self::Split {
                    id: split_id,
                    dir: direction,
                    children: vec![self.clone(), leaf],
                    ratios: equal_ratios(2),
                    sizes: Vec::new(),
                };
            }
        }
    }

    pub(crate) fn remove_leaf(self, target: LeafId) -> Option<Self> {
        match self {
            Self::Leaf { id, .. } => (id != target).then_some(self),
            Self::Split {
                id,
                dir,
                children,
                ratios,
                sizes: _,
            } => {
                let mut surviving_ratios = Vec::with_capacity(children.len());
                let mut children: Vec<_> = children
                    .into_iter()
                    .zip(ratios)
                    .filter_map(|(child, ratio)| {
                        let child = child.remove_leaf(target)?;
                        surviving_ratios.push(ratio);
                        Some(child)
                    })
                    .collect();
                match children.len() {
                    0 => None,
                    1 => children.pop(),
                    count => {
                        let ratios = normalized_ratios(&surviving_ratios, count)
                            .unwrap_or_else(|| equal_ratios(count));
                        Some(Self::Split {
                            id,
                            dir,
                            children,
                            ratios,
                            sizes: Vec::new(),
                        })
                    }
                }
            }
        }
    }

    pub(super) fn sibling_leaf(&self, target: LeafId) -> Option<LeafId> {
        let Self::Split { children, .. } = self else {
            return None;
        };
        if let Some(index) = children
            .iter()
            .position(|child| matches!(child, Self::Leaf { id, .. } if *id == target))
        {
            let sibling = children.get(index + 1).or_else(|| {
                index
                    .checked_sub(1)
                    .and_then(|previous| children.get(previous))
            })?;
            return sibling.leaf_ids().first().copied();
        }

        children.iter().find_map(|child| child.sibling_leaf(target))
    }

    pub(super) fn split_ratios_mut(&mut self, split_id: LeafId) -> Option<&mut Vec<f64>> {
        let Self::Split {
            id,
            children,
            ratios,
            ..
        } = self
        else {
            return None;
        };
        if *id == split_id {
            return Some(ratios);
        }
        children
            .iter_mut()
            .find_map(|child| child.split_ratios_mut(split_id))
    }

    fn collect_bounds(&self, bounds: PaneBounds, leaves: &mut Vec<PaneBounds>) {
        match self {
            Self::Leaf { id, .. } => leaves.push(PaneBounds { id: *id, ..bounds }),
            Self::Split {
                dir,
                children,
                ratios,
                ..
            } => {
                let mut offset = 0.0;
                for (child, ratio) in children.iter().zip(ratios) {
                    let end = offset + ratio;
                    let bounds = match dir {
                        SplitDir::Row => {
                            let width = bounds.right - bounds.left;
                            PaneBounds {
                                left: bounds.left + width * offset,
                                right: bounds.left + width * end,
                                ..bounds
                            }
                        }
                        SplitDir::Col => {
                            let height = bounds.bottom - bounds.top;
                            PaneBounds {
                                top: bounds.top + height * offset,
                                bottom: bounds.top + height * end,
                                ..bounds
                            }
                        }
                    };
                    child.collect_bounds(bounds, leaves);
                    offset = end;
                }
            }
        }
    }

    pub(super) fn directional_swap(
        &mut self,
        active: LeafId,
        direction: PaneDirection,
        bounds: Option<Vec<PaneBounds>>,
    ) {
        let ids = self.leaf_ids();
        let mut bounds = bounds.unwrap_or_default();
        bounds.retain(|bound| ids.contains(&bound.id) && bound.valid());
        if bounds.len() != ids.len()
            || !ids
                .iter()
                .all(|id| bounds.iter().any(|bound| bound.id == *id))
        {
            bounds.clear();
            self.collect_bounds(
                PaneBounds {
                    id: active,
                    left: 0.0,
                    right: 1.0,
                    top: 0.0,
                    bottom: 1.0,
                },
                &mut bounds,
            );
        }
        let Some(target) = directional_target(&bounds, active, direction) else {
            return;
        };
        let active_cwd = self.leaf_cwd(active).map(str::to_owned);
        let target_cwd = self.leaf_cwd(target).map(str::to_owned);
        self.swap_leaf_slots(
            (active, active_cwd.as_deref()),
            (target, target_cwd.as_deref()),
        );
    }

    fn swap_leaf_slots(&mut self, first: (LeafId, Option<&str>), second: (LeafId, Option<&str>)) {
        match self {
            Self::Leaf {
                id, slot_id, cwd, ..
            } => {
                let replacement = if *id == first.0 {
                    second
                } else if *id == second.0 {
                    first
                } else {
                    return;
                };
                *slot_id = Some(slot_id.unwrap_or(*id));
                *id = replacement.0;
                *cwd = replacement.1.map(str::to_owned);
            }
            Self::Split { children, .. } => {
                for child in children {
                    child.swap_leaf_slots(first, second);
                }
            }
        }
    }
}

impl PaneBounds {
    fn valid(&self) -> bool {
        [self.left, self.right, self.top, self.bottom]
            .iter()
            .all(|value| value.is_finite())
            && self.right > self.left
            && self.bottom > self.top
            && (self.right - self.left).is_finite()
            && (self.bottom - self.top).is_finite()
    }

    fn axes(self, horizontal: bool) -> ((f64, f64), (f64, f64)) {
        let x = (self.left, self.right);
        let y = (self.top, self.bottom);
        if horizontal {
            (x, y)
        } else {
            (y, x)
        }
    }
}

fn directional_target(
    bounds: &[PaneBounds],
    active: LeafId,
    direction: PaneDirection,
) -> Option<LeafId> {
    let horizontal = matches!(direction, PaneDirection::Left | PaneDirection::Right);
    let forward = matches!(direction, PaneDirection::Right | PaneDirection::Down);
    let (axis, cross) = bounds
        .iter()
        .find(|bound| bound.id == active)?
        .axes(horizontal);
    let center = |(start, end): (f64, f64)| start.midpoint(end);
    let active_center = center(axis);
    bounds
        .iter()
        .filter_map(|bound| {
            let (candidate_axis, candidate_cross) = bound.axes(horizontal);
            if bound.id == active || candidate_cross.0 >= cross.1 || candidate_cross.1 <= cross.0 {
                return None;
            }
            let candidate_center = center(candidate_axis);
            let delta = candidate_center - active_center;
            let ahead = if forward { delta > 0.0 } else { delta < 0.0 };
            let distance = if ahead {
                delta.abs()
            } else if forward {
                candidate_center
            } else {
                -candidate_center
            };
            Some((
                bound.id,
                !ahead,
                distance,
                (center(candidate_cross) - center(cross)).abs(),
            ))
        })
        .min_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.2.total_cmp(&b.2))
                .then_with(|| a.3.total_cmp(&b.3))
        })
        .map(|candidate| candidate.0)
}

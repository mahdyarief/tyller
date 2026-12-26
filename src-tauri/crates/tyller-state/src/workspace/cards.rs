//! The cards of a main tab, after upstream Tyller 1.0.1. Tabs stay in `Space::tabs`;
//! this tree only says which card shows them, and is repaired from that list.

use super::groups::TabGroup;
use super::pane::{equal_ratios, normalized_ratios, PaneDirection, SplitDir};
use super::*;
use specta_typescript::Number;

pub const MAX_CARDS: usize = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub tabs: Vec<TabId>,
    pub active_tab_id: TabId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorkspaceLayout {
    Card(Card),
    Split {
        id: u32,
        dir: SplitDir,
        children: Vec<WorkspaceLayout>,
        #[specta(type = Vec<Number>)]
        ratios: Vec<f64>,
    },
}

impl WorkspaceLayout {
    fn cards(&self) -> Vec<&Card> {
        match self {
            Self::Card(card) => vec![card],
            Self::Split { children, .. } => children.iter().flat_map(Self::cards).collect(),
        }
    }

    /// The tab in front of each card.
    pub fn front(&self) -> Vec<TabId> {
        self.cards().iter().map(|card| card.active_tab_id).collect()
    }

    fn card_mut(&mut self, id: TabId) -> Option<&mut Card> {
        match self {
            Self::Card(card) => card.tabs.contains(&id).then_some(card),
            Self::Split { children, .. } => children.iter_mut().find_map(|c| c.card_mut(id)),
        }
    }

    fn ratios_mut(&mut self, split: u32) -> Option<&mut Vec<f64>> {
        let Self::Split {
            id,
            children,
            ratios,
            ..
        } = self
        else {
            return None;
        };
        if *id == split {
            return Some(ratios);
        }
        children.iter_mut().find_map(|c| c.ratios_mut(split))
    }

    pub(super) fn same_card(&self, tab: TabId, other: TabId) -> bool {
        self.cards()
            .iter()
            .any(|c| c.tabs.contains(&tab) && c.tabs.contains(&other))
    }

    /// Moves `tab` to the card of `target`.
    pub(super) fn with_tab_beside(self, tab: TabId, target: TabId) -> Option<Self> {
        let mut layout = self.retain(&|id| id != tab)?;
        if let Some(card) = layout.card_mut(target) {
            card.tabs.push(tab);
        }
        Some(layout)
    }

    /// Takes out the card of `tab` and gives its room to the card beside it: the one
    /// before it in the innermost split, else the one after. A place that was split
    /// again counts as its first card, which is the one it held before. Returns the
    /// card and a tab of the other one.
    fn take_card(&mut self, tab: TabId) -> Option<(Card, TabId)> {
        let Self::Split {
            children, ratios, ..
        } = self
        else {
            return None;
        };
        let at = children
            .iter_mut()
            .position(|c| c.card_mut(tab).is_some())?;
        if matches!(children[at], Self::Split { .. }) {
            return children[at].take_card(tab);
        }
        let beside = if at == 0 { 1 } else { at - 1 };
        let target = children.get(beside)?.cards()[0].tabs[0];
        ratios[beside] += ratios[at];
        ratios.remove(at);
        let Self::Card(card) = children.remove(at) else {
            return None;
        };
        if children.len() == 1 {
            *self = children.remove(0);
        }
        Some((card, target))
    }

    fn max_split_id(&self) -> u32 {
        match self {
            Self::Card(_) => 0,
            Self::Split { id, children, .. } => children
                .iter()
                .map(Self::max_split_id)
                .max()
                .unwrap_or(0)
                .max(*id),
        }
    }

    /// Drops the tabs that are gone, and every card and split left without any.
    fn retain(mut self, keep: &impl Fn(TabId) -> bool) -> Option<Self> {
        match &mut self {
            Self::Card(card) => {
                card.tabs.retain(|id| keep(*id));
                (!card.tabs.is_empty()).then_some(self)
            }
            Self::Split {
                children, ratios, ..
            } => {
                let mut weights = Vec::new();
                *children = std::mem::take(children)
                    .into_iter()
                    .zip(ratios.iter())
                    .filter_map(|(child, ratio)| {
                        let child = child.retain(keep)?;
                        weights.push(*ratio);
                        Some(child)
                    })
                    .collect();
                match children.len() {
                    0 => None,
                    1 => children.pop(),
                    n => {
                        *ratios = normalized_ratios(&weights, n).unwrap_or_else(|| equal_ratios(n));
                        Some(self)
                    }
                }
            }
        }
    }

    fn insert(&mut self, target: TabId, new_id: u32, card: Card, edge: PaneDirection) {
        let dir = match edge {
            PaneDirection::Left | PaneDirection::Right => SplitDir::Row,
            PaneDirection::Up | PaneDirection::Down => SplitDir::Col,
        };
        let after = matches!(edge, PaneDirection::Right | PaneDirection::Down);
        if let Self::Split {
            dir: own,
            children,
            ratios,
            ..
        } = self
        {
            let Some(at) = children
                .iter_mut()
                .position(|c| c.card_mut(target).is_some())
            else {
                return;
            };
            if *own == dir && matches!(children[at], Self::Card(_)) {
                // The new card takes half of its neighbour; the others keep their size.
                ratios[at] /= 2.0;
                ratios.insert(at, ratios[at]);
                children.insert(at + usize::from(after), Self::Card(card));
            } else {
                children[at].insert(target, new_id, card, edge);
            }
            return;
        }
        let mut children = vec![self.clone()];
        children.insert(usize::from(after), Self::Card(card));
        *self = Self::Split {
            id: new_id,
            dir,
            children,
            ratios: equal_ratios(2),
        };
    }
}

impl Space {
    /// The tree with every tab in `tabs` in exactly one card, or `None` for a
    /// single card. `active` is the tab in front.
    pub(super) fn repair_cards(
        &self,
        layout: WorkspaceLayout,
        tabs: &[TabId],
        active: Option<TabId>,
    ) -> Option<WorkspaceLayout> {
        let mut layout = layout.retain(&|id| tabs.contains(&id))?;
        let known: HashSet<_> = layout.cards().iter().flat_map(|c| c.tabs.clone()).collect();
        // A new tab joins the card used last.
        let home = self
            .page_tab
            .into_iter()
            .chain(self.tab_mru.iter().copied())
            .find(|id| known.contains(id))
            .unwrap_or(layout.cards()[0].tabs[0]);
        let joined: Vec<_> = tabs
            .iter()
            .copied()
            .filter(|id| !known.contains(id))
            .collect();
        layout.card_mut(home)?.tabs.extend(joined);
        self.settle(&mut layout, tabs, active);
        matches!(layout, WorkspaceLayout::Split { .. }).then_some(layout)
    }

    /// A page chooses its tab without changing the one the desktop shows.
    pub fn use_card_of(&mut self, tab: TabId) {
        self.page_tab = Some(tab);
    }

    fn settle(&self, layout: &mut WorkspaceLayout, order: &[TabId], active: Option<TabId>) {
        match layout {
            WorkspaceLayout::Card(card) => {
                card.tabs
                    .sort_by_key(|id| order.iter().position(|tab| tab == id));
                if let Some(id) = active.filter(|id| card.tabs.contains(id)) {
                    card.active_tab_id = id;
                } else if !card.tabs.contains(&card.active_tab_id) {
                    let recent = self
                        .tab_mru
                        .iter()
                        .copied()
                        .find(|id| card.tabs.contains(id));
                    card.active_tab_id = recent.unwrap_or(card.tabs[0]);
                }
            }
            WorkspaceLayout::Split { children, .. } => {
                for child in children {
                    self.settle(child, order, active);
                }
            }
        }
    }

    fn split_card(
        &mut self,
        tab: TabId,
        target: TabId,
        edge: PaneDirection,
    ) -> Result<(), WorkspaceError> {
        let mut group = self
            .group(target)
            .cloned()
            .unwrap_or_else(|| TabGroup::of(vec![target], target));
        let layout = WorkspaceLayout::from(&group);
        // Its own card moves whole, so the anchor must be a tab that stays.
        let anchor = layout
            .cards()
            .into_iter()
            .find(|card| card.tabs.contains(&target))
            .and_then(|card| card.tabs.iter().copied().find(|id| *id != tab))
            .ok_or(WorkspaceError::InvalidValue)?;
        // `ResizeCards` names a split by its id alone, so it is unique in the Space.
        let highest = self.tab_groups.iter().filter_map(|g| g.layout.as_ref());
        let highest = highest
            .map(WorkspaceLayout::max_split_id)
            .max()
            .unwrap_or(0);
        let id = highest.checked_add(1).ok_or(WorkspaceError::IdExhausted)?;
        let mut layout = layout
            .retain(&|id| id != tab)
            .ok_or(WorkspaceError::InvalidValue)?;
        if layout.cards().len() >= MAX_CARDS {
            return Err(WorkspaceError::InvalidValue);
        }
        layout.insert(
            anchor,
            id,
            Card {
                tabs: vec![tab],
                active_tab_id: tab,
            },
            edge,
        );
        group.layout = Some(layout);
        if !group.tabs.contains(&tab) {
            group.tabs.push(tab);
        }
        self.tab_groups
            .retain(|other| !other.tabs.contains(&target));
        self.leave_group(tab);
        self.tab_groups.push(group);
        Ok(())
    }

    fn join_card(&mut self, tab: TabId) -> Result<(), WorkspaceError> {
        let mut order = self.tab_ids();
        let layout = self
            .tab_groups
            .iter_mut()
            .find(|group| group.tabs.contains(&tab))
            .and_then(|group| group.layout.as_mut())
            .ok_or(WorkspaceError::InvalidValue)?;
        let (card, target) = layout.take_card(tab).ok_or(WorkspaceError::InvalidValue)?;
        let beside = layout
            .card_mut(target)
            .ok_or(WorkspaceError::InvalidValue)?;
        // A card lists its tabs in the order of the Space.
        order.retain(|id| !card.tabs.contains(id));
        let end = order
            .iter()
            .rposition(|id| beside.tabs.contains(id))
            .map_or(0, |at| at + 1);
        order.splice(end..end, card.tabs.iter().copied());
        beside.tabs.extend(card.tabs);
        beside.active_tab_id = card.active_tab_id;
        self.set_order(&order);
        Ok(())
    }
}

impl WorkspaceLayout {
    /// A saved tree, with positions among the tabs. One this build cannot use is
    /// ignored: the tabs then share one card.
    pub(super) fn load(
        saved: &serde_json::Value,
        ids: &[TabId],
        splits: &mut HashSet<u32>,
    ) -> Option<Self> {
        let mut layout = Self::deserialize(saved).ok()?;
        layout.map_ids(&|index| ids.get(index as usize).copied().unwrap_or(0));
        let mut with_these = splits.clone();
        if !layout.valid(&mut HashSet::new(), &mut with_these) || layout.cards().len() > MAX_CARDS {
            return None;
        }
        *splits = with_these;
        Some(layout)
    }

    pub(super) fn map_ids(&mut self, to: &impl Fn(u32) -> u32) {
        match self {
            Self::Card(card) => {
                card.tabs.iter_mut().for_each(|id| *id = to(*id));
                card.active_tab_id = to(card.active_tab_id);
            }
            Self::Split { children, .. } => children.iter_mut().for_each(|c| c.map_ids(to)),
        }
    }

    pub(super) fn valid(&self, tabs: &mut HashSet<TabId>, splits: &mut HashSet<u32>) -> bool {
        match self {
            Self::Card(card) => card.tabs.iter().all(|id| tabs.insert(*id)),
            Self::Split {
                id,
                children,
                ratios,
                ..
            } => {
                splits.insert(*id)
                    && children.len() >= 2
                    && normalized_ratios(ratios, children.len()).is_some()
                    && children.iter().all(|c| c.valid(tabs, splits))
            }
        }
    }
}

impl Workspace {
    pub(super) fn split_card(
        &mut self,
        tab: TabId,
        target: TabId,
        edge: PaneDirection,
    ) -> Result<(), WorkspaceError> {
        let (space, _) = self.tab_location(tab)?;
        if self.tab_location(target)?.0 != space {
            return Err(WorkspaceError::InvalidValue);
        }
        self.spaces[space].split_card(tab, target, edge)
    }

    pub(super) fn join_card(&mut self, space: usize, tab: TabId) -> Result<(), WorkspaceError> {
        self.spaces[space].join_card(tab)?;
        self.follow_strip(space);
        Ok(())
    }

    pub(super) fn resize_cards(
        &mut self,
        space_id: &str,
        split: u32,
        ratios: &[f64],
    ) -> Result<(), WorkspaceError> {
        let space = self.space_index(space_id)?;
        let current = self.spaces[space]
            .tab_groups
            .iter_mut()
            .filter_map(|group| group.layout.as_mut())
            .find_map(|layout| layout.ratios_mut(split))
            .ok_or(WorkspaceError::InvalidValue)?;
        *current = normalized_ratios(ratios, current.len()).ok_or(WorkspaceError::InvalidValue)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/cards.rs"]
mod tests;

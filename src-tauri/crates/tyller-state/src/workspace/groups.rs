//! The main tabs of a Space. Tabs stay in `Space::tabs`; a group only says which
//! of them share a main tab, and is repaired from that list.

use super::cards::{Card, WorkspaceLayout};
use super::*;
use serde_json::Value;

/// A main tab with its sub tabs. A tab in no group is a main tab of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TabGroup {
    pub tabs: Vec<TabId>,
    pub active_tab_id: TabId,
    /// `None` is one card with every tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<WorkspaceLayout>,
    /// The agent whose workers open here. Only such a group may hold one tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl TabGroup {
    pub(super) fn of(tabs: Vec<TabId>, active_tab_id: TabId) -> Self {
        Self {
            tabs,
            active_tab_id,
            layout: None,
            agent: None,
        }
    }

    fn map_ids(&mut self, to: &impl Fn(u32) -> u32) {
        self.tabs.iter_mut().for_each(|id| *id = to(*id));
        self.active_tab_id = to(self.active_tab_id);
        if let Some(layout) = &mut self.layout {
            layout.map_ids(to);
        }
    }
}

impl Space {
    pub(super) fn tab_ids(&self) -> Vec<TabId> {
        self.tabs.iter().map(|tab| tab.id).collect()
    }

    pub(super) fn group(&self, tab: TabId) -> Option<&TabGroup> {
        self.tab_groups
            .iter()
            .find(|group| group.tabs.contains(&tab))
    }

    /// The groups with only the tabs in `tabs`, in the order of the strip. `active`
    /// is the tab in front, which a browser page chooses itself.
    pub fn groups(&self, tabs: &[TabId], active: Option<TabId>) -> Vec<TabGroup> {
        let at = |id: &TabId| tabs.iter().position(|tab| tab == id);
        let mut groups: Vec<_> = self
            .tab_groups
            .iter()
            .filter_map(|group| {
                let mut group = group.clone();
                group.tabs.retain(|id| at(id).is_some());
                group.tabs.sort_by_key(at);
                let first = *group.tabs.first()?;
                if group.tabs.len() < 2 && group.agent.is_none() {
                    return None;
                }
                group.active_tab_id = active
                    .into_iter()
                    .chain([group.active_tab_id])
                    .chain(self.tab_mru.iter().copied())
                    .find(|id| group.tabs.contains(id))
                    .unwrap_or(first);
                let front = Some(group.active_tab_id);
                group.layout = group
                    .layout
                    .and_then(|tree| self.repair_cards(tree, &group.tabs, front));
                Some(group)
            })
            .collect();
        groups.sort_by_key(|group| at(&group.tabs[0]));
        groups
    }

    /// The first tab of every main tab, as the strip lists them.
    pub(super) fn main_tabs(&self) -> Vec<TabId> {
        let first = |id: &TabId| self.group(*id).is_none_or(|group| group.tabs[0] == *id);
        self.tab_ids().into_iter().filter(first).collect()
    }

    /// Every tab of the main tab that holds `tab`.
    pub fn main_tab_members(&self, tab: TabId) -> Vec<TabId> {
        self.group(tab)
            .map_or_else(|| vec![tab], |group| group.tabs.clone())
    }

    /// The tab that shows when the main tab of `tab` is chosen.
    pub(super) fn front_of(&self, tab: TabId) -> TabId {
        self.group(tab).map_or(tab, |group| group.active_tab_id)
    }

    /// The tab that shows when the last main tab is chosen.
    pub(super) fn last_front(&self) -> Option<TabId> {
        self.main_tabs().last().map(|tab| self.front_of(*tab))
    }

    pub(super) fn set_order(&mut self, order: &[TabId]) {
        self.tabs
            .sort_by_key(|tab| order.iter().position(|id| *id == tab.id));
    }

    fn sync_groups(&mut self) {
        if self.tab_groups.is_empty() {
            return;
        }
        self.tab_groups = self.groups(&self.tab_ids(), self.active_tab_id);
        // The tabs of a group stand together, where its first one is.
        let order: Vec<_> = self
            .main_tabs()
            .into_iter()
            .flat_map(|tab| self.main_tab_members(tab))
            .collect();
        self.set_order(&order);
        // Tabs in front of the other cards of the main tab in use are on screen with
        // the active one. A Space that is not shown yet keeps its shells asleep.
        let Some(active) = self.active_tab_id else {
            return;
        };
        if !self.tabs.iter().any(|tab| tab.id == active && !tab.cold) {
            return;
        }
        let shown = self
            .group(active)
            .and_then(|group| group.layout.as_ref())
            .map_or_else(Vec::new, WorkspaceLayout::front);
        for tab in self.tabs.iter_mut().filter(|tab| shown.contains(&tab.id)) {
            tab.cold = false;
        }
    }

    pub(super) fn leave_group(&mut self, tab: TabId) {
        for group in &mut self.tab_groups {
            group.tabs.retain(|id| *id != tab);
        }
    }

    fn is_private(&self, id: TabId) -> bool {
        self.tabs.iter().any(|tab| {
            tab.id == id && matches!(&tab.kind, TabKind::Terminal(terminal) if terminal.private)
        })
    }

    /// Puts a new tab in the main tab in use. A private terminal stays alone.
    pub(super) fn join_in_use(&mut self, tab: TabId, in_use: Option<TabId>) {
        let Some(anchor) = in_use.filter(|id| *id != tab && self.tabs.iter().any(|t| t.id == *id))
        else {
            return;
        };
        let group = self
            .tab_groups
            .iter()
            .position(|group| group.tabs.contains(&anchor));
        if self.is_private(tab) || (group.is_none() && self.is_private(anchor)) {
            return;
        }
        match group {
            Some(at) => self.tab_groups[at].tabs.push(tab),
            None => self
                .tab_groups
                .push(TabGroup::of(vec![anchor, tab], anchor)),
        }
    }

    /// A preview that takes the place of another keeps its group and card.
    pub(super) fn replace_in_group(&mut self, old: TabId, new: TabId) {
        for group in &mut self.tab_groups {
            group.map_ids(&|id| if id == old { new } else { id });
        }
        if self.page_tab == Some(old) {
            self.page_tab = Some(new);
        }
    }

    /// Puts `tab` in the card of `target` when they share a main tab. Dropped beside
    /// another main tab it becomes one of its own there, as upstream.
    pub(super) fn place_in_group(&mut self, tab: TabId, target: TabId) {
        let both =
            |group: &&mut TabGroup| group.tabs.contains(&tab) && group.tabs.contains(&target);
        if let Some(group) = self.tab_groups.iter_mut().find(both) {
            group.layout = group
                .layout
                .take()
                .and_then(|tree| tree.with_tab_beside(tab, target));
        } else {
            self.leave_group(tab);
        }
    }

    /// Whether one row shows both tabs.
    pub(super) fn same_card(&self, tab: TabId, other: TabId) -> bool {
        self.group(tab).is_some_and(|group| {
            group.tabs.contains(&other)
                && group
                    .layout
                    .as_ref()
                    .is_none_or(|tree| tree.same_card(tab, other))
        })
    }

    /// The tab that shows after `closing` when the tabs in `gone` leave with it: the
    /// nearest of its card, then of its group, then what the next main tab had in front.
    pub(super) fn fallback(&self, closing: TabId, gone: &[TabId]) -> Option<TabId> {
        let index = self.tabs.iter().position(|tab| tab.id == closing)?;
        let own = self.main_tab_members(closing);
        let next = self.tabs[..index]
            .iter()
            .rev()
            .chain(&self.tabs[index + 1..])
            .map(|tab| tab.id)
            .filter(|id| !gone.contains(id))
            // The first of the nearest wins.
            .min_by_key(|id| (!own.contains(id), !self.same_card(closing, *id)))?;
        let front = self.front_of(next);
        Some(if own.contains(&next) || gone.contains(&front) {
            next
        } else {
            front
        })
    }

    /// Moves a tab within its card. `false` for a tab without a group.
    fn reorder_in_card(&mut self, tab: TabId, gap: usize) -> bool {
        if self.group(tab).is_none() {
            return false;
        }
        let mut order = self.tab_ids();
        let (slots, mut card): (Vec<usize>, Vec<TabId>) = order
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, id)| self.same_card(tab, *id))
            .unzip();
        let gap = slots.partition_point(|slot| *slot < gap);
        shift(&mut card, tab, gap);
        for (slot, id) in slots.into_iter().zip(card) {
            order[slot] = id;
        }
        self.set_order(&order);
        true
    }

    fn reorder_main_tab(&mut self, tab: TabId, gap: usize) {
        let mut mains = self.main_tabs();
        shift(&mut mains, self.main_tab_members(tab)[0], gap);
        let order: Vec<_> = mains
            .into_iter()
            .flat_map(|id| self.main_tab_members(id))
            .collect();
        self.set_order(&order);
    }

    /// Tab ids become positions among the saved tabs, as `activeTabIndex` is. The
    /// number of tabs tells a later load whether another build changed them.
    pub(super) fn saved_groups(&self, saved: &[TabId]) -> Option<Value> {
        let mut groups = self.groups(saved, None);
        for group in &mut groups {
            group.map_ids(&|id| saved.iter().position(|tab| *tab == id).unwrap_or(0) as u32);
        }
        (!groups.is_empty())
            .then(|| serde_json::json!({ "tabCount": saved.len(), "groups": groups }))
    }

    /// `false` when the groups are of another list of tabs. What is damaged is left
    /// out, and its tabs are main tabs.
    pub(super) fn load_groups(&mut self, saved: &Value) -> bool {
        let ids = self.tab_ids();
        let Some(groups) = saved["groups"].as_array() else {
            return false;
        };
        if saved["tabCount"].as_u64() != Some(ids.len() as u64) {
            return false;
        }
        let tab_at = |value: &Value| ids.get(usize::try_from(value.as_u64()?).ok()?).copied();
        let mut seen = HashSet::new();
        let mut splits = HashSet::new();
        for group in groups {
            let tabs: Option<Vec<_>> = group["tabs"]
                .as_array()
                .and_then(|tabs| tabs.iter().map(tab_at).collect());
            let Some(tabs) = tabs.filter(|tabs| !tabs.is_empty()) else {
                continue;
            };
            let mut with_these = seen.clone();
            if !tabs.iter().all(|id| with_these.insert(*id)) {
                continue;
            }
            seen = with_these;
            self.tab_groups.push(TabGroup {
                active_tab_id: tab_at(&group["activeTabId"]).unwrap_or(tabs[0]),
                layout: WorkspaceLayout::load(&group["layout"], &ids, &mut splits),
                agent: group["agent"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned),
                tabs,
            });
        }
        self.sync_groups();
        true
    }

    /// The one tree of builds before the groups: all tabs share a main tab.
    pub(super) fn load_cards(&mut self, saved: &Value) {
        let ids = self.tab_ids();
        let layout = WorkspaceLayout::load(saved, &ids, &mut HashSet::new());
        if let (Some(layout), Some(active)) = (layout, self.active_tab_id) {
            self.tab_groups = vec![TabGroup {
                layout: Some(layout),
                ..TabGroup::of(ids, active)
            }];
            self.sync_groups();
        }
    }
}

/// Moves `item` to the gap `gap` of `list`.
fn shift(list: &mut Vec<TabId>, item: TabId, gap: usize) {
    if let Some(from) = list.iter().position(|id| *id == item) {
        let target = gap.min(list.len()) - usize::from(gap > from);
        list.remove(from);
        list.insert(target, item);
    }
}

impl Workspace {
    pub(super) fn sync_groups(&mut self) {
        for space in 0..self.spaces.len() {
            let before = self.spaces[space].tab_ids();
            self.spaces[space].sync_groups();
            if self.spaces[space].tab_ids() != before {
                self.follow_strip(space);
            }
        }
    }

    /// The tabs of a Space keep their places in the combined order, in its new order.
    pub(super) fn follow_strip(&mut self, space: usize) {
        let ids = self.spaces[space].tab_ids();
        let slots = self.tab_order.iter_mut().filter(|id| ids.contains(id));
        for (slot, id) in slots.zip(&ids) {
            *slot = *id;
        }
    }

    pub(super) fn reorder_in_card(&mut self, space: usize, tab: TabId, gap: usize) -> bool {
        let moved = self.spaces[space].reorder_in_card(tab, gap);
        if moved {
            self.follow_strip(space);
        }
        moved
    }

    pub(super) fn reorder_main_tab(&mut self, space: usize, tab: TabId, gap: usize) {
        self.spaces[space].reorder_main_tab(tab, gap);
        self.follow_strip(space);
    }

    /// Puts a tab opened for an agent in the main tab of `agent`, made at the end of
    /// the strip when there is none. With `None` it is a main tab of its own there.
    pub fn place_agent_tab(
        &mut self,
        tab: TabId,
        agent: Option<&str>,
    ) -> Result<(), WorkspaceError> {
        let (index, at) = self.tab_location(tab)?;
        let space = &mut self.spaces[index];
        space.leave_group(tab);
        let moved = space.tabs.remove(at);
        space.tabs.push(moved);
        if let Some(agent) = agent {
            validate_name(agent)?;
            let own = |group: &&mut TabGroup| group.agent.as_deref() == Some(agent);
            match space.tab_groups.iter_mut().find(own) {
                Some(group) => group.tabs.push(tab),
                None => space.tab_groups.push(TabGroup {
                    agent: Some(agent.to_owned()),
                    ..TabGroup::of(vec![tab], tab)
                }),
            }
        }
        self.follow_strip(index);
        self.sync_groups();
        Ok(())
    }
}

impl From<&TabGroup> for WorkspaceLayout {
    fn from(group: &TabGroup) -> Self {
        group.layout.clone().unwrap_or_else(|| {
            Self::Card(Card {
                tabs: group.tabs.clone(),
                active_tab_id: group.active_tab_id,
            })
        })
    }
}

#[cfg(test)]
#[path = "tests/groups.rs"]
mod tests;

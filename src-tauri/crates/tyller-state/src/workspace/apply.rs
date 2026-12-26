//! Applies a `WorkspaceCommand`.

use super::command::{TabEdge, WorkspaceCommand};
use super::paths::{normalize_path, suffix_under};
use super::spaces::{validate_name, validate_time};
use super::tab::{terminal_title, title_from_url};
use super::{Orchestration, SpaceId, TabId, TabKind, Workspace, WorkspaceError};

impl Workspace {
    pub fn affected_spaces(&self, command: &WorkspaceCommand) -> Vec<SpaceId> {
        use WorkspaceCommand::*;
        let id_of = |(space, _): (usize, usize)| self.spaces[space].meta.id.clone();
        match command {
            OpenTab { space_id, tab, .. } => {
                let existing = match tab {
                    super::OpenTab::GitCommitFile { repo_root, sha, path, .. } => self.find_tab(|kind| {
                        matches!(kind, TabKind::GitCommitFile { repo_root: repo, sha: commit, path: candidate, .. }
                            if repo == repo_root && commit == sha && candidate == path)
                    }),
                    _ => None,
                };
                vec![existing.map_or_else(|| space_id.clone(), id_of)]
            }
            SwitchSpace { space_id }
            | FocusTabByIndex { space_id, .. }
            | SetSpaceRoot { space_id, .. }
            | SetSpaceView { space_id, .. }
            | SetOrchestration { space_id, .. }
            | ResizeCards { space_id, .. }
            | OpenWorkspace { space_id, .. } => vec![space_id.clone()],
            RetargetPath { from, env, .. } => {
                let from = normalize_path(from);
                self.spaces.iter().filter(|space| {
                    space.meta.env == *env && space.tabs.iter().any(|tab| {
                        matches!(&tab.kind, TabKind::Editor { path, .. } | TabKind::Markdown { path, .. }
                            if suffix_under(&normalize_path(path), &from, env).is_some())
                    })
                }).map(|space| space.meta.id.clone()).collect()
            }
            CycleSpace { step } => self
                .cycle_target(*step)
                .map(str::to_owned)
                .into_iter()
                .collect(),
            MoveTab {
                tab_id,
                target_space_id,
            } => {
                let mut affected = vec![target_space_id.clone()];
                if let Ok(source) = self.tab_location(*tab_id) {
                    let source = id_of(source);
                    if source != *target_space_id {
                        affected.push(source);
                    }
                }
                affected
            }
            PlaceTab {
                tab_id,
                target_tab_id,
                ..
            } => {
                let mut affected: Vec<_> =
                    self.tab_location(*tab_id).map(id_of).into_iter().collect();
                if let Ok(target) = self.tab_location(*target_tab_id) {
                    let target = id_of(target);
                    if !affected.contains(&target) {
                        affected.push(target);
                    }
                }
                affected
            }
            FocusTab { tab_id }
            | SplitCard { tab_id, .. }
            | JoinCard { tab_id, .. }
            | ReorderTabByGap { tab_id, .. }
            | ReorderWorkspaceByGap { tab_id, .. }
            | RenameTab { tab_id, .. }
            | PinTab { tab_id }
            | SetEditorDirty { tab_id, .. }
            | SetOverrideLanguage { tab_id, .. }
            | SetMarkdownView { tab_id, .. }
            | SetPreviewUrl { tab_id, .. } => {
                self.tab_location(*tab_id).map(id_of).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn apply(
        &mut self,
        command: WorkspaceCommand,
        now: f64,
    ) -> Result<Option<TabId>, WorkspaceError> {
        let result = self.apply_command(command, now);
        self.sync_groups();
        result
    }

    fn apply_command(
        &mut self,
        command: WorkspaceCommand,
        now: f64,
    ) -> Result<Option<TabId>, WorkspaceError> {
        use WorkspaceCommand::*;
        match command {
            CreateSpace { name, root, env } => {
                validate_time(now)?;
                return self.create_space(name, root, env, now).map(Some);
            }
            RenameSpace { space_id, name } => {
                validate_name(&name)?;
                validate_time(now)?;
                let meta = self.meta_mut(&space_id)?;
                if meta.name != name {
                    meta.name = name;
                    meta.updated_at = now;
                }
            }
            SetOrchestration {
                space_id,
                enabled,
                expected_revision,
                activation_epoch,
            } => {
                validate_time(now)?;
                let meta = self.meta_mut(&space_id)?;
                let current = meta.orchestration;
                let revision = current.map_or(0, |o| o.revision);
                let epoch = current.map_or(0, |o| o.activation_epoch);
                if revision != expected_revision || epoch != activation_epoch {
                    return Err(WorkspaceError::InvalidValue);
                }
                if current.is_some_and(|o| o.enabled) != enabled {
                    meta.orchestration = Some(Orchestration {
                        enabled,
                        revision: revision
                            .checked_add(1)
                            .ok_or(WorkspaceError::InvalidValue)?,
                        activation_epoch: epoch
                            .checked_add(1)
                            .ok_or(WorkspaceError::InvalidValue)?,
                    });
                    meta.updated_at = now;
                }
            }
            SetSpaceRoot { space_id, root } => {
                validate_time(now)?;
                let meta = self.meta_mut(&space_id)?;
                if meta.root != root {
                    meta.root = root.clone();
                    meta.updated_at = now;
                }
            }
            SetSpaceColor { space_id, color } => {
                validate_time(now)?;
                if color.is_some_and(|color| color >= 8) {
                    return Err(WorkspaceError::InvalidValue);
                }
                let meta = self.meta_mut(&space_id)?;
                if meta.color != color {
                    meta.color = color;
                    meta.updated_at = now;
                }
            }
            SetSpaceView { space_id, view } => {
                validate_time(now)?;
                let meta = self.meta_mut(&space_id)?;
                if meta.view != view {
                    meta.view = view.clone();
                    meta.updated_at = now;
                }
            }
            ReorderSpaces { ordered_ids } => self.reorder_spaces(&ordered_ids)?,
            SwitchSpace { space_id } => self.switch_space(&space_id)?,
            CycleSpace { step } => {
                if let Some(id) = self.cycle_target(step).map(str::to_owned) {
                    self.switch_space(&id)?;
                }
            }
            OpenTab {
                space_id,
                tab,
                activate,
            } => {
                let space = self.space_index(&space_id)?;
                return self.open_tab(space, tab, activate).map(Some);
            }
            OpenWorkspace { space_id, cwd } => {
                let space = self.space_index(&space_id)?;
                let tab = super::OpenTab::Terminal {
                    cwd,
                    blocks: false,
                    private: false,
                    shell: None,
                };
                let id = self.open_tab(space, tab, true)?;
                self.spaces[space].leave_group(id);
                return Ok(Some(id));
            }
            FocusTab { tab_id } => {
                let (space, _) = self.tab_location(tab_id)?;
                self.focus_tab(space, tab_id)?;
            }
            FocusTabByIndex { space_id, index } => {
                let space = self.space_index(&space_id)?;
                let main = self.spaces[space].main_tabs().get(index as usize).copied();
                let tab = self.spaces[space].front_of(main.ok_or(WorkspaceError::UnknownTab)?);
                self.focus_tab(space, tab)?;
            }
            ReorderTabByGap { tab_id, gap } => {
                let (space, from) = self.tab_location(tab_id)?;
                let gap = usize::try_from(gap)
                    .unwrap_or(0)
                    .min(self.spaces[space].tabs.len());
                if self.reorder_in_card(space, tab_id, gap) {
                    return Ok(None);
                }
                let target = gap - usize::from(gap > from);
                if target != from {
                    let anchor = self.spaces[space].tabs[target].id;
                    let edge = if target > from {
                        TabEdge::After
                    } else {
                        TabEdge::Before
                    };
                    self.place_tab_order(tab_id, anchor, edge);
                }
                self.move_tab(space, from, space, gap)?;
            }
            ReorderWorkspaceByGap { tab_id, gap } => {
                let (space, _) = self.tab_location(tab_id)?;
                self.reorder_main_tab(space, tab_id, usize::try_from(gap).unwrap_or(0));
            }
            MoveTab {
                tab_id,
                target_space_id,
            } => {
                let (source, tab) = self.tab_location(tab_id)?;
                let target = self.space_index(&target_space_id)?;
                if source != target {
                    let insert_at = self.move_tab_index(tab_id, target);
                    self.move_tab(source, tab, target, insert_at)?;
                }
            }
            PlaceTab {
                tab_id,
                target_tab_id,
                edge,
            } => {
                let (source, tab) = self.tab_location(tab_id)?;
                let (target, anchor) = self.tab_location(target_tab_id)?;
                if tab_id != target_tab_id {
                    self.move_tab(
                        source,
                        tab,
                        target,
                        anchor + usize::from(edge == TabEdge::After),
                    )?;
                    self.place_tab_order(tab_id, target_tab_id, edge);
                    self.spaces[target].place_in_group(tab_id, target_tab_id);
                }
            }
            SplitCard {
                tab_id,
                target_tab_id,
                edge,
            } => {
                self.split_card(tab_id, target_tab_id, edge)?;
            }
            JoinCard { tab_id, activate } => {
                let (space, _) = self.tab_location(tab_id)?;
                self.join_card(space, tab_id)?;
                if activate {
                    self.focus_tab(space, tab_id)?;
                }
            }
            ResizeCards {
                space_id,
                split_id,
                ratios,
            } => {
                self.resize_cards(&space_id, split_id, &ratios)?;
            }
            RenameTab { tab_id, title } => {
                let tab = self.tab_mut(tab_id)?;
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    let title = title.trim();
                    if title.contains('\0') {
                        return Err(WorkspaceError::InvalidValue);
                    }
                    terminal.custom_title = (!title.is_empty()).then(|| title.to_owned());
                    tab.title = terminal
                        .custom_title
                        .clone()
                        .unwrap_or_else(|| terminal_title(terminal));
                } else {
                    validate_name(&title)?;
                    tab.title = title;
                }
            }
            PinTab { tab_id } => self.tab_mut(tab_id)?.pin(),
            SetEditorDirty { tab_id, dirty } => {
                let tab = self.tab_mut(tab_id)?;
                let TabKind::Editor {
                    dirty: current,
                    preview,
                    ..
                } = &mut tab.kind
                else {
                    return Err(WorkspaceError::WrongTabKind);
                };
                *current = dirty;
                if dirty {
                    *preview = false;
                }
            }
            SetOverrideLanguage { tab_id, language } => {
                let tab = self.tab_mut(tab_id)?;
                let TabKind::Editor {
                    override_language, ..
                } = &mut tab.kind
                else {
                    return Err(WorkspaceError::WrongTabKind);
                };
                *override_language = language;
            }
            SetMarkdownView { tab_id, rendered } => {
                self.tab_mut(tab_id)?.set_markdown_view(rendered)?
            }
            SetPreviewUrl { tab_id, url } => {
                let tab = self.tab_mut(tab_id)?;
                let TabKind::Preview { url: current } = &mut tab.kind else {
                    return Err(WorkspaceError::WrongTabKind);
                };
                if *current != url {
                    tab.title = title_from_url(&url);
                    *current = url;
                }
            }
            RetargetPath { from, to, env } => {
                validate_name(&from)?;
                validate_name(&to)?;
                let from = normalize_path(&from);
                let to = normalize_path(&to);
                for tab in self
                    .spaces
                    .iter_mut()
                    .filter(|space| space.meta.env == env)
                    .flat_map(|space| &mut space.tabs)
                {
                    if let TabKind::Editor { path, .. } | TabKind::Markdown { path, .. } =
                        &mut tab.kind
                    {
                        let normalized = normalize_path(path);
                        if let Some(suffix) = suffix_under(&normalized, &from, &env) {
                            *path = format!("{to}{suffix}");
                            tab.title = path.rsplit('/').next().unwrap_or(path).to_owned();
                        }
                    }
                }
            }
        }
        Ok(None)
    }
}

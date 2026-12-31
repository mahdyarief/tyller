//! Opens, focuses and moves tabs.

use tyller_workspace_core::env::WorkspaceEnv;

use super::command::OpenTab;
use super::pane::{PaneNode, TerminalTab};
use super::paths::{drive_path, normalize_path};
use super::spaces::validate_name;
use super::tab::{basename, title_from_url};
use super::{pane, GitDiffMode, Space, Tab, TabId, TabKind, Workspace, WorkspaceError};

/// The page of the Coordinator, as `coordinatorUrl` in the web code. A Space has one.
const COORDINATOR_URL: &str = "tyller://Coordinator";

impl Workspace {
    pub(crate) fn fresh_terminal(
        &mut self,
        cwd: Option<String>,
        blocks: bool,
        private: bool,
        cold: bool,
        shell: Option<String>,
    ) -> Result<Tab, WorkspaceError> {
        if cwd.as_deref().is_some_and(|path| path.contains('\0')) {
            return Err(WorkspaceError::InvalidValue);
        }
        let id = self.alloc_tab_id()?;
        let leaf_id = self.alloc_leaf_id()?;
        let pane_id = self.alloc_pane_id()?;
        let title = match (blocks, private, cold) {
            (true, _, _) => "blocks",
            (_, true, _) => "private",
            (_, _, true) => cwd
                .as_deref()
                .filter(|cwd| !cwd.is_empty())
                .map_or("shell", basename),
            _ => "shell",
        }
        .to_owned();
        Ok(Tab {
            id,
            title,
            cold,
            kind: TabKind::Terminal(TerminalTab {
                tree: PaneNode::leaf(leaf_id, cwd.clone()).with_pane_id(pane_id),
                active_leaf_id: leaf_id,
                cwd,
                blocks,
                private,
                custom_title: None,
                shell,
            }),
        })
    }

    pub(super) fn focus_tab(
        &mut self,
        space_index: usize,
        tab_id: TabId,
    ) -> Result<(), WorkspaceError> {
        let space = &mut self.spaces[space_index];
        space.select_tab(tab_id);
        let space_id = space.meta.id.clone();
        self.select_space(&space_id)
    }

    pub(super) fn move_tab(
        &mut self,
        from_space: usize,
        from: usize,
        to_space: usize,
        mut insert_at: usize,
    ) -> Result<(), WorkspaceError> {
        if from_space == to_space {
            let tabs = &mut self.spaces[from_space].tabs;
            if insert_at > from {
                insert_at -= 1;
            }
            if insert_at != from {
                let moved = tabs.remove(from);
                tabs.insert(insert_at, moved);
            }
            return Ok(());
        }

        let source = &self.spaces[from_space];
        let tab = &source.tabs[from];
        if source.meta.env != self.spaces[to_space].meta.env
            && !tab.cold
            && matches!(
                tab.kind,
                TabKind::Terminal(_) | TabKind::Editor { dirty: true, .. }
            )
        {
            return Err(WorkspaceError::InvalidValue);
        }

        let id = tab.id;
        let source = &mut self.spaces[from_space];
        let fallback = source.fallback(id, &[id]);
        let moved = source.tabs.remove(from);
        let was_selected = source.active_tab_id == Some(id);
        let source_visible = self.active_id.as_deref() == Some(&source.meta.id);
        source.tab_mru.retain(|entry| *entry != id);
        if was_selected {
            source.active_tab_id = fallback;
            if let Some(fallback) = fallback {
                if source_visible {
                    source.select_tab(fallback);
                } else {
                    source.remember_tab(fallback);
                }
            }
        }
        let target = &mut self.spaces[to_space];
        target.tabs.insert(insert_at, moved);
        let follow = source_visible && was_selected && fallback.is_none();
        if follow {
            self.focus_tab(to_space, id)?;
        } else if target.active_tab_id.is_none() {
            if self.active_id.as_deref() == Some(&target.meta.id) {
                target.select_tab(id);
            } else {
                target.remember_tab(id);
            }
        }
        Ok(())
    }

    pub(super) fn open_tab(
        &mut self,
        mut space_index: usize,
        input: OpenTab,
        activate: bool,
    ) -> Result<TabId, WorkspaceError> {
        let mut existing = None;
        let mut replace = None;
        let space = &self.spaces[space_index];
        let tabs = &space.tabs;
        let in_use = space
            .page_tab
            .filter(|id| tabs.iter().any(|tab| tab.id == *id))
            .or(space.active_tab_id);
        // Only a preview in the row in use gives its place to the next one.
        let in_row = |id: TabId| in_use.is_some_and(|used| used == id || space.same_card(used, id));
        let tab = match input {
            OpenTab::Terminal {
                cwd,
                blocks,
                private,
                shell,
            } => {
                if blocks && private {
                    return Err(WorkspaceError::InvalidValue);
                }
                if shell.as_deref().is_some_and(|s| s.contains('\0')) {
                    return Err(WorkspaceError::InvalidValue);
                }
                self.fresh_terminal(cwd, blocks, private, !activate, shell)?
            }
            OpenTab::AgentGroup {
                cwd,
                title,
                instances,
            } => {
                validate_name(&title)?;
                if cwd.as_deref().is_some_and(|path| path.contains('\0')) {
                    return Err(WorkspaceError::InvalidValue);
                }
                if !(1..=pane::MAX_PANES_PER_TAB as u8).contains(&instances) {
                    return Err(WorkspaceError::InvalidValue);
                }
                let id = self.alloc_tab_id()?;
                let mut leaf_ids: Vec<crate::workspace::LeafId> = Vec::new();
                let mut pane_ids: Vec<crate::workspace::PaneId> = Vec::new();
                for _ in 0..(instances as usize + 3) {
                    leaf_ids.push(self.alloc_leaf_id()?);
                }
                for _ in 0..instances {
                    pane_ids.push(self.alloc_pane_id()?);
                }
                let mut li = leaf_ids.into_iter();
                let mut pi = pane_ids.into_iter();
                let tree = pane::create_agent_pane_plan(
                    instances,
                    || li.next().ok_or(WorkspaceError::InvalidValue),
                    || pi.next().ok_or(WorkspaceError::InvalidValue),
                    cwd.clone(),
                )?;
                let active_leaf_id = tree.leaf_ids()[0];
                Tab {
                    id,
                    title: title.clone(),
                    cold: !activate,
                    kind: TabKind::Terminal(TerminalTab {
                        tree,
                        active_leaf_id,
                        cwd,
                        blocks: false,
                        private: false,
                        custom_title: Some(title),
                        shell: None,
                    }),
                }
            }
            OpenTab::Editor { path, pin } => {
                validate_name(&path)?;
                if let Some(index) = editor_index(&self.spaces[space_index], &path, pin) {
                    let tab = &mut self.spaces[space_index].tabs[index];
                    if pin {
                        tab.pin();
                    }
                    let id = tab.id;
                    if activate {
                        self.focus_tab(space_index, id)?;
                    }
                    return Ok(id);
                }
                if !pin {
                    replace = tabs.iter().position(|tab| {
                        matches!(tab.kind, TabKind::Editor { preview: true, .. }) && in_row(tab.id)
                    });
                }
                self.make_tab(
                    basename(&path).to_owned(),
                    TabKind::Editor {
                        path,
                        dirty: false,
                        preview: !pin,
                        override_language: None,
                    },
                )?
            }
            OpenTab::Markdown { path } => {
                validate_name(&path)?;
                let key = normalize_path(&path);
                if let Some(tab) = tabs.iter().find(|tab| {
                    matches!(&tab.kind, TabKind::Markdown { path: candidate, .. } if normalize_path(candidate) == key)
                }) {
                    let id = tab.id;
                    if activate {
                        self.focus_tab(space_index, id)?;
                    }
                    return Ok(id);
                }
                self.make_tab(
                    basename(&path).to_owned(),
                    TabKind::Markdown {
                        path,
                        override_language: None,
                    },
                )?
            }
            OpenTab::Preview { url } => {
                // Two devices can ask for the Coordinator before either sees its tab.
                let shown = |tab: &&Tab| matches!(&tab.kind, TabKind::Preview { url } if url == COORDINATOR_URL);
                if let Some(id) = (url == COORDINATOR_URL)
                    .then(|| tabs.iter().find(shown).map(|tab| tab.id))
                    .flatten()
                {
                    if activate {
                        self.focus_tab(space_index, id)?;
                    }
                    return Ok(id);
                }
                self.make_tab(title_from_url(&url), TabKind::Preview { url })?
            }
            OpenTab::GitDiff {
                path,
                repo_root,
                mode,
                original_path,
                title,
                pin,
            } => {
                validate_name(&path)?;
                validate_name(&repo_root)?;
                let title = title.unwrap_or_else(|| {
                    let sign = match mode {
                        GitDiffMode::Worktree => '-',
                        GitDiffMode::Staged => '+',
                    };
                    format!("{} ({sign})", basename(&path))
                });
                existing = preferred_match(tabs.iter().enumerate().filter(|(_, tab)| {
                    matches!(&tab.kind, TabKind::GitDiff { path: candidate, repo_root: repo, mode: kind, .. }
                        if *candidate == path && *repo == repo_root && *kind == mode)
                }));
                let preview = !pin && existing.is_none_or(|index| tabs[index].is_preview());
                if !pin && existing.is_none() {
                    replace = tabs.iter().position(|tab| {
                        matches!(tab.kind, TabKind::GitDiff { preview: true, .. }) && in_row(tab.id)
                    });
                }
                self.make_or_update_tab(
                    space_index,
                    existing,
                    title,
                    TabKind::GitDiff {
                        path,
                        repo_root,
                        mode,
                        original_path,
                        preview,
                    },
                )?
            }
            OpenTab::GitHistory { repo_root, branch } => {
                validate_name(&repo_root)?;
                let title = branch.filter(|branch| !branch.is_empty()).map_or_else(
                    || "Git History".to_owned(),
                    |branch| format!("History · {branch}"),
                );
                existing = tabs.iter().position(|tab| {
                    matches!(&tab.kind, TabKind::GitHistory { repo_root: candidate } if *candidate == repo_root)
                });
                self.make_or_update_tab(
                    space_index,
                    existing,
                    title,
                    TabKind::GitHistory { repo_root },
                )?
            }
            OpenTab::Review { repo_root } => {
                validate_name(&repo_root)?;
                existing = tabs.iter().position(|tab| {
                    matches!(&tab.kind, TabKind::Review { repo_root: candidate } if *candidate == repo_root)
                });
                self.make_or_update_tab(
                    space_index,
                    existing,
                    "Review".to_owned(),
                    TabKind::Review { repo_root },
                )?
            }
            OpenTab::GitCommitFile {
                repo_root,
                sha,
                short_sha,
                subject,
                path,
                original_path,
            } => {
                validate_name(&repo_root)?;
                validate_name(&path)?;
                validate_name(&sha)?;
                if let Some((space, index)) = self.find_tab(|kind| {
                    matches!(kind, TabKind::GitCommitFile { repo_root: repo, sha: commit, path: candidate, .. }
                        if *repo == repo_root && *commit == sha && *candidate == path)
                }) {
                    space_index = space;
                    existing = Some(index);
                }
                self.make_or_update_tab(
                    space_index,
                    existing,
                    format!("{} @ {short_sha}", basename(&path)),
                    TabKind::GitCommitFile {
                        repo_root,
                        sha,
                        short_sha,
                        subject,
                        path,
                        original_path,
                    },
                )?
            }
        };

        let id = tab.id;
        if let Some(index) = replace {
            self.replace_tab_order(self.spaces[space_index].tabs[index].id, id);
        }
        let space = &mut self.spaces[space_index];
        if let Some(index) = existing {
            space.tabs[index] = tab;
        } else if let Some(index) = replace {
            let old_id = std::mem::replace(&mut space.tabs[index], tab).id;
            space.tab_mru.retain(|entry| *entry != old_id);
            space.replace_in_group(old_id, id);
            if space.active_tab_id == Some(old_id) {
                space.remember_tab(id);
            }
        } else {
            space.tabs.push(tab);
            space.join_in_use(id, in_use);
            if space.active_tab_id.is_none() {
                space.remember_tab(id);
            }
        }
        if activate {
            self.focus_tab(space_index, id)?;
        }
        Ok(id)
    }

    fn make_tab(&mut self, title: String, kind: TabKind) -> Result<Tab, WorkspaceError> {
        Ok(Tab {
            id: self.alloc_tab_id()?,
            title,
            cold: false,
            kind,
        })
    }

    fn make_or_update_tab(
        &mut self,
        space: usize,
        existing: Option<usize>,
        title: String,
        kind: TabKind,
    ) -> Result<Tab, WorkspaceError> {
        if let Some(index) = existing {
            let tab = &self.spaces[space].tabs[index];
            Ok(Tab {
                id: tab.id,
                title,
                cold: tab.cold,
                kind,
            })
        } else {
            self.make_tab(title, kind)
        }
    }

    pub(super) fn find_tab(
        &self,
        mut matches: impl FnMut(&TabKind) -> bool,
    ) -> Option<(usize, usize)> {
        self.spaces.iter().enumerate().find_map(|(space, item)| {
            item.tabs
                .iter()
                .position(|tab| matches(&tab.kind))
                .map(|tab| (space, tab))
        })
    }

    pub(super) fn tab_mut(&mut self, tab_id: TabId) -> Result<&mut Tab, WorkspaceError> {
        let (space, tab) = self.tab_location(tab_id)?;
        Ok(&mut self.spaces[space].tabs[tab])
    }
}

fn editor_index(space: &Space, path: &str, pin: bool) -> Option<usize> {
    // A restored workspace can already contain both spellings with different edits.
    let exact = editor_match(&space.tabs, pin, |candidate| candidate == path);
    if exact.is_some() || space.meta.env != WorkspaceEnv::Local {
        return exact;
    }
    let (drive, tail) = drive_path(path)?;
    editor_match(&space.tabs, pin, |candidate| {
        drive_path(candidate).is_some_and(|(other, rest)| {
            drive == other && tail.split(['/', '\\']).eq(rest.split(['/', '\\']))
        })
    })
}

fn editor_match(tabs: &[Tab], pin: bool, accepts: impl Fn(&str) -> bool) -> Option<usize> {
    let mut matches = tabs
        .iter()
        .enumerate()
        .filter(|(_, tab)| matches!(&tab.kind, TabKind::Editor { path, .. } if accepts(path)));
    if pin {
        matches.next().map(|(index, _)| index)
    } else {
        preferred_match(matches)
    }
}

fn preferred_match<'a>(matches: impl Iterator<Item = (usize, &'a Tab)>) -> Option<usize> {
    let mut preview = None;
    for (index, tab) in matches {
        if !tab.is_preview() {
            return Some(index);
        }
        preview.get_or_insert(index);
    }
    preview
}

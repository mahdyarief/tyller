use super::*;

impl SpaceMeta {
    /// Browser sessions stream from a desktop-owned PTY. A relay webview
    /// does not run the native terminal frontend.
    pub fn terminal_window(&self) -> &str {
        let label = self.window();
        if label.starts_with("space-") {
            label
        } else {
            "main"
        }
    }

    pub fn window(&self) -> &str {
        self.view.as_deref().unwrap_or("main")
    }
}

/// Private terminals and unsaved editors cannot change windows.
fn must_stay(kind: &TabKind) -> bool {
    match kind {
        TabKind::Terminal(term) => term.private,
        TabKind::Editor { dirty: true, .. } => true,
        _ => false,
    }
}

impl Workspace {
    /// Only main has a mutable desktop selection. A focus window's label
    /// identifies its one space, and browser selection belongs to its document.
    pub fn active_for_window(&self, label: &str) -> Option<&str> {
        let id = if label == "main" {
            self.active_id()?
        } else {
            label.strip_prefix("space-")?
        };
        self.spaces
            .iter()
            .find(|s| s.meta.id == id && s.meta.terminal_window() == label)
            .map(|s| s.meta.id.as_str())
    }

    pub fn reset_window_views(&mut self) {
        for space in &mut self.spaces {
            space.meta.view = None;
            space.meta.host_window_label = None;
        }
    }

    /// Shows main's spaces in a browser page. Only for a headless host, where
    /// nobody sees main: tabs stay in their space, main keeps its selection.
    pub fn host_main_spaces(
        &mut self,
        label: &str,
        allowed: impl Fn(&str) -> bool,
    ) -> Vec<SpaceId> {
        self.host_spaces_of("main", label, allowed)
    }

    /// Shows the spaces of `from`, which nobody looks at any more, in a page.
    pub fn host_spaces_of(
        &mut self,
        from: &str,
        label: &str,
        allowed: impl Fn(&str) -> bool,
    ) -> Vec<SpaceId> {
        let mut ids = Vec::new();
        for space in &mut self.spaces {
            if space.meta.window() == from && allowed(&space.meta.id) {
                space.meta.view = Some(label.to_owned());
                space.meta.host_window_label = None;
                ids.push(space.meta.id.clone());
            }
        }
        ids
    }

    /// Gives a page's spaces back to main before it leaves. Tabs that cannot
    /// move keep the page where it is: returns how many, and moves nothing.
    pub fn leave_page(&mut self, label: &str) -> Result<Vec<SpaceId>, u32> {
        let stay = self
            .spaces
            .iter()
            .filter(|s| s.meta.window() == label)
            .flat_map(|s| &s.tabs)
            .filter(|tab| must_stay(&tab.kind))
            .count() as u32;
        if stay > 0 {
            return Err(stay);
        }
        Ok(self.reset_space_views_of(label))
    }

    pub fn apply_for_browser(
        &mut self,
        command: WorkspaceCommand,
        now: f64,
    ) -> Result<Option<TabId>, WorkspaceError> {
        let main = self.active_id.clone();
        let order = self.space_mru.clone();
        let result = self.apply(command, now);
        self.active_id = main;
        self.space_mru = order;
        result
    }

    pub fn apply_in_window(
        &mut self,
        label: &str,
        command: WorkspaceCommand,
        now: f64,
    ) -> Result<Option<TabId>, WorkspaceError> {
        use WorkspaceCommand::*;
        match &command {
            SetSpaceView { .. } => return Err(WorkspaceError::InvalidValue),
            CycleSpace { .. } if label != "main" => return Ok(None),
            CreateSpace { .. } | ReorderSpaces { .. } if label != "main" => {
                return Err(WorkspaceError::InvalidValue)
            }
            SetOrchestration { .. }
            | SwitchSpace { .. }
            | FocusTab { .. }
            | FocusTabByIndex { .. }
            | OpenTab { .. }
            | OpenWorkspace { .. }
            | JoinCard { .. } => {
                for id in self.affected_spaces(&command) {
                    if self.spaces[self.space_index(&id)?].meta.terminal_window() != label {
                        return Err(WorkspaceError::InvalidValue);
                    }
                }
            }
            _ => {}
        }
        // A window opens its tabs beside the one it shows, not the one a page used last.
        if let OpenTab { space_id, .. } = &command {
            let space = self.space_index(space_id)?;
            self.spaces[space].page_tab = None;
        }
        self.apply(command, now)
    }

    pub fn transfer_space(
        &mut self,
        id: &str,
        label: &str,
        activate: bool,
        now: f64,
    ) -> Result<(Vec<SpaceId>, u32), WorkspaceError> {
        validate_time(now)?;
        let index = self.space_index(id)?;
        let from = self.spaces[index].meta.window();
        let mut affected = vec![id.to_owned()];
        let mut stayed = 0;
        if from == "main" && label != "main" {
            let blocked: Vec<_> = self.spaces[index]
                .tabs
                .iter()
                .enumerate()
                .filter_map(|(i, tab)| must_stay(&tab.kind).then_some(i))
                .collect();
            let fallback = self
                .spaces
                .iter()
                .position(|s| s.meta.id != id && s.meta.window() == "main");
            let Some(fallback) = fallback else {
                // A browser may take main's last space, unless tabs must stay.
                if !label.starts_with("remote-") || !blocked.is_empty() {
                    return Err(WorkspaceError::LastSpace);
                }
                self.spaces[index].meta.view = Some(label.to_owned());
                self.spaces[index].meta.host_window_label = None;
                self.spaces[index].meta.updated_at = now;
                return Ok((affected, 0));
            };
            let fallback_id = self.spaces[fallback].meta.id.clone();
            affected.push(fallback_id.clone());
            if !blocked.is_empty() && self.spaces[index].meta.env != self.spaces[fallback].meta.env
            {
                return Err(WorkspaceError::InvalidValue);
            }
            stayed = blocked.len() as u32;
            let insert = self.spaces[fallback].tabs.len();
            for i in blocked.into_iter().rev() {
                self.move_tab(index, i, fallback, insert)?;
            }
            if self.active_id() == Some(id) {
                self.ensure_window_tab(fallback)?;
                self.select_space(&fallback_id)?;
            }
            self.ensure_window_tab(index)?;
        }
        let space = &mut self.spaces[index];
        if space.meta.window() != label {
            space.meta.view = (label != "main").then(|| label.to_owned());
            space.meta.host_window_label = None;
            space.meta.updated_at = now;
        }
        if label == "main" && activate {
            self.select_space(id)?;
        } else if let Some(tab) = space.active_tab_id {
            space.select_tab(tab);
        }
        self.sync_groups();
        Ok((affected, stayed))
    }

    fn ensure_window_tab(&mut self, index: usize) -> Result<(), WorkspaceError> {
        if self.spaces[index].tabs.is_empty() {
            let cwd = self.spaces[index].meta.root.clone();
            let tab = self.fresh_terminal(cwd, false, false, false, None)?;
            let id = tab.id;
            self.spaces[index].tabs.push(tab);
            self.spaces[index].select_tab(id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

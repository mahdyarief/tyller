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

/// Private terminals, AI diffs and unsaved editors cannot change windows.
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
            .find(|s| s.meta.id == id && s.meta.window() == label)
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
                    if self.spaces[self.space_index(&id)?].meta.window() != label {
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
mod tests {
    use super::super::close::{ClosePolicy, CloseTarget};
    use super::*;

    fn add(w: &mut Workspace, name: &str) -> String {
        w.apply(
            WorkspaceCommand::CreateSpace {
                name: name.into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            1.,
        )
        .unwrap();
        w.active_id().unwrap().into()
    }

    #[test]
    fn a_headless_page_hosts_every_space_and_can_delete_them_until_the_last() {
        let mut w = Workspace::new();
        let a = add(&mut w, "A");
        let b = add(&mut w, "B");
        let c = add(&mut w, "C");
        let page = "remote-d-t";
        w.transfer_space(&c, &format!("space-{c}"), true, 2.)
            .unwrap();
        assert_eq!(
            w.host_main_spaces(page, |id| id != c),
            [a.clone(), b.clone()]
        );
        assert!(w.host_main_spaces(page, |_| true).is_empty());
        let delete = |w: &mut Workspace, id: &str| {
            let policy = ClosePolicy {
                confirm_running_terminal: false,
            };
            let target = CloseTarget::Space {
                space_id: id.into(),
            };
            let plan = w.close_plan(target, policy, |_| false)?;
            w.apply_close(plan, policy, |_| false)
        };
        let active = w.active_id().unwrap().to_owned();
        let other = if active == a { b } else { a };
        delete(&mut w, &active).unwrap();
        assert_eq!(w.active_id(), Some(other.as_str()));
        // Only the focus window's space is left beside it: main keeps one.
        assert!(matches!(
            delete(&mut w, &other),
            Err(WorkspaceError::LastSpace)
        ));
        let private = OpenTab::Terminal {
            cwd: None,
            blocks: false,
            private: true,
            shell: None,
        };
        let tab = w
            .apply_for_browser(
                WorkspaceCommand::OpenTab {
                    space_id: other.clone(),
                    tab: private,
                    activate: true,
                },
                3.,
            )
            .unwrap()
            .unwrap();
        assert_eq!(w.leave_page(page), Err(1));
        assert!(w.active_for_window("main").is_none());
        let policy = ClosePolicy {
            confirm_running_terminal: false,
        };
        let plan = w
            .close_plan(CloseTarget::Tab { tab_id: tab }, policy, |_| false)
            .unwrap();
        w.apply_close(plan, policy, |_| false).unwrap();
        assert_eq!(w.leave_page(page), Ok(vec![other.clone()]));
        assert_eq!(w.active_for_window("main"), Some(other.as_str()));
        // A browser may also take main's last space by hand.
        w.transfer_space(&other, page, false, 3.).unwrap();
        assert!(w.active_for_window("main").is_none());
    }

    #[test]
    fn detached_selection_survives_main_navigation_and_returns_on_reboot() {
        let mut w = Workspace::new();
        let a = add(&mut w, "A");
        assert_eq!(
            w.transfer_space(&a, &format!("space-{a}"), true, 2.),
            Err(WorkspaceError::LastSpace)
        );
        let b = add(&mut w, "B");
        let c = add(&mut w, "C");
        let label = format!("space-{c}");
        w.transfer_space(&c, &label, true, 2.).unwrap();
        assert_eq!(w.active_id(), Some(a.as_str()));
        w.apply_in_window(
            "main",
            WorkspaceCommand::CycleSpace {
                step: Step::Previous,
            },
            3.,
        )
        .unwrap();
        assert_eq!(w.active_id(), Some(b.as_str()));
        let tab = w
            .apply_in_window(
                &label,
                WorkspaceCommand::OpenTab {
                    space_id: c.clone(),
                    tab: OpenTab::Preview { url: "url".into() },
                    activate: true,
                },
                4.,
            )
            .unwrap();
        assert_eq!(w.space_view(&c).unwrap().active_tab_id, tab);
        assert_eq!(w.active_for_window(&label), Some(c.as_str()));
        assert_eq!(w.active_for_window("main"), Some(b.as_str()));
        assert!(w
            .apply_in_window(
                "main",
                WorkspaceCommand::FocusTab {
                    tab_id: tab.unwrap()
                },
                5.
            )
            .is_err());
        assert!(w
            .apply_in_window(
                &label,
                WorkspaceCommand::SwitchSpace {
                    space_id: a.clone()
                },
                5.
            )
            .is_err());
        let mut restored =
            persistence::load_workspace(&persistence::save_workspace(&w).unwrap()).unwrap();
        restored.reset_window_views();
        assert!(restored.spaces().iter().all(|s| s.meta.window() == "main"));
        w.transfer_space(&c, "main", true, 6.).unwrap();
        assert!(w.active_for_window(&label).is_none());
        assert_eq!(w.active_id(), Some(c.as_str()));
        w.transfer_space(&c, &label, true, 7.).unwrap();
        let policy = ClosePolicy {
            confirm_running_terminal: false,
        };
        let plan = w
            .close_plan(
                CloseTarget::Space {
                    space_id: c.clone(),
                },
                policy,
                |_| false,
            )
            .unwrap();
        w.apply_close(plan, policy, |_| false).unwrap();
        assert!(w.active_for_window(&label).is_none());
        assert!(w.space_view(&c).is_none());
        assert_eq!(w.active_id(), Some(a.as_str()));
    }

    #[test]
    fn private_and_dirty_tabs_stay_and_shell_identity_survives_the_round_trip() {
        let mut w = Workspace::new();
        let a = add(&mut w, "A");
        let b = add(&mut w, "B");
        let shell = w.space_view(&b).unwrap().tabs[0].clone();
        let mut blocked = vec![];
        for tab in [
            OpenTab::Terminal {
                cwd: None,
                blocks: false,
                private: true,
                shell: None,
            },
            OpenTab::Editor {
                path: "/file".into(),
                pin: true,
            },
        ] {
            blocked.push(
                w.apply(
                    WorkspaceCommand::OpenTab {
                        space_id: b.clone(),
                        tab,
                        activate: true,
                    },
                    2.,
                )
                .unwrap()
                .unwrap(),
            );
        }
        w.apply(
            WorkspaceCommand::SetEditorDirty {
                tab_id: blocked[1],
                dirty: true,
            },
            3.,
        )
        .unwrap();
        let label = format!("space-{b}");
        assert_eq!(w.transfer_space(&b, &label, true, 4.).unwrap().1, 2);
        for id in blocked {
            assert_eq!(w.space_for_tab(id).unwrap().meta.id, a);
        }
        w.reset_space_views_of(&label);
        assert_eq!(w.space_view(&b).unwrap().tabs, &[shell]);
        assert_eq!(w.active_id(), Some(a.as_str()));
    }
    #[test]
    fn closing_a_focus_window_only_ends_private_shells_and_prompts_for_its_dirty_tabs() {
        let mut w = Workspace::new();
        let a = add(&mut w, "A");
        let b = add(&mut w, "B");
        let label = format!("space-{b}");
        w.transfer_space(&b, &label, true, 2.).unwrap();
        let shell = w.space_view(&b).unwrap().tabs[0].clone();
        let private = w
            .apply_in_window(
                &label,
                WorkspaceCommand::OpenTab {
                    space_id: b.clone(),
                    tab: OpenTab::Terminal {
                        cwd: None,
                        blocks: false,
                        private: true,
                        shell: None,
                    },
                    activate: true,
                },
                3.,
            )
            .unwrap()
            .unwrap();
        let mut dirty = vec![];
        for id in [&a, &b] {
            let tab_id = w
                .apply(
                    WorkspaceCommand::OpenTab {
                        space_id: id.clone(),
                        tab: OpenTab::Editor {
                            path: format!("/{id}"),
                            pin: true,
                        },
                        activate: true,
                    },
                    4.,
                )
                .unwrap()
                .unwrap();
            w.apply(
                WorkspaceCommand::SetEditorDirty {
                    tab_id,
                    dirty: true,
                },
                5.,
            )
            .unwrap();
            dirty.push(tab_id);
        }
        let plan = w.focus_window_plan(&b);
        assert_eq!(plan.dirty_tab_ids, vec![dirty[1]]);
        assert!(plan.busy_leaf_ids.is_empty());
        assert_eq!(plan.close_tab_ids, vec![private, dirty[1]]);
        let out = w.close_focus_window(&b, &plan).unwrap();
        assert!(out.close_window);
        assert_eq!(out.dispose_leaf_ids.len(), 1);
        w.reset_space_views_of(&label);
        assert_eq!(w.space_view(&b).unwrap().tabs, &[shell]);
        assert!(w.space_for_tab(dirty[0]).is_some());
    }
    #[test]
    fn a_browser_uses_main_for_shells_but_keeps_its_own_selection() {
        let mut w = Workspace::new();
        let a = add(&mut w, "A");
        let b = add(&mut w, "B");
        w.transfer_space(&b, "remote-device-tab", false, 3.)
            .unwrap();
        let meta = &w.spaces()[1].meta;
        assert_eq!(meta.window(), "remote-device-tab");
        assert_eq!(meta.terminal_window(), "main");
        w.apply_for_browser(
            WorkspaceCommand::OpenTab {
                space_id: b.clone(),
                tab: OpenTab::Preview {
                    url: "http://example.org".into(),
                },
                activate: true,
            },
            4.,
        )
        .unwrap();
        assert_eq!(w.active_for_window("main"), Some(a.as_str()));
        w.reset_space_views_of("remote-device-tab");
        assert_eq!(w.active_for_window("main"), Some(a.as_str()));
        assert_eq!(w.spaces()[1].meta.window(), "main");
        w.transfer_space(&b, &format!("space-{b}"), true, 5.)
            .unwrap();
        assert_eq!(w.spaces()[1].meta.terminal_window(), format!("space-{b}"));
    }
}

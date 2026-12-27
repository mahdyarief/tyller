//! What a paired browser sees of the workspace.

use super::*;

fn env_key(env: &WorkspaceEnv) -> RemoteWorkspace {
    match env {
        WorkspaceEnv::Local => RemoteWorkspace {
            key: "local".into(),
            label: "Local".into(),
        },
        WorkspaceEnv::Wsl { distro } => RemoteWorkspace {
            key: format!("wsl:{distro}"),
            label: format!("WSL: {distro}"),
        },
        WorkspaceEnv::Ssh { host } => RemoteWorkspace {
            key: format!("ssh:{host}"),
            label: format!("SSH: {host}"),
        },
    }
}

impl WorkspaceService {
    /// Sanitized space meta for remote projections: no SSH host labels,
    /// returnTo or legacy host metadata. The menu needs the current view.
    fn scoped_space_json(meta: &SpaceMeta) -> serde_json::Value {
        let mut env =
            serde_json::to_value(&meta.env).unwrap_or(serde_json::json!({"kind":"local"}));
        if meta.env.is_ssh() {
            // Omit host label; kind alone carries the remote nature.
            env = serde_json::json!({"kind":"ssh"});
        }
        let mut out = serde_json::json!({
            "id": meta.id,
            "name": meta.name,
            "root": meta.root,
            "env": env,
            "createdAt": meta.created_at,
            "updatedAt": meta.updated_at,
        });
        if let Some(view) = &meta.view {
            out["view"] = serde_json::json!(view);
        }
        if let Some(color) = meta.color {
            out["color"] = serde_json::json!(color);
        }
        out
    }

    /// Scoped `workspace` topic projection. Selection is session-local:
    /// `selected_space` wins when granted+live, else the global active
    /// space or first granted Space. Hosting only seeds an initial selection.
    pub(crate) fn remote_workspace_view(
        &self,
        scope: &AccessScope,
        devices: &super::super::web_remote::devices::DeviceStore,
        selected_space: Option<&str>,
        label: Option<&str>,
    ) -> Result<serde_json::Value, AccessError> {
        self.with_session_access(|session| {
            let stamp = session.stamp.clone();
            let allowed: Vec<&SpaceMeta> = session
                .model
                .spaces()
                .iter()
                .map(|space| &space.meta)
                .filter(|meta| scope.space_ids.contains(&meta.id))
                .collect();
            if allowed.is_empty() {
                return Err(AccessError::unassigned());
            }
            let pick = |spaces: &[&SpaceMeta]| {
                selected_space
                    .into_iter()
                    .chain(session.model.active_id())
                    .find(|id| spaces.iter().any(|m| m.id.as_str() == *id))
                    .or_else(|| spaces.first().map(|m| m.id.as_str()))
                    .map(str::to_string)
            };
            let hosted: Vec<&SpaceMeta> =
                allowed.iter().copied().filter(|m| Some(m.window()) == label).collect();
            let active_id = selected_space.filter(|id| allowed.iter().any(|m| m.id == *id))
                .map(str::to_owned).or_else(|| pick(&hosted)).or_else(|| pick(&allowed));
            let allowed_ids: std::collections::HashSet<&str> =
                allowed.iter().map(|m| m.id.as_str()).collect();
            let space_mru: Vec<String> = session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.id.to_string())
                .filter(|id| allowed_ids.contains(id.as_str()))
                .collect();
            // Order MRU: active first, then model space order.
            let mut ordered_mru = space_mru;
            if let Some(active) = &active_id {
                ordered_mru.retain(|id| id != active);
                ordered_mru.insert(0, active.clone());
            }
            Ok(serde_json::json!({
                "spaces": allowed.iter().map(|meta| {
                    let mut value = Self::scoped_space_json(meta);
                    if let Some(grant) = devices.orchestration_grant(
                        &scope.device_id, scope.grant_epoch, &meta.id,
                    ).filter(|g| g.view || g.manage) {
                        value["orchestration"] = serde_json::json!(meta.orchestration.unwrap_or_default());
                        value["orchestrationManage"] = grant.manage.into();
                    }
                    value
                }).collect::<Vec<_>>(),
                "activeId": active_id,
                "spaceMru": ordered_mru,
                "stamp": stamp,
            }))
        })
    }

    /// Scoped `space:<id>` topic projection: the tabs [`remote_visible`]
    /// lets `/app/` see, session-local focused tab when supplied.
    pub(crate) fn remote_space_view(
        &self,
        scope: &AccessScope,
        space_id: &str,
        focused_tab: Option<u32>,
    ) -> Result<serde_json::Value, AccessError> {
        self.remote_page_view(scope, space_id, focused_tab, &[])
    }

    /// [`Self::remote_space_view`] for a page that showed the tabs in `shown`, the last
    /// one first. When its tab is gone, the main tab that comes up next does so with the
    /// sub tab this page had there, not the one of the desktop.
    pub(crate) fn remote_page_view(
        &self,
        scope: &AccessScope,
        space_id: &str,
        focused_tab: Option<u32>,
        shown: &[u32],
    ) -> Result<serde_json::Value, AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("No such space."));
        }
        let result = self.with_session_access(|session| {
            let space = session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id.as_str() == space_id)
                .ok_or_else(|| AccessError::not_found("No such space."))?;
            let tabs: Vec<serde_json::Value> = space
                .tabs
                .iter()
                .filter(|tab| remote_visible(&tab.kind))
                .map(|tab| serde_json::json!(tab))
                .collect();
            let tab_ids: Vec<u32> = space
                .tabs
                .iter()
                .filter(|tab| remote_visible(&tab.kind))
                .map(|tab| tab.id)
                .collect();
            let active_tab_id = focused_tab.filter(|id| tab_ids.contains(id)).or_else(|| {
                let next = space
                    .active_tab_id
                    .filter(|id| tab_ids.contains(id))
                    .or_else(|| tab_ids.first().copied())?;
                let own = space.main_tab_members(next);
                let before = |id: &&u32| own.contains(id) && tab_ids.contains(id);
                Some(shown.iter().find(before).copied().unwrap_or(next))
            });
            let tab_mru: Vec<u32> = {
                let mut mru: Vec<u32> = space
                    .tab_mru
                    .iter()
                    .copied()
                    .filter(|id| tab_ids.contains(id))
                    .collect();
                for id in &tab_ids {
                    if !mru.contains(id) {
                        mru.push(*id);
                    }
                }
                mru
            };
            let mut view = serde_json::json!({
                "tabs": tabs,
                "activeTabId": active_tab_id,
                "tabMru": tab_mru,
            });
            let groups = space.groups(&tab_ids, active_tab_id);
            if !groups.is_empty() {
                view["tabGroups"] = serde_json::json!(groups);
            }
            Ok(view)
        });
        match result {
            Ok(value) => Ok(value),
            Err(error) => Err(error),
        }
    }

    /// Current workspace stamp for scoped base checks.
    pub(crate) fn remote_stamp(&self) -> Result<Stamp, AccessError> {
        self.with_session_access(|session| Ok(session.stamp.clone()))
    }

    /// Live metadata for one granted space (explorer confinement anchor).
    pub(crate) fn remote_space_meta(
        &self,
        space_id: &str,
    ) -> Result<Option<SpaceMeta>, AccessError> {
        self.with_session_access(|session| {
            Ok(session
                .model
                .spaces()
                .iter()
                .find(|space| space.meta.id.as_str() == space_id)
                .map(|space| space.meta.clone()))
        })
    }

    pub(crate) fn remote_inventory(&self) -> Result<Vec<SpaceMeta>, String> {
        self.with_session(|session| {
            Ok(session
                .model
                .spaces()
                .iter()
                .map(|space| space.meta.clone())
                .collect())
        })
    }

    /// Scoped monitor snapshot: real space names/colors, env, tab titles,
    /// modes, cwd and pane projections in one workspace-lock capture.
    pub(crate) fn remote_snapshot(
        &self,
        scope: &AccessScope,
    ) -> Result<(Stamp, Vec<RemoteTabEntry>, HashSet<TabId>), AccessError> {
        self.with_session(|session| {
            session
                .model
                .ensure_pane_ids()
                .map_err(|e| format!("{e:?}"))?;
            let mut entries = Vec::new();
            let mut private_tabs = HashSet::new();
            for space in session.model.spaces() {
                if !scope.space_ids.contains(&space.meta.id) {
                    continue;
                }
                let workspace = env_key(&space.meta.env);
                for tab in &space.tabs {
                    let (kind, title, mode, cwd, panes) = match &tab.kind {
                        // Private tabs show here too, as in React (owner, 2026-12-17).
                        TabKind::Terminal(terminal) => {
                            if terminal.private {
                                private_tabs.insert(tab.id);
                            }
                            let mut panes = Vec::new();
                            collect_remote_panes(
                                &terminal.tree,
                                terminal.active_leaf_id,
                                &terminal.cwd,
                                &space.meta.root,
                                &mut panes,
                            );
                            let active_cwd = panes
                                .iter()
                                .find(|(active, _, _)| *active)
                                .and_then(|(_, cwd, _)| cwd.clone())
                                .or_else(|| terminal.cwd.clone())
                                .or_else(|| space.meta.root.clone());
                            let panes = panes
                                .into_iter()
                                .map(|(active, _, pane)| RemotePane {
                                    leaf_id: pane.leaf_id,
                                    pty_id: pane.pty_id,
                                    ended: false,
                                    active,
                                })
                                .collect();
                            (
                                "terminal",
                                tab.title.clone(),
                                Some(if terminal.blocks {
                                    "blocks".to_string()
                                } else {
                                    "terminal".to_string()
                                }),
                                active_cwd,
                                panes,
                            )
                        }
                        TabKind::Editor { .. } => (
                            "editor",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::Preview { .. } => (
                            "preview",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::Markdown { .. } => (
                            "markdown",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::GitDiff { .. } => (
                            "git-diff",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::GitHistory { .. } => (
                            "git-history",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::Review { .. } => (
                            "review",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                        TabKind::GitCommitFile { .. } => (
                            "git-commit-file",
                            tab.title.clone(),
                            None,
                            space.meta.root.clone(),
                            Vec::new(),
                        ),
                    };
                    entries.push(RemoteTabEntry {
                        window: space.meta.window().into(),
                        tab: RemoteTab {
                            id: tab.id,
                            title,
                            kind: kind.into(),
                            space_id: Some(space.meta.id.clone()),
                            workspace: Some(workspace.clone()),
                            space_name: Some(space.meta.name.clone()),
                            space_color: space.meta.color,
                            cwd,
                            mode,
                            panes,
                            agent: None,
                        },
                    });
                }
            }
            entries.sort_by(|left, right| {
                left.tab
                    .space_id
                    .cmp(&right.tab.space_id)
                    .then(left.tab.id.cmp(&right.tab.id))
            });
            Ok((session.stamp.clone(), entries, private_tabs))
        })
        .map_err(|error| {
            if error == "workspace has not booted" {
                AccessError::workspace_unavailable(&error)
            } else {
                AccessError::new("workspace_unavailable", &error)
            }
        })
    }
}

fn collect_remote_panes(
    node: &tyller_state::workspace::PaneNode,
    active_leaf: u32,
    tab_cwd: &Option<String>,
    space_root: &Option<String>,
    out: &mut Vec<(bool, Option<String>, RemotePane)>,
) {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            id,
            cwd,
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let _ = pane_id;
            let has_target = host_id.is_some()
                && session_id.is_some()
                && pty_instance.is_some()
                && pty_id.is_some();
            let live_pty = if has_target { *pty_id } else { None };
            let leaf_cwd = cwd
                .clone()
                .or_else(|| tab_cwd.clone())
                .or_else(|| space_root.clone());
            let pane = RemotePane {
                leaf_id: *id,
                pty_id: live_pty,
                ended: false,
                active: *id == active_leaf,
            };
            out.push((*id == active_leaf, leaf_cwd, pane));
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                collect_remote_panes(child, active_leaf, tab_cwd, space_root, out);
            }
        }
    }
}

/// Tabs `/app/` sees: every terminal (private ones too, as in React), and
/// the editor, Markdown, preview, Git graph, AI diff and Git diff tabs it
/// may open itself (owner decisions 2026-12-17).
pub(crate) fn remote_visible(kind: &TabKind) -> bool {
    matches!(
        kind,
        TabKind::Terminal(_)
            | TabKind::Editor { .. }
            | TabKind::Markdown { .. }
            | TabKind::Preview { .. }
            | TabKind::GitHistory { .. }
            | TabKind::Review { .. }
            | TabKind::GitCommitFile { .. }
            | TabKind::GitDiff { .. }
    )
}

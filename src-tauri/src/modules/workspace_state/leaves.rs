//! The terminals of the workspace: which one it is, and its agent session.

use super::*;

/// Sole writer for a leaf's durable `session:{agent,sessionId}` identity
/// (pty_id-keyed). Returns true when the identity changed.
pub(super) fn set_leaf_session_in(
    model: &mut Workspace,
    pty_id: u32,
    value: Option<tyller_state::workspace::AgentSessionRef>,
) -> bool {
    fn walk(
        node: &mut tyller_state::workspace::PaneNode,
        pty_id: u32,
        value: &Option<tyller_state::workspace::AgentSessionRef>,
    ) -> bool {
        match node {
            tyller_state::workspace::PaneNode::Leaf {
                pty_id: pid,
                session,
                ..
            } if *pid == Some(pty_id) => {
                if session == value {
                    return true;
                }
                *session = value.clone();
                true
            }
            tyller_state::workspace::PaneNode::Leaf { .. } => false,
            tyller_state::workspace::PaneNode::Split { children, .. } => {
                children.iter_mut().any(|c| walk(c, pty_id, value))
            }
        }
    }
    model
        .spaces_mut()
        .iter_mut()
        .flat_map(|s| &mut s.tabs)
        .any(|tab| {
            if let TabKind::Terminal(term) = &mut tab.kind {
                walk(&mut term.tree, pty_id, &value)
            } else {
                false
            }
        })
}

/// Read a leaf's durable session id by pty_id (None when unwritten).
pub(super) fn leaf_ref_in(
    model: &Workspace,
    pty_id: u32,
) -> Option<tyller_state::workspace::AgentSessionRef> {
    fn walk(
        node: &tyller_state::workspace::PaneNode,
        pty_id: u32,
    ) -> Option<tyller_state::workspace::AgentSessionRef> {
        match node {
            tyller_state::workspace::PaneNode::Leaf {
                pty_id: pid,
                session,
                ..
            } => (*pid == Some(pty_id)).then(|| session.clone()).flatten(),
            tyller_state::workspace::PaneNode::Split { children, .. } => {
                children.iter().find_map(|c| walk(c, pty_id))
            }
        }
    }
    model
        .spaces()
        .iter()
        .flat_map(|s| &s.tabs)
        .find_map(|tab| match &tab.kind {
            TabKind::Terminal(term) => walk(&term.tree, pty_id),
            _ => None,
        })
}

fn leaf_session_id_in(model: &Workspace, pty_id: u32) -> Option<String> {
    fn walk(node: &tyller_state::workspace::PaneNode, pty_id: u32) -> Option<String> {
        match node {
            tyller_state::workspace::PaneNode::Leaf {
                pty_id: pid,
                session,
                ..
            } => (*pid == Some(pty_id))
                .then(|| session.as_ref().map(|s| s.session_id.clone()))
                .flatten(),
            tyller_state::workspace::PaneNode::Split { children, .. } => {
                children.iter().find_map(|c| walk(c, pty_id))
            }
        }
    }
    model
        .spaces()
        .iter()
        .flat_map(|s| &s.tabs)
        .find_map(|tab| match &tab.kind {
            TabKind::Terminal(term) => walk(&term.tree, pty_id),
            _ => None,
        })
}

pub(super) fn terminal_leaf(
    model: &Workspace,
    tab: TabId,
    leaf: u32,
) -> Option<(
    &tyller_state::workspace::TerminalTab,
    &tyller_state::workspace::SpaceMeta,
)> {
    let space = model.space_for_tab(tab)?;
    let tab = space.tabs.iter().find(|candidate| candidate.id == tab)?;
    match &tab.kind {
        TabKind::Terminal(terminal) if terminal.tree.has_leaf(leaf) => {
            Some((terminal, &space.meta))
        }
        _ => None,
    }
}

pub(crate) fn with_terminal_leaf<T>(
    app: &AppHandle,
    label: &str,
    tab: TabId,
    leaf: u32,
    environment: &crate::modules::workspace::WorkspaceEnv,
    action: impl FnOnce(bool) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<WorkspaceService>().with_session(|session| {
        let (terminal, _meta) = terminal_leaf(&session.model, tab, leaf)
            .filter(|(_, meta)| meta.terminal_window() == label && &meta.env == environment)
            .ok_or("workspace terminal is no longer available")?;
        action(terminal.private)
    })
}

impl WorkspaceService {
    pub(crate) fn with_space_window(
        &self,
        id: &str,
        label: &str,
        action: impl FnOnce(),
    ) -> Result<(), LifecycleError> {
        self.with_session(|session| {
            if !session
                .model
                .spaces()
                .iter()
                .any(|s| s.meta.id == id && s.meta.terminal_window() == label)
            {
                return Err("space belongs to another window".into());
            }
            action();
            Ok(())
        })
        .map_err(LifecycleError::forbidden)
    }

    /// Sole writer for durable leaf session identity; publishes and
    /// schedules persistence only when the identity actually changes.
    pub(crate) fn set_leaf_session(
        &self,
        app: &AppHandle,
        pty_id: u32,
        value: Option<tyller_state::workspace::AgentSessionRef>,
    ) -> bool {
        let service = self.clone();
        let mut changed_flag = false;
        let mut usage_changes = Vec::new();
        let _ = self.with_session(|session| {
            let before = view_bytes(&session.model);
            let changes = {
                let workers = app.state::<Mutex<worker_host::Workers>>();
                let workers = workers.lock().unwrap_or_else(|e| e.into_inner());
                let at = usage::change_time();
                usage::replace_leaf_session(
                    &mut session.model,
                    &session.path,
                    pty_id,
                    value,
                    &workers,
                    at,
                )
            };
            let Some(changes) = changes else {
                return Ok(());
            };
            usage_changes = changes;
            // Determine affected space for topic; publish all spaces' topics via space ids list
            changed_flag = true;
            let ids: Vec<String> = session
                .model
                .spaces()
                .iter()
                .map(|s| s.meta.id.clone())
                .collect();
            if session
                .commit_publish(&app.state::<StateStream>(), &ids, &before)
                .unwrap_or(false)
            {
                service.changed(session);
            }
            Ok(())
        });
        usage::record_changes(usage_changes);
        changed_flag
    }

    /// One pane action as one transaction: revision, topics and autosave only
    /// when it changed something.
    pub(super) fn apply_pane(
        &self,
        s: &mut Session,
        stream: &StateStream,
        tab_id: TabId,
        action: PaneAction,
    ) -> Result<Option<u32>, String> {
        if let PaneAction::SetCwd { leaf_id, cwd } = &action {
            if s.model.pane_cwd_matches(tab_id, *leaf_id, cwd) {
                return Ok(None);
            }
        }
        let space = s
            .model
            .space_for_tab(tab_id)
            .ok_or("UnknownTab")?
            .meta
            .id
            .clone();
        let before = view_bytes(&s.model);
        let result = s
            .model
            .apply_pane(tab_id, action)
            .map_err(|e| format!("{e:?}"))?;
        if s.commit_publish(stream, &[space], &before)? {
            self.changed(s);
        }
        Ok(result)
    }

    /// The folder a pane's shell reported in its output, whoever shows it.
    /// True when the pane has that folder now.
    pub(crate) fn record_pane_cwd(&self, stream: &StateStream, leaf_id: u32, cwd: &str) -> bool {
        self.with_session(|s| {
            let tab_id = s
                .model
                .spaces()
                .iter()
                .flat_map(|space| &space.tabs)
                .find(|tab| matches!(&tab.kind, TabKind::Terminal(t) if t.tree.has_leaf(leaf_id)))
                .map(|tab| tab.id)
                .ok_or("UnknownPane")?;
            self.apply_pane(
                s,
                stream,
                tab_id,
                PaneAction::SetCwd {
                    leaf_id,
                    cwd: cwd.to_owned(),
                },
            )
        })
        .inspect_err(|error| log::debug!("pane {leaf_id} folder not recorded: {error}"))
        .is_ok()
    }

    /// The folder of a pane on this computer. `None` for a pane on a server or
    /// in WSL, and for one that is gone.
    pub(crate) fn local_pane_folder(&self, leaf_id: u32) -> Option<Option<String>> {
        self.with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .filter(|space| space.meta.env.is_local())
                .flat_map(|space| &space.tabs)
                .find_map(|tab| match &tab.kind {
                    TabKind::Terminal(t) if t.tree.has_leaf(leaf_id) => {
                        Some(t.tree.leaf_cwd(leaf_id).map(str::to_owned))
                    }
                    _ => None,
                }))
        })
        .ok()
        .flatten()
    }

    pub(crate) fn current_leaf_session(&self, pty_id: u32) -> Option<String> {
        self.with_session(|s| Ok(leaf_session_id_in(&s.model, pty_id)))
            .ok()
            .flatten()
    }

    /// The stored agent-session ref for the leaf currently bound to
    /// `pty_id`, if any. Used by the one-time resume on fresh spawn.
    pub(crate) fn leaf_session_ref(
        &self,
        pty_id: u32,
    ) -> Option<tyller_state::workspace::AgentSessionRef> {
        self.with_session(|session| Ok(leaf_ref_in(&session.model, pty_id)))
            .ok()
            .flatten()
    }

    /// (root, env) of a space, for a main-owned shell spawn.
    /// The Space a desktop window shows; Settings means the active one.
    pub(crate) fn shown_in(&self, label: &str) -> Result<String, String> {
        if let Some(id) = crate::space_id_from_label(label) {
            return Ok(id.to_string());
        }
        self.with_session(|s| {
            s.model
                .active_id()
                .map(str::to_owned)
                .ok_or_else(|| "No workspace is open.".into())
        })
    }

    /// Opens and shows a tab for a desktop window that is not its Space's own
    /// (Settings).
    pub(crate) fn open_tab_in(
        &self,
        app: &AppHandle,
        space_id: &str,
        tab: OpenTab,
    ) -> Result<TabId, String> {
        self.with_session(|s| {
            let before = view_bytes(&s.model);
            let command = WorkspaceCommand::OpenTab {
                space_id: space_id.to_string(),
                tab,
                activate: true,
            };
            let id = s
                .model
                .apply(command, now())
                .map_err(|e| format!("{e:?}"))?;
            if s.commit_publish(
                &app.state::<StateStream>(),
                &[space_id.to_string()],
                &before,
            )? {
                self.changed(s);
            }
            id.ok_or_else(|| "No tab was opened.".into())
        })
    }

    pub(crate) fn space_root_env(&self, space_id: &str) -> Option<(Option<String>, WorkspaceEnv)> {
        self.with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .map(|space| (space.meta.root.clone(), space.meta.env.clone())))
        })
        .ok()
        .flatten()
    }
}

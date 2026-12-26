//! Terminals that the terminal host keeps.

use super::*;

fn is_local_host(host_id: &Option<tyller_state::workspace::HostId>) -> bool {
    host_id
        .as_ref()
        .map(|host| host.as_str() == "local")
        .unwrap_or(false)
}

fn clear_local_pane_targets_in_tree(
    node: &mut tyller_state::workspace::PaneNode,
    hosted: Option<&HostedShells>,
) {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let hosted_shell = pty_id
                .and_then(crate::modules::pty::hosted_ids::wire_id)
                .is_some()
                && pty_instance.is_some()
                && (host_id.is_none()
                    || host_id.as_ref().is_some_and(|h| {
                        crate::modules::pty::hosted_client::is_hosted(h.as_str())
                    }));
            if hosted_shell {
                let gone = hosted.is_some_and(|shells| {
                    pty_instance.as_ref().map(|p| p.as_str()) != Some(shells.instance.as_str())
                        || !pty_id.is_some_and(|id| shells.ids.contains(&id))
                });
                if gone {
                    // The host no longer holds it: reopen fresh in the saved cwd.
                    *host_id = None;
                    *session_id = None;
                    *pty_instance = None;
                    *pty_id = None;
                } else {
                    // Still held (or the host is unreachable, and a Retry
                    // joins it later). A React-era leaf saved only the
                    // instance and id: complete it into a hosted target.
                    *host_id = Some(HostId(HOSTED_HOST.to_string()));
                    if session_id.is_none() {
                        *session_id = pty_id.map(|id| SessionId(format!("host-{id}")));
                    }
                }
            } else if is_local_host(host_id) {
                *host_id = None;
                *session_id = None;
                *pty_instance = None;
                *pty_id = None;
            }
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                clear_local_pane_targets_in_tree(child, hosted);
            }
        }
    }
}

/// Local shells die with the previous process: their targets are cleared.
/// Hosted targets stay while the host (`hosted`, `None` when unreachable)
/// still holds their shell.
pub(crate) fn clear_local_pane_targets(model: &mut Workspace, hosted: Option<&HostedShells>) {
    for space in model.spaces_mut() {
        for tab in &mut space.tabs {
            if let TabKind::Terminal(terminal) = &mut tab.kind {
                clear_local_pane_targets_in_tree(&mut terminal.tree, hosted);
            }
        }
    }
}

/// A saved pane whose shell lives in the terminal host, and where it shows.
pub(crate) struct HostedLeaf {
    pub target: Target,
    pub tab_id: TabId,
    pub leaf_id: u32,
    pub blocks: bool,
    pub private: bool,
}

pub(crate) fn hosted_leaves(model: &Workspace) -> Vec<HostedLeaf> {
    let mut out = Vec::new();
    for space in model.spaces() {
        for tab in &space.tabs {
            let TabKind::Terminal(terminal) = &tab.kind else {
                continue;
            };
            let mut panes = Vec::new();
            collect_pane_projections(space.meta.id.as_str(), tab.id, &terminal.tree, &mut panes);
            out.extend(panes.into_iter().filter_map(|pane| {
                let target = pane.target?;
                crate::modules::pty::hosted_client::is_hosted(target.host_id.as_str()).then_some(
                    HostedLeaf {
                        target,
                        tab_id: tab.id,
                        leaf_id: pane.leaf_id,
                        blocks: terminal.blocks,
                        private: terminal.private,
                    },
                )
            }));
        }
    }
    out
}

impl WorkspaceService {
    pub(crate) fn protected_hosted_ids(&self) -> std::collections::HashSet<u64> {
        self.with_session(|session| {
            Ok(hosted_leaves(&session.model)
                .into_iter()
                .map(|leaf| u64::from(leaf.target.pty_id))
                .collect())
        })
        .unwrap_or_default()
    }

    /// Where a saved hosted pane shows, to join its shell.
    pub(crate) fn hosted_leaf(&self, pane: &PaneKey) -> Option<HostedLeaf> {
        self.with_session(|session| Ok(hosted_leaves(&session.model)))
            .ok()?
            .into_iter()
            .find(|leaf| &leaf.target.pane == pane)
    }
}

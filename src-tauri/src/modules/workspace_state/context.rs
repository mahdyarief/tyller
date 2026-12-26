//! Where a call from the command line comes from.

use super::*;

#[derive(Clone, serde::Serialize)]
pub(crate) struct ControlContext {
    pub(crate) window_id: String,
    pub(crate) space_id: String,
    pub(crate) tab_id: Option<TabId>,
    pub(super) pane_id: Option<u32>,
    pub(super) source: &'static str,
}

pub(super) fn resolve_control_context(
    model: &Workspace,
    caller: Option<u32>,
) -> Option<ControlContext> {
    if let Some(leaf) = caller {
        for space in model.spaces() {
            if let Some(tab) = space.tabs.iter().find(|tab| {
                matches!(&tab.kind, TabKind::Terminal(terminal) if terminal.tree.has_leaf(leaf))
            }) {
                return Some(ControlContext {
                    window_id: space.meta.terminal_window().to_owned(),
                    space_id: space.meta.id.clone(),
                    tab_id: Some(tab.id),
                    pane_id: Some(leaf),
                    source: "caller",
                });
            }
        }
    }

    let id = model.active_id()?;
    let space = model.spaces().iter().find(|space| space.meta.id == id)?;
    let tab = space
        .tabs
        .iter()
        .find(|tab| Some(tab.id) == space.active_tab_id);
    Some(ControlContext {
        window_id: space.meta.terminal_window().to_owned(),
        space_id: id.to_owned(),
        tab_id: tab.map(|tab| tab.id),
        pane_id: tab.and_then(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => Some(terminal.active_leaf_id),
            _ => None,
        }),
        source: "active",
    })
}

pub(crate) fn control_context(
    app: &AppHandle,
    caller: Option<u32>,
) -> Result<ControlContext, String> {
    app.state::<WorkspaceService>().with_session(|session| {
        resolve_control_context(&session.model, caller)
            .ok_or_else(|| "workspace has no active space".to_owned())
    })
}

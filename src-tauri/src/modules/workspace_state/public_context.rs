use super::*;

pub(crate) fn public_context(
    app: &AppHandle,
    pane: u32,
) -> Result<(ControlContext, String, u32), String> {
    app.state::<WorkspaceService>().with_session(|session| {
        let model = &session.model;
        let context = resolve_control_context(model, Some(pane))
            .filter(|c| c.source == "caller" && c.pane_id == Some(pane))
            .ok_or("no_context")?;
        let (terminal, meta) =
            terminal_leaf(model, context.tab_id.ok_or("no_context")?, pane).ok_or("no_context")?;
        if terminal.private || !meta.env.is_local() || model.is_remote_preserved(&meta.id) {
            return Err("no_context".into());
        }
        let root = meta
            .root
            .clone()
            .filter(|p| !p.is_empty())
            .ok_or("no_context")?;
        Ok((
            context,
            root,
            meta.orchestration.unwrap_or_default().activation_epoch,
        ))
    })
}

use super::*;

/// Settings receives no terminal, root, environment or editor metadata.
#[tauri::command]
pub(crate) fn orchestration_settings_snapshot(
    webview: Webview,
) -> Result<serde_json::Value, String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview.app_handle().state::<WorkspaceService>().with_session(|s| {
        let spaces = s.model.spaces().iter().map(|space| {
            serde_json::json!({
                "id": space.meta.id, "name": space.meta.name,
                "mcpRoot": if space.meta.env.is_local() && !s.model.is_remote_preserved(&space.meta.id) { space.meta.root.as_deref() } else {None},
                "orchestrationManage": true,
                "orchestration": space.meta.orchestration.unwrap_or_default(),
            })
        }).collect::<Vec<_>>();
        Ok(serde_json::json!({"spaces": spaces, "stamp": s.stamp, "activeId": s.model.active_id()}))
    })
}

pub(crate) fn settings_project(webview: &Webview, root: &str) -> Result<(), String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview
        .app_handle()
        .state::<WorkspaceService>()
        .with_session(|s| {
            if s.model.spaces().iter().any(|space| {
                space.meta.env.is_local()
                    && !s.model.is_remote_preserved(&space.meta.id)
                    && space.meta.root.as_deref() == Some(root)
            }) {
                Ok(())
            } else {
                Err("Workspace no longer available".into())
            }
        })
}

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
                "mcpAvailable": space.meta.env.is_local() && !s.model.is_remote_preserved(&space.meta.id) && space.meta.root.is_some(),
                "orchestrationManage": true,
                "orchestration": space.meta.orchestration.unwrap_or_default(),
            })
        }).collect::<Vec<_>>();
        Ok(serde_json::json!({"spaces": spaces, "stamp": s.stamp, "activeId": s.model.active_id()}))
    })
}

impl WorkspaceService {
    pub(crate) fn mcp_root(&self, space_id: &str) -> Result<String, String> {
        self.with_session(|session| {
            session
                .model
                .spaces()
                .iter()
                .find(|space| {
                    space.meta.id == space_id
                        && space.meta.env.is_local()
                        && !session.model.is_remote_preserved(space_id)
                })
                .and_then(|space| space.meta.root.clone())
                .ok_or_else(|| "Workspace no longer available".into())
        })
    }
}

pub(crate) fn settings_project(webview: &Webview, space_id: &str) -> Result<String, String> {
    if webview.label() != "settings" {
        return Err("Requires the settings window".into());
    }
    webview
        .app_handle()
        .state::<WorkspaceService>()
        .mcp_root(space_id)
}

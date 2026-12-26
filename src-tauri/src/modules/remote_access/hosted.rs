//! Detached terminals and MCP settings, for a browser with full access.

use super::*;

impl SolidAccess {
    pub(super) fn host_detached(
        &self,
        scope: &AccessScope,
    ) -> Result<serde_json::Value, AccessError> {
        browser_host_detached(&self.app, scope)
    }

    pub(super) fn host_stop_detached(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_host_stop_detached(&self.app, scope, args)
    }

    pub(super) fn host_stop_all_detached(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_host_stop_all_detached(&self.app, scope, args)
    }

    pub(super) fn host_reattach_detached(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let (space_id, id, started_ms, instance) = browser_reattach_args(&self.app, scope, args)?;
        let (tab_id, holding_space) = self
            .workspace_service()
            .reattach_detached_for_scope(
                &self.app,
                &self.app.state::<PtyState>(),
                scope,
                &space_id,
                id,
                started_ms,
                &instance,
            )
            .map_err(|error| {
                if error.contains("not granted") {
                    AccessError::denied(&error)
                } else {
                    AccessError::new("workspace_unavailable", &error)
                }
            })?;
        self.select_for_scope(scope, &holding_space, tab_id)?;
        Ok(serde_json::json!(tab_id))
    }

    pub(super) async fn mcp_config_diagnostics(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_mcp_config_diagnostics(&self.app, scope, args).await
    }

    pub(super) async fn mcp_config_read(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_mcp_config_read(&self.app, scope, args).await
    }

    pub(super) async fn mcp_config_save(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        browser_mcp_config_save(&self.app, scope, args).await
    }
}

pub(super) fn browser_host_detached<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let detached = super::super::pty::hosted_client::detached(&app.state::<PtyState>());
    serde_json::to_value(detached).map_err(|_| {
        AccessError::new(
            "workspace_unavailable",
            "could not serialize detached terminals",
        )
    })
}

pub(super) fn browser_host_stop_detached<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let id = args
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing id"))?;
    let started_ms = args
        .get("startedMs")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing startedMs"))?;
    let instance = args
        .get("instance")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing instance"))?
        .to_string();
    let protected = app.state::<WorkspaceService>().protected_hosted_ids();
    let stopped = super::super::pty::hosted_client::stop_detached(
        &app.state::<PtyState>(),
        &protected,
        id,
        started_ms,
        &instance,
    )
    .map_err(|error| AccessError::new("workspace_unavailable", &error))?;
    Ok(serde_json::json!(stopped))
}

pub(super) fn browser_host_stop_all_detached<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    browser_full_access(app, scope)?;
    let selected = args
        .get("selected")
        .cloned()
        .ok_or_else(|| AccessError::invalid_request("missing selected"))?;
    let selected: Vec<super::super::pty::hosted_client::DetachedSelection> =
        serde_json::from_value(selected)
            .map_err(|_| AccessError::invalid_request("invalid selected"))?;
    let stopped =
        super::super::pty::hosted_client::stop_all_detached(&app.state::<PtyState>(), selected)
            .map_err(|error| AccessError::new("workspace_unavailable", &error))?;
    Ok(serde_json::json!(stopped))
}

pub(super) fn browser_reattach_args<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<(String, u64, u64, String), AccessError> {
    browser_full_access(app, scope)?;
    let space_id = args
        .get("spaceId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?
        .to_string();
    if !scope.space_ids.contains(&space_id) {
        return Err(AccessError::not_found("space not granted"));
    }
    let id = args
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing id"))?;
    let started_ms = args
        .get("startedMs")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| AccessError::invalid_request("missing startedMs"))?;
    let instance = args
        .get("instance")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("missing instance"))?
        .to_string();
    Ok((space_id, id, started_ms, instance))
}

fn browser_mcp_root<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    space_id: &str,
) -> Result<String, AccessError> {
    browser_full_access(app, scope)?;
    let devices = app.state::<WebRemoteState>().devices();
    if !scope.space_ids.contains(space_id)
        || devices
            .scope_error(&scope.device_id, scope.grant_epoch, &scope.space_ids)
            .is_some()
        || !devices.inventory().iter().any(|device| {
            device.id == scope.device_id
                && device.grant_epoch == scope.grant_epoch
                && device.space_ids.contains(space_id)
        })
    {
        return Err(AccessError::denied("Space is not granted"));
    }
    app.state::<WorkspaceService>()
        .mcp_root(space_id)
        .map_err(|_| AccessError::denied("Requires a local Space"))
}

fn mcp_space_id(args: &serde_json::Value) -> Result<&str, AccessError> {
    if args.get("root").is_some() {
        return Err(AccessError::invalid_request("Use a Space ID"));
    }
    args.get("spaceId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AccessError::invalid_request("Missing Space ID"))
}

pub(super) async fn browser_mcp_config_diagnostics<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    let root = browser_mcp_root(app, scope, mcp_space_id(args)?)?;
    super::super::mcp_config::diagnostics::body(root)
        .await
        .map_err(|error| AccessError::invalid_request(&error))
}

pub(super) async fn browser_mcp_config_read<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    let root = browser_mcp_root(app, scope, mcp_space_id(args)?)?;
    super::super::mcp_config::read_body(root)
        .await
        .map_err(|error| AccessError::invalid_request(&error))
}

pub(super) async fn browser_mcp_config_save<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
    args: &serde_json::Value,
) -> Result<serde_json::Value, AccessError> {
    let id = mcp_space_id(args)?.to_owned();
    let root = browser_mcp_root(app, scope, &id)?;
    let changes = args
        .get("changes")
        .cloned()
        .ok_or_else(|| AccessError::invalid_request("Missing changes"))?;
    let data_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|_| AccessError::new("workspace_unavailable", "App data directory unavailable"))?;
    let backup = super::super::mcp_config::backup_path(&data_dir, &root);
    let app = app.clone();
    let scope = scope.clone();
    let expected = root.clone();
    super::super::mcp_config::save_body(root, backup, changes, move || {
        if browser_mcp_root(&app, &scope, &id).is_ok_and(|root| root == expected) {
            Ok(())
        } else {
            Err("Space access changed".into())
        }
    })
    .await
    .map_err(|error| AccessError::invalid_request(&error))
}

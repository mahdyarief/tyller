//! What a scope may reach: its device, its spaces and their folders.

use super::*;

pub(super) fn authorize_space_view(
    scope: &AccessScope,
    app_grant: bool,
    caller: &str,
    id: &str,
    label: &str,
) -> Result<(), AccessError> {
    if !app_grant || !scope.space_ids.contains(id) || (label != "main" && label != caller) {
        return Err(AccessError::denied("space or target window not granted"));
    }
    Ok(())
}

impl SolidAccess {
    pub(crate) fn granted_space_roots_for_token(
        &self,
        token: &str,
    ) -> Vec<(String, std::path::PathBuf)> {
        let docs = self.documents.lock().unwrap();
        let Some(doc) = docs.get(token) else {
            return Vec::new();
        };
        let device_id = doc.device_id.clone();
        let grant_epoch = doc.grant_epoch;
        drop(docs);
        let store = self.app.state::<WebRemoteState>().devices();
        let device = store
            .inventory()
            .into_iter()
            .find(|d| d.id == device_id && d.grant_epoch == grant_epoch);
        let Some(device) = device else {
            return Vec::new();
        };
        let mut roots = Vec::new();
        for sid in &device.space_ids {
            if let Ok(Some(meta)) = self.workspace_service().remote_space_meta(sid) {
                if meta.env.is_local() {
                    if let Some(root) = meta.root {
                        let registry = self
                            .app
                            .state::<super::super::workspace::WorkspaceRegistry>();
                        if let Ok(canon) = trusted_root(&registry, &root) {
                            roots.push((root, canon));
                        }
                    }
                }
            }
        }
        roots
    }

    pub(super) fn scope_error(&self, scope: &AccessScope) -> Option<AccessError> {
        let store = self.app.state::<WebRemoteState>().devices();
        if let Some(code) = store.scope_error(&scope.device_id, scope.grant_epoch, &scope.space_ids)
        {
            let message = match code {
                "unassigned" => "No spaces assigned",
                "unauthenticated" => "Pair this device first.",
                _ => "This device's grant changed.",
            };
            return Some(AccessError::new(code, message));
        }
        let live = match self.app.state::<WorkspaceService>().remote_inventory() {
            Ok(spaces) => spaces,
            Err(_) => {
                return Some(AccessError::workspace_unavailable(
                    "Workspace is unavailable.",
                ))
            }
        };
        let has_live = live.iter().any(|space| scope.space_ids.contains(&space.id));
        if !has_live {
            return Some(AccessError::unassigned());
        }
        None
    }

    pub(super) fn check_scope(&self, scope: &AccessScope) -> Result<(), AccessError> {
        match self.scope_error(scope) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Device epoch/grant only — no workspace lock. Safe to call before entering `session.lock`.
    pub(super) fn check_device(&self, scope: &AccessScope) -> Result<(), AccessError> {
        let store = self.app.state::<WebRemoteState>().devices();
        match store.scope_error(&scope.device_id, scope.grant_epoch, &scope.space_ids) {
            Some("unassigned") => Err(AccessError::unassigned()),
            Some("unauthenticated") => Err(AccessError::unauthenticated()),
            Some(_) => Err(AccessError::grant_changed()),
            None => Ok(()),
        }
    }

    /// Granted, live, LOCAL space root: (display, canonical).
    pub(super) fn granted_local_root(
        &self,
        scope: &AccessScope,
        space_id: &str,
    ) -> Result<(String, std::path::PathBuf), AccessError> {
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let meta = self
            .workspace_service()
            .remote_space_meta(space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        // Local only is deliberate: `confine` canonicalises on the local
        // disk and cannot vouch for SSH paths.
        if !meta.env.is_local() {
            return Err(AccessError::invalid_request(
                "unavailable for non-local spaces",
            ));
        }
        let root = meta
            .root
            .ok_or_else(|| AccessError::not_found("space has no folder"))?;
        let registry = self
            .app
            .state::<super::super::workspace::WorkspaceRegistry>();
        let canonical = trusted_root(&registry, &root)?;
        Ok((root, canonical))
    }
}

/// The canonical spelling of a stored space root, which must still be a
/// directory. A root is stored canonical at create time; when the alias it
/// was created from has since been retargeted, canonicalization resolves
/// elsewhere and the registry no longer covers the folder, so the caller is
/// denied instead of silently following the new target.
pub(super) fn trusted_root(
    registry: &super::super::workspace::WorkspaceRegistry,
    root: &str,
) -> Result<std::path::PathBuf, AccessError> {
    let canonical = std::fs::canonicalize(root)
        .map_err(|_| AccessError::not_found("space folder unavailable"))?;
    if !canonical.is_dir() {
        return Err(AccessError::not_found("space folder unavailable"));
    }
    // A stored root is canonical: following a retargeted symlink (or any
    // other alias) must not resolve to a different folder, even when that
    // folder is still covered by the registry (e.g. HOME).
    if crate::modules::fs::to_canon(&canonical) != root {
        return Err(AccessError::invalid_request(
            "space folder is not authorized",
        ));
    }
    if !registry.covers(
        &super::super::workspace::core_env(&WorkspaceEnv::Local),
        &crate::modules::fs::to_canon(&canonical),
    ) {
        return Err(AccessError::invalid_request(
            "space folder is not authorized",
        ));
    }
    Ok(canonical)
}

pub(crate) fn verify_local_space_root(
    root: &str,
    granted_canonical: &std::path::Path,
) -> Result<String, AccessError> {
    let verified = std::fs::canonicalize(root)
        .ok()
        .filter(|path| path.is_dir() && path.starts_with(granted_canonical))
        .ok_or_else(|| AccessError::invalid_request("folder unavailable"))?;
    Ok(crate::modules::fs::to_canon(&verified))
}

/// Decide whether a local folder path may be used as a space root.
/// `can_create` means the device holds the app grant (all spaces / may create).
/// Limited devices may only pick a folder inside one of their granted local roots.
pub(crate) fn decide_local_folder_access(
    can_create: bool,
    root: &str,
    granted_local_roots: &[std::path::PathBuf],
) -> Result<String, AccessError> {
    if can_create {
        if !std::path::Path::new(root).is_absolute()
            || std::path::Path::new(root)
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(AccessError::invalid_request("path must be absolute"));
        }
        let verified = std::fs::canonicalize(root)
            .ok()
            .filter(|path| path.is_dir())
            .ok_or_else(|| AccessError::invalid_request("folder unavailable"))?;
        return Ok(crate::modules::fs::to_canon(&verified));
    }
    let canonical = granted_local_roots
        .iter()
        .find(|canonical| scoped::confine(&canonical.to_string_lossy(), canonical, root).is_ok())
        .ok_or_else(|| AccessError::denied("path is outside this space"))?;
    verify_local_space_root(root, canonical)
}

/// An absolute path on a server without `..`. Its rules are the server's, never
/// those of the machine this app runs on.
pub(crate) fn is_plain_server_path(path: &str) -> bool {
    path.starts_with('/') && !path.split('/').any(|part| part == "..")
}

pub(crate) fn ssh_space_root_allows(
    target_host: &str,
    root: &str,
    granted: &[(String, String)],
) -> bool {
    if !is_plain_server_path(root) {
        return false;
    }
    for (granted_host, space_root) in granted {
        if granted_host != target_host {
            continue;
        }
        let trimmed = space_root.trim_end_matches('/');
        if root == space_root || root == trimmed || root.starts_with(&format!("{}/", trimmed)) {
            return true;
        }
    }
    false
}

pub(crate) fn ssh_space_roots_for_scope(
    ws: &WorkspaceService,
    scope: &AccessScope,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for space_id in &scope.space_ids {
        let Some((root, env)) = ws.space_root_env(space_id) else {
            continue;
        };
        let (Some(root), WorkspaceEnv::Ssh { host }) = (root, env) else {
            continue;
        };
        out.push((host.to_string(), root));
    }
    out
}

pub(super) fn browser_full_access<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &AccessScope,
) -> Result<(), AccessError> {
    let devices = app.state::<WebRemoteState>().devices();
    if devices.is_full(&scope.device_id, scope.grant_epoch) {
        Ok(())
    } else {
        Err(AccessError::denied("full access required"))
    }
}

/// Whether a recorded target is the one `pty_id` was opened or joined as:
/// a local shell (`sess-<id>`, instance `local-<id>`) or a shell held by the
/// terminal host (`host-<id>` on the host).
pub(super) fn target_names_pty(target: &tyller_state::workspace::Target, pty_id: u32) -> bool {
    if target.pty_id != pty_id {
        return false;
    }
    if crate::modules::pty::hosted_client::is_hosted(&target.host_id.0) {
        return target.session_id.0 == format!("host-{pty_id}");
    }
    target.session_id.0 == format!("sess-{pty_id}")
        && target.pty_instance.0.ends_with(&format!("-{pty_id}"))
}

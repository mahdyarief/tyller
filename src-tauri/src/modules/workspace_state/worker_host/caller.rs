//! Who sends a request, and what they may do.

use super::*;

pub(crate) enum Caller {
    Desktop(String),
    Browser(AccessScope),
}

impl Caller {
    /// The authority of the host, with its own session, not of a stored device.
    pub(in super::super) fn host(meta: &SpaceMeta) -> Caller {
        Caller::Desktop(format!("host:{}", meta.window()))
    }
    pub(in super::super) fn host_session(meta: &SpaceMeta) -> Result<String, String> {
        fingerprint(("host", meta.window()))
    }
    pub(super) fn context(
        &self,
        app: &AppHandle,
        meta: &SpaceMeta,
    ) -> Result<(String, Permissions), String> {
        self.rights(&|| app.state::<WebRemoteState>().devices(), meta, false)
    }
    pub(super) fn context_for(
        &self,
        app: &AppHandle,
        meta: &SpaceMeta,
        action: &Action,
    ) -> Result<(String, Permissions), String> {
        let devices = || app.state::<WebRemoteState>().devices();
        self.rights(&devices, meta, matches!(action, Action::Board))
    }
    /// The window that owns the Space, when a window asks about one of another.
    pub(super) fn elsewhere<'a>(&self, meta: &'a SpaceMeta) -> Option<&'a str> {
        match self {
            Caller::Desktop(label) if !label.starts_with("host:") && meta.window() != label => {
                Some(meta.window())
            }
            _ => None,
        }
    }
    /// `board` only reads: every window of the app may do that for every Space,
    /// without a right to change anything there.
    pub(super) fn rights(
        &self,
        devices: &dyn Fn() -> std::sync::Arc<crate::modules::web_remote::devices::DeviceStore>,
        meta: &SpaceMeta,
        board: bool,
    ) -> Result<(String, Permissions), String> {
        let mut permissions = Permissions::none();
        let session = match self {
            Caller::Desktop(label) => {
                if let Some(owner) = self.elsewhere(meta).filter(|_| board) {
                    return Ok((fingerprint(("desktop", owner))?, permissions));
                }
                let host = label.strip_prefix("host:");
                let window = host.unwrap_or(label);
                if meta.window() != window {
                    return Err("wrong workspace window".into());
                }
                permissions = permissions
                    .allow(Permission::Assign)
                    .allow(Permission::Approve)
                    .allow(Permission::Takeover)
                    .allow(Permission::Stop);
                if host.is_some() {
                    Self::host_session(meta)?
                } else {
                    fingerprint(("desktop", label))?
                }
            }
            Caller::Browser(scope) => {
                permissions = browser_rights(&devices(), scope, meta)?;
                fingerprint((
                    "browser",
                    &scope.device_id,
                    &scope.session_id,
                    &scope.document_id,
                    scope.grant_epoch,
                ))?
            }
        };
        Ok((session, permissions))
    }
}

/// An automatic start gets its own owner key so it never replaces an open
/// review of a person.
pub(super) fn ticket_owner(caller: &Caller, override_key: Option<&str>) -> String {
    match override_key {
        Some(owner) => owner.to_owned(),
        None => match caller {
            Caller::Desktop(label) => label.clone(),
            Caller::Browser(scope) => scope.device_id.clone(),
        },
    }
}

pub(in super::super) fn browser_manage(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    scope: &AccessScope,
    space_id: &str,
) -> bool {
    devices
        .orchestration_grant(&scope.device_id, scope.grant_epoch, space_id)
        .is_some_and(|g| g.manage)
}

pub(in super::super) fn browser_rights(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    scope: &AccessScope,
    meta: &SpaceMeta,
) -> Result<Permissions, String> {
    if !scope.space_ids.contains(&meta.id) {
        return Err("not granted".into());
    }
    let grant = devices
        .orchestration_grant(&scope.device_id, scope.grant_epoch, &meta.id)
        .filter(|g| g.view)
        .ok_or(
            "View permission is missing: this device cannot see the workers here. \
             Allow it in Settings on the computer running Tyller.",
        )?;
    let mut permissions = Permissions::none();
    if grant.stop {
        permissions = permissions.allow(Permission::Stop);
    }
    if grant.assign {
        permissions = permissions.allow(Permission::Assign);
    }
    if grant.approve {
        permissions = permissions.allow(Permission::Approve);
    }
    if grant.takeover {
        permissions = permissions.allow(Permission::Takeover);
    }
    Ok(permissions)
}

/// Every worker request passes here first, under the workspace lock.
pub(super) fn check_enabled(meta: &SpaceMeta, activation_epoch: u64) -> Result<(), String> {
    let pref = meta.orchestration.unwrap_or_default();
    if !pref.enabled {
        return Err("orchestration_disabled".into());
    }
    if u64::from(pref.activation_epoch) != activation_epoch {
        return Err("stale_context".into());
    }
    Ok(())
}

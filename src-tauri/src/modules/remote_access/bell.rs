//! What of the bell a device may see and act on.

use super::super::agent_state::BellScope;
use super::*;

impl SolidAccess {
    pub(super) fn bell_scope(&self, scope: &AccessScope) -> Result<BellScope, AccessError> {
        let mut scope = scope.clone();
        scope.space_ids = self
            .app
            .state::<WebRemoteState>()
            .devices()
            .granted_spaces(&scope.device_id, scope.grant_epoch)
            .ok_or_else(AccessError::grant_changed)?;
        let (_, entries, private) = self.workspace_service().remote_snapshot(&scope)?;
        self.check_device(&scope)?;
        let state = self.app.state::<WebRemoteState>();
        let devices = state.devices();
        let spaces = scope
            .space_ids
            .iter()
            .filter(|id| scoped::may_view_workers(&devices, &scope, id))
            .cloned()
            .collect();
        let panes = entries
            .into_iter()
            .filter(|entry| !private.contains(&entry.tab.id))
            .flat_map(|entry| {
                entry
                    .tab
                    .panes
                    .into_iter()
                    .map(move |pane| (entry.tab.id, pane.leaf_id))
            })
            .collect();
        Ok(BellScope { panes, spaces })
    }
}

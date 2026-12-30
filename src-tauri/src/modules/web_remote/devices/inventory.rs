//! Reading the paired devices and their rights.

use super::*;

impl DeviceStore {
    pub(crate) fn terminal_input(&self, id: &str, epoch: u64, space: &str) -> bool {
        self.devices.lock().is_ok_and(|devices| {
            devices.iter().any(|device| {
                device.id == id
                    && device.grant_epoch == epoch
                    && device.grant.input
                    && device.space_ids.contains(space)
            })
        })
    }

    pub fn list(&self) -> Vec<DeviceInfo> {
        let mut list: Vec<_> = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .map(Device::info)
            .collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        list
    }

    /// Exact scope status: `None` when current, otherwise the access error
    /// code (`unauthenticated`, `grant_changed`, `unassigned`).
    pub fn scope_error(
        &self,
        id: &str,
        epoch: u64,
        space_ids: &std::collections::BTreeSet<String>,
    ) -> Option<&'static str> {
        let devices = self.devices.lock().unwrap();
        let Some(device) = devices.iter().find(|device| device.id == id) else {
            return Some("unauthenticated");
        };
        // A session survives growth of its granted spaces (a device that
        // added a space to itself keeps its session). It dies only when the
        // epoch changes or a granted space is revoked/reduced.
        // A space that this device removed from itself (self-deleted) no
        // longer counts as a revoked grant: the deleting session stays alive
        // while access to that space disappears. Any other missing space is a
        // real revocation and kills the session.
        let revoked = space_ids
            .iter()
            .any(|s| !device.space_ids.contains(s) && !device.self_removed.contains(s));
        if device.grant_epoch != epoch || revoked {
            return Some("grant_changed");
        }
        if space_ids.is_empty() {
            return Some("unassigned");
        }
        None
    }

    /// True when `id` is still paired and its current grant epoch equals
    /// `epoch`. A grant change bumps the epoch, so older scopes die.
    pub fn device_epoch_ok(&self, id: &str, epoch: u64) -> bool {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.id == id && d.grant_epoch == epoch)
    }

    /// Owner-admin view of every paired device, sorted like [`Self::list`].
    pub fn inventory(&self) -> Vec<DeviceInventoryEntry> {
        let mut entries: Vec<_> = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|device| DeviceInventoryEntry {
                id: device.id.clone(),
                name: device.name.clone(),
                last_seen: device.last_seen,
                grant: device.grant,
                grant_epoch: device.grant_epoch,
                restricted_spaces: device.restricted_spaces,
                space_ids: device.space_ids.clone(),
                orchestration: device
                    .space_ids
                    .iter()
                    .filter_map(|space| {
                        Some((space.clone(), device.effective_orchestration(space)?))
                    })
                    .filter(|(_, grant)| *grant != OrchestrationGrant::default())
                    .collect(),
            })
            .collect();
        // Keep the same stable order as `list`: created_at is not carried on
        // the inventory row, so sort by id for deterministic output.
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        entries
    }

    /// Full-access inventory for a browser: the caller must still be paired
    /// with its current epoch and Grant::ALL. Spaces the caller does not have
    /// are left out of every row; no row ever holds a token or hash.
    pub fn browser_inventory(
        &self,
        caller_id: &str,
        caller_epoch: u64,
    ) -> Result<Vec<DeviceInventoryEntry>, String> {
        let devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let caller = full_caller(&devices, caller_id, caller_epoch)?;
        let caller_spaces = &caller.space_ids;
        let mut entries: Vec<_> = devices
            .iter()
            .map(|device| DeviceInventoryEntry {
                id: device.id.clone(),
                name: device.name.clone(),
                last_seen: device.last_seen,
                grant: device.grant,
                grant_epoch: device.grant_epoch,
                restricted_spaces: device.restricted_spaces,
                space_ids: device
                    .space_ids
                    .iter()
                    .filter(|space| caller_spaces.contains(*space))
                    .cloned()
                    .collect(),
                orchestration: device
                    .space_ids
                    .iter()
                    .filter(|space| caller_spaces.contains(*space))
                    .filter_map(|space| {
                        Some((space.clone(), device.effective_orchestration(space)?))
                    })
                    .filter(|(_, grant)| *grant != OrchestrationGrant::default())
                    .collect(),
            })
            .collect();
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(entries)
    }

    /// Whether any stored device currently holds Grant::ALL.
    pub fn has_full_access(&self) -> bool {
        self.devices
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .any(|device| device.grant == Grant::ALL)
    }

    /// Whether a device is still paired; open streams end when it is not.
    pub fn contains(&self, id: &str) -> bool {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .any(|device| device.id == id)
    }

    /// Whether a device is still paired and holds the `app` grant.
    pub fn has_app(&self, id: &str) -> bool {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .any(|device| device.id == id && device.grant.app)
    }

    /// Whether a paired device at `epoch` may type in terminals.
    pub fn can_type(&self, id: &str, epoch: u64) -> bool {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .any(|device| device.id == id && device.grant_epoch == epoch && device.grant.input)
    }

    /// Whether a paired device at `epoch` holds full access (input, tabs, app).
    pub fn is_full(&self, id: &str, epoch: u64) -> bool {
        self.devices.lock().unwrap().iter().any(|device| {
            device.id == id && device.grant_epoch == epoch && device.grant == Grant::ALL
        })
    }
}

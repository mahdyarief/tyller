//! Changing what a device may do, and revoking it.

use super::*;

/// The target may never end a change with more orchestration permission in a
/// Space than it had before plus what the caller has. An automatic
/// full-access grant above that ceiling is stored as an explicit capped
/// choice; an explicit choice above it is refused.
pub(super) fn check_orchestration_ceiling(
    caller: &Device,
    target_before: &Device,
    target_after: &mut Device,
) -> Result<(), String> {
    let spaces: Vec<String> = target_after.space_ids.iter().cloned().collect();
    for space in spaces {
        let ceiling = target_before
            .effective_orchestration(&space)
            .unwrap_or_default()
            .union(caller.effective_orchestration(&space).unwrap_or_default());
        let Some(after) = target_after.effective_orchestration(&space) else {
            continue;
        };
        if !after.exceeds(ceiling) {
            continue;
        }
        let automatic_full =
            target_after.grant == Grant::ALL && !target_after.orchestration.contains_key(&space);
        if automatic_full {
            target_after.orchestration.insert(space, ceiling);
        } else {
            return Err(format!(
                "forbidden: orchestration in space {space} would exceed the caller's grant"
            ));
        }
    }
    Ok(())
}

impl DeviceStore {
    /// Browser grant change. The caller, the target's expected epoch and the
    /// ceiling are checked under the same lock as the write, before the same
    /// grant shortcut. Automatic full-access orchestration above the ceiling
    /// is stored as an explicit capped choice instead.
    pub fn browser_update_checked(
        &self,
        caller_id: &str,
        caller_epoch: u64,
        target_id: &str,
        expected_epoch: u64,
        grant: Grant,
    ) -> Result<bool, String> {
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let caller = full_caller(&devices, caller_id, caller_epoch)?.clone();
        refuse_self(caller_id, target_id)?;
        let grant = grant.normalized();
        let Some(index) = devices.iter().position(|device| device.id == target_id) else {
            return Ok(false);
        };
        if devices[index].grant_epoch != expected_epoch {
            return Err(format!(
                "stale_epoch: expected epoch {expected_epoch}, device is at epoch {}",
                devices[index].grant_epoch
            ));
        }
        if devices[index].grant == grant {
            return Ok(true);
        }
        let target_before = devices[index].clone();
        let next_epoch = devices[index].grant_epoch.saturating_add(1).max(1);
        let mut candidate = devices.clone();
        candidate[index].grant = grant;
        candidate[index].grant_epoch = next_epoch;
        if !grant.app {
            for choice in candidate[index].orchestration.values_mut() {
                *choice = OrchestrationGrant::default();
            }
        }
        check_orchestration_ceiling(&caller, &target_before, &mut candidate[index])?;
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|version| *version += 1);
        Ok(true)
    }

    /// Browser revocation; the caller can never revoke itself.
    pub fn browser_revoke_checked(
        &self,
        caller_id: &str,
        caller_epoch: u64,
        target_id: &str,
    ) -> Result<bool, String> {
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _caller = full_caller(&devices, caller_id, caller_epoch)?;
        refuse_self(caller_id, target_id)?;
        if !devices.iter().any(|device| device.id == target_id) {
            return Ok(false);
        }
        let mut candidate = devices.clone();
        candidate.retain(|device| device.id != target_id);
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|version| *version += 1);
        Ok(true)
    }

    /// Browser orchestration write. An explicit request above the caller's
    /// ceiling (its own before plus the caller's) is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn browser_set_orchestration_grant(
        &self,
        caller_id: &str,
        caller_epoch: u64,
        target_id: &str,
        expected_epoch: u64,
        space_id: &str,
        grant: OrchestrationGrant,
    ) -> Result<(), String> {
        if target_id.trim().is_empty() || space_id.trim().is_empty() {
            return Err("invalid_params: device ID and space ID must not be blank".into());
        }
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let caller = full_caller(&devices, caller_id, caller_epoch)?.clone();
        refuse_self(caller_id, target_id)?;
        let Some(index) = devices.iter().position(|device| device.id == target_id) else {
            return Err(format!(
                "unknown_device: no paired device has id {target_id}"
            ));
        };
        if devices[index].grant_epoch != expected_epoch {
            return Err(format!(
                "stale_epoch: expected epoch {expected_epoch}, device is at epoch {}",
                devices[index].grant_epoch
            ));
        }
        if !devices[index].grant.app {
            return Err("app_required: orchestration grants need the device app grant".into());
        }
        if !devices[index].space_ids.contains(space_id) {
            return Err(format!(
                "space_not_assigned: space {space_id} is not assigned to device {target_id}"
            ));
        }
        let next_epoch = devices[index]
            .grant_epoch
            .checked_add(1)
            .ok_or_else(|| "epoch_exhausted: grant epoch overflow".to_string())?;
        let target_before = devices[index].clone();
        let mut candidate = devices.clone();
        candidate[index].grant_epoch = next_epoch;
        candidate[index]
            .orchestration
            .insert(space_id.to_string(), grant);
        check_orchestration_ceiling(&caller, &target_before, &mut candidate[index])?;
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|revision| *revision += 1);
        Ok(())
    }

    #[cfg(test)]
    pub fn update(&self, id: &str, grant: Grant) -> bool {
        match self.update_checked(id, grant, &Default::default()) {
            Ok(changed) => changed,
            Err(error) => {
                log::warn!("could not update remote device: {error}");
                false
            }
        }
    }

    /// Checked grant update: persists the candidate before publishing it and
    /// reports a write failure so callers never claim success.
    /// Action permissions never override explicit Space restrictions.
    pub fn update_checked(
        &self,
        id: &str,
        grant: Grant,
        all_spaces: &std::collections::BTreeSet<String>,
    ) -> Result<bool, String> {
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(index) = devices.iter().position(|device| device.id == id) else {
            return Ok(false);
        };
        let grant = grant.normalized();
        if devices[index].grant == grant {
            return Ok(true);
        }
        let mut candidate = devices.clone();
        let next_epoch = candidate[index].grant_epoch.saturating_add(1).max(1);
        candidate[index].grant = grant;
        candidate[index].grant_epoch = next_epoch;
        if !candidate[index].restricted_spaces {
            candidate[index].space_ids = self
                .catalog
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| all_spaces.clone());
        }
        if !grant.app {
            for choice in candidate[index].orchestration.values_mut() {
                *choice = OrchestrationGrant::default();
            }
        }
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|version| *version += 1);
        Ok(true)
    }

    /// Owner-only CAS write of one Space's orchestration permissions. Refuses
    /// devices without the app grant, stale epochs and unassigned Spaces. The
    /// epoch rotates on success so older grants and scopes stop matching.
    pub fn set_orchestration_grant(
        &self,
        id: &str,
        expected_epoch: u64,
        space_id: &str,
        grant: OrchestrationGrant,
    ) -> Result<(), String> {
        if id.trim().is_empty() || space_id.trim().is_empty() {
            return Err("invalid_params: device ID and space ID must not be blank".into());
        }
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(index) = devices.iter().position(|device| device.id == id) else {
            return Err(format!("unknown_device: no paired device has id {id}"));
        };
        if devices[index].grant_epoch != expected_epoch {
            return Err(format!(
                "stale_epoch: expected epoch {expected_epoch}, device is at epoch {}",
                devices[index].grant_epoch
            ));
        }
        if !devices[index].grant.app {
            return Err("app_required: orchestration grants need the device app grant".into());
        }
        if !devices[index].space_ids.contains(space_id) {
            return Err(format!(
                "space_not_assigned: space {space_id} is not assigned to device {id}"
            ));
        }
        let next_epoch = devices[index]
            .grant_epoch
            .checked_add(1)
            .ok_or_else(|| "epoch_exhausted: grant epoch overflow".to_string())?;
        let mut candidate = devices.clone();
        candidate[index].grant_epoch = next_epoch;
        candidate[index]
            .orchestration
            .insert(space_id.to_string(), grant);
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|revision| *revision += 1);
        Ok(())
    }

    /// Reads one Space's effective orchestration permissions only while the device is
    /// paired, the app grant is on, the epoch matches and the Space is assigned.
    pub fn orchestration_grant(
        &self,
        id: &str,
        epoch: u64,
        space_id: &str,
    ) -> Option<OrchestrationGrant> {
        self.with_orchestration_grant(id, epoch, space_id, |grant| grant)
    }

    /// Hold the grant through the one-shot decision. The callback must not
    /// reenter this store or perform I/O.
    pub(crate) fn with_orchestration_grant<T>(
        &self,
        id: &str,
        epoch: u64,
        space_id: &str,
        apply: impl FnOnce(OrchestrationGrant) -> T,
    ) -> Option<T> {
        let devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let device = devices
            .iter()
            .find(|device| device.id == id && device.grant_epoch == epoch)?;
        device.effective_orchestration(space_id).map(apply)
    }

    /// A revoked device's streams end at once: the revision changes and each
    /// stream re-checks that its device still exists.
    pub fn revoke(&self, id: &str) -> bool {
        match self.revoke_checked(id) {
            Ok(removed) => removed,
            Err(error) => {
                log::warn!("could not revoke remote device: {error}");
                false
            }
        }
    }

    pub fn revoke_checked(&self, id: &str) -> Result<bool, String> {
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !devices.iter().any(|device| device.id == id) {
            return Ok(false);
        }
        let mut candidate = devices.clone();
        candidate.retain(|device| device.id != id);
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|version| *version += 1);
        Ok(true)
    }
}

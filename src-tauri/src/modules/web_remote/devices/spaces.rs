//! The spaces assigned to a device.

use super::*;

impl DeviceStore {
    /// Browser Space assignment. New Spaces must stay inside the target's
    /// Spaces before plus the caller's, and Spaces the caller cannot see
    /// (the target's hidden Spaces) are kept rather than dropped. The returned
    /// assignment only names Spaces the caller has.
    pub fn browser_set_spaces(
        &self,
        caller_id: &str,
        caller_epoch: u64,
        target_id: &str,
        expected_epoch: u64,
        space_ids: std::collections::BTreeSet<String>,
        all_spaces: bool,
    ) -> Result<Assignment, String> {
        if target_id.trim().is_empty() {
            return Err("invalid_params: device ID must not be blank".into());
        }
        if space_ids.iter().any(|space| space.trim().is_empty()) {
            return Err("invalid_params: space ID must not be blank".into());
        }
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let caller = full_caller(&devices, caller_id, caller_epoch)?.clone();
        refuse_self(caller_id, target_id)?;
        let index = devices
            .iter()
            .position(|device| device.id == target_id)
            .ok_or_else(|| format!("unknown_device: no paired device has id {target_id}"))?;
        if devices[index].grant_epoch != expected_epoch {
            return Err(format!(
                "stale_epoch: expected epoch {expected_epoch}, device is at epoch {}",
                devices[index].grant_epoch
            ));
        }
        if all_spaces && caller.restricted_spaces {
            return Err("forbidden: only an unrestricted device can grant all Spaces".into());
        }
        let mut merged = if all_spaces {
            caller.space_ids.clone()
        } else {
            space_ids
        };
        for hidden in &devices[index].space_ids {
            if !caller.space_ids.contains(hidden) {
                merged.insert(hidden.clone());
            }
        }
        let allowed: std::collections::BTreeSet<String> = devices[index]
            .space_ids
            .union(&caller.space_ids)
            .cloned()
            .collect();
        if let Some(outside) = merged.iter().find(|space| !allowed.contains(*space)) {
            return Err(format!(
                "forbidden: space {outside} is not in the caller's or target's Spaces"
            ));
        }
        let visible = |spaces: &std::collections::BTreeSet<String>| {
            spaces
                .iter()
                .filter(|space| caller.space_ids.contains(*space))
                .cloned()
                .collect::<std::collections::BTreeSet<String>>()
        };
        if devices[index].space_ids == merged && devices[index].restricted_spaces != all_spaces {
            return Ok(Assignment {
                id: devices[index].id.clone(),
                grant_epoch: devices[index].grant_epoch,
                space_ids: visible(&devices[index].space_ids),
            });
        }
        let next_epoch = devices[index]
            .grant_epoch
            .checked_add(1)
            .ok_or_else(|| "epoch_exhausted: grant epoch overflow".to_string())?;
        let target_before = devices[index].clone();
        let mut candidate = devices.clone();
        candidate[index].restricted_spaces = !all_spaces;
        candidate[index].space_ids = merged;
        let kept_spaces = candidate[index].space_ids.clone();
        for (space, choice) in &mut candidate[index].orchestration {
            if !kept_spaces.contains(space) {
                *choice = OrchestrationGrant::default();
            }
        }
        candidate[index].grant_epoch = next_epoch;
        check_orchestration_ceiling(&caller, &target_before, &mut candidate[index])?;
        self.persist_candidate(&candidate)?;
        let assignment = Assignment {
            id: candidate[index].id.clone(),
            grant_epoch: next_epoch,
            space_ids: visible(&candidate[index].space_ids),
        };
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|revision| *revision += 1);
        Ok(assignment)
    }

    /// Owner-only checked replacement of one device's admitted spaces.
    ///
    /// The expected epoch and replacement set are validated under the device
    /// lock; the persisted candidate is written atomically before the
    /// in-memory list and revision notification change.
    pub fn assign_checked(
        &self,
        id: &str,
        expected_epoch: u64,
        ids: std::collections::BTreeSet<String>,
    ) -> Result<Assignment, String> {
        if id.trim().is_empty() {
            return Err("invalid_params: device ID must not be blank".into());
        }
        if ids.iter().any(|space| space.trim().is_empty()) {
            return Err("invalid_params: space ID must not be blank".into());
        }
        self.replace_spaces(id, Some(expected_epoch), Some(ids))
    }

    /// Add one space to a device without bumping its grant epoch, so the
    /// device's own session stays alive (self-created space). The revision
    /// is bumped so other clients see the new space.
    ///
    /// `expected_epoch` is checked under the same lock as the write, so a
    /// grant change or revocation that races with `createSpace` is rejected
    /// with `stale_epoch` instead of silently widening the device's access.
    pub fn add_space(&self, id: &str, space_id: &str, expected_epoch: u64) -> Result<(), String> {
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
        if devices[index].space_ids.contains(space_id) {
            return Ok(());
        }
        let mut candidate = devices.clone();
        candidate[index].space_ids.insert(space_id.to_string());
        candidate[index].self_removed.remove(space_id);
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|revision| *revision += 1);
        Ok(())
    }

    /// Remove one space from a device without bumping its grant epoch, so the
    /// device's own session stays alive (self-deleted space). The revision
    /// is bumped so other clients see the change.
    ///
    /// `expected_epoch` is checked under the same lock as the write, so a
    /// grant change or revocation that races with `deleteSpace` is rejected
    /// with `stale_epoch` instead of silently widening the device's access.
    pub fn remove_space(
        &self,
        id: &str,
        space_id: &str,
        expected_epoch: u64,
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
        if !devices[index].space_ids.contains(space_id) {
            return Ok(());
        }
        let mut candidate = devices.clone();
        candidate[index].space_ids.remove(space_id);
        if let Some(choice) = candidate[index].orchestration.get_mut(space_id) {
            *choice = OrchestrationGrant::default();
        }
        candidate[index].self_removed.insert(space_id.to_string());
        self.persist_candidate(&candidate)?;
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|revision| *revision += 1);
        Ok(())
    }

    /// Set the spaces a device is admitted to. Trusted desktop state
    /// only (never request data); bumps the epoch so older scopes die.
    pub fn set_space_ids(&self, id: &str, space_ids: std::collections::BTreeSet<String>) -> bool {
        match self.replace_spaces(id, None, Some(space_ids)) {
            Ok(_) => true,
            Err(error) => {
                log::warn!("could not set remote device spaces: {error}");
                false
            }
        }
    }

    pub fn assign_all(&self, id: &str, epoch: u64) -> Result<Assignment, String> {
        self.replace_spaces(id, Some(epoch), None)
    }

    fn replace_spaces(
        &self,
        id: &str,
        expected_epoch: Option<u64>,
        ids: Option<std::collections::BTreeSet<String>>,
    ) -> Result<Assignment, String> {
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let index = devices
            .iter()
            .position(|device| device.id == id)
            .ok_or_else(|| format!("unknown_device: no paired device has id {id}"))?;
        if let Some(expected) = expected_epoch {
            if devices[index].grant_epoch != expected {
                return Err(format!(
                    "stale_epoch: expected epoch {expected}, device is at epoch {}",
                    devices[index].grant_epoch
                ));
            }
        }
        let restricted = ids.is_some();
        let space_ids = ids
            .or_else(|| self.catalog.lock().unwrap().clone())
            .ok_or("workspace unavailable")?;
        if devices[index].space_ids == space_ids && devices[index].restricted_spaces == restricted {
            return Ok(Assignment {
                id: devices[index].id.clone(),
                grant_epoch: devices[index].grant_epoch,
                space_ids: devices[index].space_ids.clone(),
            });
        }
        let next_epoch = devices[index]
            .grant_epoch
            .checked_add(1)
            .ok_or_else(|| "epoch_exhausted: grant epoch overflow".to_string())?;
        let kept_spaces = space_ids.clone();
        let mut candidate = devices.clone();
        candidate[index].restricted_spaces = restricted;
        candidate[index].space_ids = space_ids;
        for (space, choice) in &mut candidate[index].orchestration {
            if !kept_spaces.contains(space) {
                *choice = OrchestrationGrant::default();
            }
        }
        candidate[index].grant_epoch = next_epoch;
        self.persist_candidate(&candidate)?;
        let assignment = Assignment {
            id: candidate[index].id.clone(),
            grant_epoch: next_epoch,
            space_ids: candidate[index].space_ids.clone(),
        };
        *devices = candidate;
        drop(devices);
        self.revision.send_modify(|revision| *revision += 1);
        Ok(assignment)
    }

    /// The spaces a device may use now, if its grant is still `epoch`.
    pub fn granted_spaces(
        &self,
        id: &str,
        epoch: u64,
    ) -> Option<std::collections::BTreeSet<String>> {
        let devices = self.devices.lock().unwrap();
        devices
            .iter()
            .find(|d| d.id == id && d.grant_epoch == epoch)
            .map(|d| d.space_ids.clone())
    }
}

//! Paired devices, their grants and the one-time pairing code.
//!
//! Deny by default: a new device can watch, nothing else. Input and tab
//! actions are granted per device by the person at the desktop. Tokens are
//! stored hashed and compared in constant time; the plain token exists only
//! in the device's own cookie.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

/// A paired device can always watch. These three are off for a stored device
/// that lacks them; a browser that pairs starts watch-only
/// user's choice), and the desktop can take them away.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize, specta::Type)]
pub struct Grant {
    pub input: bool,
    pub tabs: bool,
    #[serde(default)]
    pub app: bool,
}

impl Grant {
    pub const ALL: Grant = Grant {
        input: true,
        tabs: true,
        app: true,
    };

    /// App means full control of this computer: App on also carries Type and
    /// Tabs, so any grant with app is [`Self::ALL`].
    pub fn normalized(self) -> Self {
        if self.app {
            Self::ALL
        } else {
            self
        }
    }
}

/// Orchestration permissions for one device in one admitted Space. Without an
/// explicit desktop choice, full access gives [`Self::FULL_ACCESS`] in the
/// Spaces the device has; any lesser access gives none. A stored explicit
/// choice for a Space, including all off, still wins.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct OrchestrationGrant {
    pub view: bool,
    pub manage: bool,
    pub approve: bool,
    pub takeover: bool,
    pub assign: bool,
    pub stop: bool,
    pub cli_decisions: bool,
    pub usage_read: bool,
    pub usage_quota: bool,
}

impl OrchestrationGrant {
    /// Full access includes CLI decisions and usage read/quota in every Space
    /// the device has; an explicit choice still wins.
    const FULL_ACCESS: Self = Self {
        view: true,
        manage: true,
        approve: true,
        takeover: true,
        assign: true,
        stop: true,
        cli_decisions: true,
        usage_read: true,
        usage_quota: true,
    };

    fn union(self, other: Self) -> Self {
        Self {
            view: self.view || other.view,
            manage: self.manage || other.manage,
            approve: self.approve || other.approve,
            takeover: self.takeover || other.takeover,
            assign: self.assign || other.assign,
            stop: self.stop || other.stop,
            cli_decisions: self.cli_decisions || other.cli_decisions,
            usage_read: self.usage_read || other.usage_read,
            usage_quota: self.usage_quota || other.usage_quota,
        }
    }

    fn exceeds(self, ceiling: Self) -> bool {
        (self.view && !ceiling.view)
            || (self.manage && !ceiling.manage)
            || (self.approve && !ceiling.approve)
            || (self.takeover && !ceiling.takeover)
            || (self.assign && !ceiling.assign)
            || (self.stop && !ceiling.stop)
            || (self.cli_decisions && !ceiling.cli_decisions)
            || (self.usage_read && !ceiling.usage_read)
            || (self.usage_quota && !ceiling.usage_quota)
    }
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub grant: Grant,
    pub created_at: u64,
    pub last_seen: u64,
}

/// The result of an explicit space assignment.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    pub id: String,
    pub grant_epoch: u64,
    pub space_ids: std::collections::BTreeSet<String>,
}

/// Owner-admin inventory row: enough to match a device against `/api/me`
/// without exposing token hashes or cookies.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInventoryEntry {
    pub id: String,
    pub name: String,
    pub last_seen: u64,
    pub grant: Grant,
    pub grant_epoch: u64,
    pub space_ids: std::collections::BTreeSet<String>,
    /// Effective permissions, not the stored choices. A Space with none is absent.
    pub orchestration: std::collections::BTreeMap<String, OrchestrationGrant>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    name: String,
    token_sha256: String,
    grant: Grant,
    #[serde(default)]
    grant_epoch: u64,
    /// Spaces this device is admitted to (trusted persisted state, set by
    /// the desktop owner at pairing/grant time). Empty means the device
    /// is admitted nowhere and sees no tabs/PTYs until granted.
    #[serde(default)]
    space_ids: std::collections::BTreeSet<String>,
    /// Spaces this device removed from itself (self-deleted). Used to keep
    /// the deleting session alive while access to those spaces disappears.
    #[serde(default)]
    self_removed: std::collections::BTreeSet<String>,
    /// Explicit desktop choices keyed by Space ID: absent means never set, all
    /// false means switched off. Losing the app grant or the Space turns a
    /// choice all off, so regaining access never widens what the owner set.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    orchestration: std::collections::BTreeMap<String, OrchestrationGrant>,
    created_at: u64,
    last_seen: u64,
}

impl Device {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            grant: self.grant,
            created_at: self.created_at,
            last_seen: self.last_seen,
        }
    }

    /// The one rule for what this device may do in a Space. `None` without the
    /// app grant or the Space.
    fn effective_orchestration(&self, space_id: &str) -> Option<OrchestrationGrant> {
        if !self.grant.app || !self.space_ids.contains(space_id) {
            return None;
        }
        Some(match self.orchestration.get(space_id) {
            Some(explicit) => *explicit,
            None if self.grant == Grant::ALL => OrchestrationGrant::FULL_ACCESS,
            None => OrchestrationGrant::default(),
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    devices: Vec<Device>,
}

fn full_caller<'a>(
    devices: &'a [Device],
    caller_id: &str,
    caller_epoch: u64,
) -> Result<&'a Device, String> {
    let caller = devices
        .iter()
        .find(|device| device.id == caller_id)
        .ok_or_else(|| "unauthenticated: this device is no longer paired".to_string())?;
    if caller.grant_epoch != caller_epoch {
        return Err(format!(
            "stale_epoch: expected epoch {caller_epoch}, device is at epoch {}",
            caller.grant_epoch
        ));
    }
    if caller.grant != Grant::ALL {
        return Err("forbidden: managing devices needs full access".into());
    }
    Ok(caller)
}

fn refuse_self(caller_id: &str, target_id: &str) -> Result<(), String> {
    if caller_id == target_id {
        return Err("forbidden: a device cannot manage itself".into());
    }
    Ok(())
}

/// Full access comes with Spaces: with none the device could open nothing. A
/// choice of Spaces somebody made stays as it is.
fn fill_spaces(device: &mut Device, spaces: &std::collections::BTreeSet<String>) {
    if device.grant == Grant::ALL && device.space_ids.is_empty() {
        device.space_ids = spaces.clone();
    }
}

/// The target may never end a change with more orchestration permission in a
/// Space than it had before plus what the caller has. An automatic
/// full-access grant above that ceiling is stored as an explicit capped
/// choice; an explicit choice above it is refused.
fn check_orchestration_ceiling(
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

/// A paired device, as one request sees it.
#[derive(Clone, Debug)]
pub struct Caller {
    pub id: String,
    pub name: String,
    pub grant: Grant,
    pub grant_epoch: u64,
    /// Spaces admitted for this device (from the trusted device record).
    pub space_ids: std::collections::BTreeSet<String>,
}

/// The device list, loaded once from app data and written on every change.
pub struct DeviceStore {
    path: Option<PathBuf>,
    devices: Mutex<Vec<Device>>,
    /// Bumped on every grant change and revocation, so open streams notice.
    revision: watch::Sender<u64>,
    _keepalive: watch::Receiver<u64>,
}

impl DeviceStore {
    /// `None` keeps the list in memory only (tests).
    pub fn load(path: Option<PathBuf>) -> Self {
        let devices = path
            .as_deref()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<File>(&bytes).ok())
            .map(|file| {
                file.devices
                    .into_iter()
                    .map(|mut device| {
                        device.grant = device.grant.normalized();
                        device
                    })
                    .collect()
            })
            .unwrap_or_default();
        let (revision, keepalive) = watch::channel(0u64);
        Self {
            path,
            devices: Mutex::new(devices),
            revision,
            _keepalive: keepalive,
        }
    }

    pub fn memory() -> Self {
        Self::load(None)
    }

    /// The token in a device's cookie, if the device is still paired.
    pub fn authenticate(&self, token: &str) -> Option<Caller> {
        let hash = hash_token(token);
        let now = now();
        let mut devices = self.devices.lock().unwrap();
        let device = devices
            .iter_mut()
            .find(|device| constant_time_eq(&device.token_sha256, &hash))?;
        device.last_seen = now;
        Some(Caller {
            id: device.id.clone(),
            name: device.name.clone(),
            grant: device.grant,
            grant_epoch: device.grant_epoch,
            space_ids: device.space_ids.clone(),
        })
    }

    /// A pairing succeeded: the device gets a fresh token, which is only ever
    /// returned here so it can be set as the cookie.
    #[cfg(test)]
    pub fn add(&self, name: &str) -> (DeviceInfo, String) {
        self.add_with_grant(name, Grant::default())
    }

    /// Like [`Self::add`] with an explicit grant. Production pairing always
    /// uses [`Self::add`] (watch-only); the QA fixture hook is the only
    /// other caller, and it is loopback- and env-gated in `server.rs`.
    #[cfg(test)]
    pub fn add_with_grant(&self, name: &str, grant: Grant) -> (DeviceInfo, String) {
        self.add_with_grant_and_spaces(name, grant, std::collections::BTreeSet::new())
    }

    /// Like [`Self::add_with_grant`], born admitted to `space_ids`. The QA
    /// fixture control (`server.rs`) passes its explicit authorized list;
    /// production pairing passes the empty set and stays fail-closed
    /// until a desktop owner assigns spaces via [`Self::set_space_ids`].
    pub fn add_with_grant_and_spaces(
        &self,
        name: &str,
        grant: Grant,
        space_ids: std::collections::BTreeSet<String>,
    ) -> (DeviceInfo, String) {
        let token = random_hex(32);
        let device = Device {
            id: random_hex(8),
            name: name.trim().chars().take(64).collect(),
            token_sha256: hash_token(&token),
            grant: grant.normalized(),
            grant_epoch: 1,
            space_ids,
            self_removed: std::collections::BTreeSet::new(),
            orchestration: std::collections::BTreeMap::new(),
            created_at: now(),
            last_seen: now(),
        };
        let info = device.info();
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        devices.push(device);
        if let Err(error) = self.persist_candidate(&devices) {
            log::warn!("could not save remote devices: {error}");
        }
        (info, token)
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
                space_ids: device.space_ids.clone(),
                orchestration: device
                    .space_ids
                    .iter()
                    .filter_map(|space| Some((space.clone(), device.effective_orchestration(space)?)))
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
        fill_spaces(&mut candidate[index], &caller.space_ids);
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
        let mut merged = space_ids.clone();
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
        if devices[index].space_ids == merged {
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
            return Err(format!("unknown_device: no paired device has id {target_id}"));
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

    /// Whether any stored device currently holds Grant::ALL.
    pub fn has_full_access(&self) -> bool {
        self.devices
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .any(|device| device.grant == Grant::ALL)
    }

    /// Pairs a device under one lock: a full pairing code gets Grant::ALL and
    /// every existing Space only if no device holds Grant::ALL at that moment;
    /// otherwise the device is watch-only and assigned nowhere.
    pub fn add_first_full(
        &self,
        name: &str,
        full_code: bool,
        all_spaces: std::collections::BTreeSet<String>,
    ) -> (DeviceInfo, String) {
        let token = random_hex(32);
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let full = full_code
            && !devices
                .iter()
                .any(|device| device.grant == Grant::ALL);
        let device = Device {
            id: random_hex(8),
            name: name.trim().chars().take(64).collect(),
            token_sha256: hash_token(&token),
            grant: if full { Grant::ALL } else { Grant::default() },
            grant_epoch: 1,
            space_ids: if full {
                all_spaces
            } else {
                std::collections::BTreeSet::new()
            },
            self_removed: std::collections::BTreeSet::new(),
            orchestration: std::collections::BTreeMap::new(),
            created_at: now(),
            last_seen: now(),
        };
        let info = device.info();
        devices.push(device);
        if let Err(error) = self.persist_candidate(&devices) {
            log::warn!("could not save remote devices: {error}");
        }
        (info, token)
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
        self.replace_spaces(id, Some(expected_epoch), ids)
    }

    /// Add one space to a device without bumping its grant epoch, so the
    /// device's own session stays alive (self-created space). The revision
    /// is bumped so other clients see the new space.
    ///
    /// `expected_epoch` is checked under the same lock as the write, so a
    /// grant change or revocation that races with `createSpace` is rejected
    /// with `stale_epoch` instead of silently widening the device's access.
    pub fn add_space(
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
        match self.replace_spaces(id, None, space_ids) {
            Ok(_) => true,
            Err(error) => {
                log::warn!("could not set remote device spaces: {error}");
                false
            }
        }
    }

    fn replace_spaces(
        &self,
        id: &str,
        expected_epoch: Option<u64>,
        space_ids: std::collections::BTreeSet<String>,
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
        if devices[index].space_ids == space_ids {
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
    /// A device raised to full access that has no Space gets `all_spaces`.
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
        fill_spaces(&mut candidate[index], all_spaces);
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

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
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

    /// Whether a paired device at `epoch` holds full access (input, tabs, app).
    pub fn is_full(&self, id: &str, epoch: u64) -> bool {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .any(|device| {
                device.id == id && device.grant_epoch == epoch && device.grant == Grant::ALL
            })
    }

    /// The spaces a device may use now, if its grant is still `epoch`.
    pub fn granted_spaces(&self, id: &str, epoch: u64) -> Option<std::collections::BTreeSet<String>> {
        let devices = self.devices.lock().unwrap();
        devices
            .iter()
            .find(|d| d.id == id && d.grant_epoch == epoch)
            .map(|d| d.space_ids.clone())
    }

    pub fn name(&self, id: &str) -> Option<String> {
        let devices = self.devices.lock().unwrap();
        devices.iter().find(|d| d.id == id).map(|d| d.name.clone())
    }

    fn persist_candidate(&self, devices: &[Device]) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        let file = File {
            version: 1,
            devices: devices.to_vec(),
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!("persist_failed: create remote device directory: {error}")
            })?;
        }
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|error| format!("persist_failed: serialize remote devices: {error}"))?;
        write_private_atomic(path, &bytes)
            .map_err(|error| format!("persist_failed: write remote devices: {error}"))
    }
}

/// Commits a private temp file in the target directory before replacing the
/// live store, so a failed write never leaves a truncated device list.
fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.bytes().zip(right.bytes()) {
        difference |= a ^ b;
    }
    difference == 0
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    if getrandom::fill(&mut buffer).is_err() {
        // A machine without entropy cannot pair safely; use the time so the
        // token is at least unique, and log loudly.
        log::error!("getrandom failed for a remote token; falling back to time");
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        for (index, byte) in buffer.iter_mut().enumerate() {
            *byte = (seed >> (index % 16 * 8)) as u8 ^ index as u8;
        }
    }
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `A-Z2-9` without the characters people confuse: no I, O, 0 or 1.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const CODE_LEN: usize = 6;
pub const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);
pub const PAIRING_ATTEMPTS: u32 = 5;
/// How many pairing codes can be open at the same time.
pub const PAIRING_OPEN_CODES: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    NotStarted,
    NotReady,
    Expired,
    TooManyAttempts,
    Wrong,
}

impl PairError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotStarted => "No pairing is in progress.",
            Self::NotReady => "Tyller is still starting. Try this code again in a moment.",
            Self::Expired => "That pairing code expired. Start pairing again.",
            Self::TooManyAttempts => "Too many attempts. Start pairing again.",
            Self::Wrong => "That code is not right.",
        }
    }
}

struct Pending {
    code: String,
    expires: Instant,
    /// The seeded QA fixture code: `start()` (a fresh desktop code) must
    /// never reset the wrong-attempt counter past it or push it out.
    seeded: bool,
    /// First-device code from a headless host: grants full access if no
    /// stored device already holds it when the code is used.
    full: bool,
}

#[derive(Default)]
struct Open {
    codes: Vec<Pending>,
    /// Wrong answers since the last code was made, across every open code.
    attempts: u32,
}

/// Several one-time codes can be open at once, so more than one device can
/// pair without a restart. Wrong answers are counted across all of them, and
/// too many end every open code.
#[derive(Default)]
pub struct Pairing {
    open: Mutex<Open>,
}

impl Pairing {
    /// Makes a new code. Earlier codes keep working until they expire, are
    /// used, or are pushed out by newer ones past `PAIRING_OPEN_CODES`.
    pub fn start(&self) -> String {
        self.issue(false)
    }

    /// Makes a first-device code for a headless host; using it grants full
    /// access and every existing Space only while no device has full access.
    pub fn start_full(&self) -> String {
        self.issue(true)
    }

    fn issue(&self, full: bool) -> String {
        let code = self.new_code();
        let mut open = self.open.lock().unwrap();
        let now = Instant::now();
        open.codes.retain(|entry| entry.expires > now);
        while open.codes.len() >= PAIRING_OPEN_CODES {
            // A seeded QA code is never the one pushed out by newer codes.
            match open.codes.iter().position(|entry| !entry.seeded) {
                Some(pos) => { open.codes.remove(pos); }
                None => break,
            }
        }
        open.codes.push(Pending {
            code: code.clone(),
            expires: now + PAIRING_TTL,
            seeded: false,
            full,
        });
        open.attempts = 0;
        code
    }

    /// Seeds one known code (QA fixture only). The code must be exactly
    /// `CODE_LEN` characters from `CODE_ALPHABET` after normalization;
    /// anything else is refused so a mistyped fixture cannot silently
    /// widen the surface. Seeded codes expire and are consumed exactly
    /// like codes from [`Self::start`].
    pub fn seed(&self, code: &str) -> bool {
        // Deliberately stricter than consume: the fixture must name exactly
        // one 6-char alphabet code, never a longer string silently cut down.
        let filtered: String = code
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if filtered.len() != CODE_LEN
            || !filtered.bytes().all(|byte| CODE_ALPHABET.contains(&byte))
        {
            return false;
        }
        let normalized = filtered;
        let mut open = self.open.lock().unwrap();
        let now = Instant::now();
        open.codes.retain(|entry| entry.expires > now);
        if open.codes.iter().any(|entry| entry.code == normalized) {
            return true;
        }
        while open.codes.len() >= PAIRING_OPEN_CODES {
            match open.codes.iter().position(|entry| !entry.seeded) {
                Some(pos) => { open.codes.remove(pos); }
                None => break,
            }
        }
        open.codes.push(Pending {
            code: normalized,
            expires: now + PAIRING_TTL,
            seeded: true,
            full: false,
        });
        true
    }

    /// Answers a code once, and only while it is fresh and the wrong-attempt
    /// limit has not been reached. Returns whether the code was a full one.
    /// A full code stays open until the host has at least one Space.
    pub fn consume(&self, code: &str, has_spaces: bool) -> Result<bool, PairError> {
        let mut open = self.open.lock().unwrap();
        let now = Instant::now();
        let before = open.codes.len();
        open.codes.retain(|entry| entry.expires > now);
        if open.codes.is_empty() {
            return Err(if before > 0 {
                PairError::Expired
            } else {
                PairError::NotStarted
            });
        }
        if open.attempts >= PAIRING_ATTEMPTS {
            open.codes.clear();
            return Err(PairError::TooManyAttempts);
        }
        let entered = normalize_code(code);
        // Compare against every code so the time taken does not say which matched.
        let mut matched = None;
        for (index, entry) in open.codes.iter().enumerate() {
            if constant_time_eq(&entry.code, &entered) && matched.is_none() {
                matched = Some(index);
            }
        }
        match matched {
            Some(index) => {
                let full = open.codes[index].full;
                if full && !has_spaces {
                    return Err(PairError::NotReady);
                }
                open.codes.remove(index);
                Ok(full)
            }
            None => {
                open.attempts += 1;
                Err(PairError::Wrong)
            }
        }
    }

    #[cfg(test)]
    fn expire(&self) {
        let past = Instant::now() - Duration::from_secs(1);
        for entry in self.open.lock().unwrap().codes.iter_mut() {
            entry.expires = past;
        }
    }

    fn new_code(&self) -> String {
        let mut bytes = [0u8; CODE_LEN];
        if getrandom::fill(&mut bytes).is_err() {
            log::error!("getrandom failed for a pairing code; falling back to time");
            let seed = now();
            for (index, byte) in bytes.iter_mut().enumerate() {
                *byte = (seed >> (index * 8)) as u8;
            }
        }
        bytes
            .iter()
            .map(|byte| CODE_ALPHABET[*byte as usize % CODE_ALPHABET.len()] as char)
            .collect()
    }
}

/// People type codes in either case, sometimes with spaces or dashes.
pub(crate) fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(CODE_LEN)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> DeviceStore {
        DeviceStore::memory()
    }

    #[test]
    fn a_new_device_can_only_watch_until_granted() {
        let store = store();
        let (info, token) = store.add("phone");
        assert_eq!(info.grant, Grant::default());
        let caller = store.authenticate(&token).expect("paired");
        assert_eq!(caller.name, "phone");
        assert!(!caller.grant.input);
        assert!(!caller.grant.tabs);
        assert!(!caller.grant.app);
        assert!(store.authenticate("not-the-token").is_none());

        assert!(store.update(
            &info.id,
            Grant {
                input: true,
                tabs: false,
                app: false,
            }
        ));
        assert!(store.authenticate(&token).unwrap().grant.input);
        assert!(!store.authenticate(&token).unwrap().grant.tabs);
        assert!(!store.authenticate(&token).unwrap().grant.app);
    }

    #[test]
    fn app_grant_defaults_false_and_loads_from_old_device_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let old_json = r#"{
            "version": 1,
            "devices": [{
                "id": "dev1",
                "name": "old-phone",
                "tokenSha256": "deadbeef",
                "grant": { "input": true, "tabs": true },
                "createdAt": 1,
                "lastSeen": 2
            }]
        }"#;
        fs::write(&path, old_json).unwrap();
        let store = DeviceStore::load(Some(path));
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert!(list[0].grant.input);
        assert!(list[0].grant.tabs);
        assert!(!list[0].grant.app);
        assert!(!store.has_app("dev1"));

        let revisions = store.subscribe();
        assert!(store.update(
            "dev1",
            Grant {
                input: true,
                tabs: true,
                app: true,
            }
        ));
        assert!(store.has_app("dev1"));
        assert!(revisions.has_changed().unwrap());
    }

    #[test]
    fn revoking_a_device_invalidates_its_token_and_opens_a_revision() {
        let store = store();
        let (info, token) = store.add("phone");
        let revisions = store.subscribe();
        assert!(store.authenticate(&token).is_some());
        assert!(store.revoke(&info.id));
        assert!(store.authenticate(&token).is_none());
        assert!(store.list().is_empty());
        assert!(revisions.has_changed().unwrap());
        assert!(!store.revoke(&info.id), "revoking twice is a no-op");
    }

    #[test]
    fn the_saved_list_reloads_with_hashed_tokens_only() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (info, token) = store.add("laptop");
        let reloaded = DeviceStore::load(Some(path.clone()));
        assert_eq!(reloaded.list().len(), 1);
        assert!(reloaded.authenticate(&token).is_some());
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains(&token), "the plain token is never stored");
        assert!(saved.contains(&info.id));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_pairing_code_works_once_and_expires() {
        let pairing = Pairing::default();
        let code = pairing.start();
        assert_eq!(code.len(), CODE_LEN);
        assert!(code.chars().all(|c| CODE_ALPHABET.contains(&(c as u8))));
        assert_eq!(pairing.consume(&code.to_ascii_lowercase(), true), Ok(false));
        assert_eq!(pairing.consume(&code, true), Err(PairError::NotStarted));

        let code = pairing.start();
        pairing.expire();
        assert_eq!(pairing.consume(&code, true), Err(PairError::Expired));
        assert_eq!(pairing.consume(&code, true), Err(PairError::NotStarted));
    }

    #[test]
    fn five_wrong_attempts_end_the_pairing() {
        let pairing = Pairing::default();
        let code = pairing.start();
        for _ in 0..PAIRING_ATTEMPTS {
            assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
        }
        assert_eq!(pairing.consume(&code, true), Err(PairError::TooManyAttempts));
        assert_eq!(pairing.consume(&code, true), Err(PairError::NotStarted));
    }

    #[test]
    fn wrong_attempts_count_across_all_codes_and_end_them_all() {
        let pairing = Pairing::default();
        let first = pairing.start();
        let second = pairing.start();
        for _ in 0..PAIRING_ATTEMPTS {
            assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
        }
        assert_eq!(pairing.consume(&first, true), Err(PairError::TooManyAttempts));
        assert_eq!(pairing.consume(&second, true), Err(PairError::NotStarted));
    }

    #[test]
    fn a_new_code_leaves_the_earlier_ones_working_so_several_devices_can_pair() {
        let pairing = Pairing::default();
        let laptop = pairing.start();
        let phone = pairing.start();
        assert_ne!(laptop, phone);
        assert_eq!(pairing.consume(&laptop, true), Ok(false));
        assert_eq!(pairing.consume(&phone, true), Ok(false));
        assert_eq!(pairing.consume(&phone, true), Err(PairError::NotStarted));
    }

    #[test]
    fn only_the_newest_codes_stay_open() {
        let pairing = Pairing::default();
        let oldest = pairing.start();
        let newer: Vec<String> = (0..PAIRING_OPEN_CODES).map(|_| pairing.start()).collect();
        assert_eq!(pairing.consume(&oldest, true), Err(PairError::Wrong));
        for code in &newer {
            assert_eq!(pairing.consume(code, true), Ok(false));
        }
    }

    #[test]
    fn a_new_code_resets_the_wrong_attempts() {
        let pairing = Pairing::default();
        pairing.start();
        for _ in 0..PAIRING_ATTEMPTS - 1 {
            assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
        }
        let code = pairing.start();
        assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
        assert_eq!(pairing.consume(&code, true), Ok(false));
    }

    #[test]
    fn typed_codes_ignore_case_spaces_and_dashes() {
        let pairing = Pairing::default();
        let code = pairing.start();
        let typed = format!("{} - {}", &code[..3], &code[3..]).to_ascii_lowercase();
        assert_eq!(pairing.consume(&typed, true), Ok(false));
    }

    #[test]
    fn a_seeded_mixed_alphanumeric_code_pairs_once() {
        let pairing = Pairing::default();
        assert!(pairing.seed("ab39xk"));
        assert_eq!(pairing.consume("AB39XK", true), Ok(false));
        assert_eq!(pairing.consume("AB39XK", true), Err(PairError::NotStarted));
    }

    #[test]
    fn a_seeded_code_survives_new_desktop_codes() {
        let pairing = Pairing::default();
        assert!(pairing.seed("AB39XK"));
        for _ in 0..PAIRING_OPEN_CODES + 2 {
            pairing.start();
        }
        assert_eq!(pairing.consume("ab39xk", true), Ok(false));
    }

    #[test]
    fn seeding_refuses_codes_outside_the_server_alphabet() {
        let pairing = Pairing::default();
        assert!(!pairing.seed("AB39X")); // too short
        assert!(!pairing.seed("AB39XK7")); // 7 chars: refused, never silently truncated
        assert!(!pairing.seed("AIO012")); // I/O/0/1 never issued; normalize drops them
        assert_eq!(pairing.consume("AB39XK", true), Err(PairError::NotStarted));
    }

    #[test]
    fn a_full_code_stays_open_while_the_host_has_no_space() {
        let pairing = Pairing::default();
        let full = pairing.start_full();
        for _ in 0..PAIRING_ATTEMPTS {
            assert_eq!(pairing.consume(&full, false), Err(PairError::NotReady));
        }
        assert_eq!(pairing.consume(&full, true), Ok(true));
        assert_eq!(pairing.consume(&full, true), Err(PairError::NotStarted));

        let desktop = pairing.start();
        assert_eq!(pairing.consume(&desktop, false), Ok(false));
    }

    #[test]
    fn add_with_grant_persists_the_fixture_grant() {
        let store = store();
        let (info, token) = store.add_with_grant("qa-device", Grant::ALL);
        assert_eq!(info.grant, Grant::ALL);
        let caller = store.authenticate(&token).expect("paired");
        assert!(caller.grant.input && caller.grant.tabs && caller.grant.app);
        // Unassigned devices stay admitted nowhere (fail-closed scope).
        assert!(caller.space_ids.is_empty());
    }

    #[test]
    fn fixture_spaces_are_born_on_the_device_and_persist() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let spaces: std::collections::BTreeSet<String> =
            ["qa-fixture-space".to_string()].into_iter().collect();
        let (_info, token) = store.add_with_grant_and_spaces("qa-device", Grant::ALL, spaces.clone());
        let caller = store.authenticate(&token).expect("paired");
        assert_eq!(caller.space_ids, spaces);
        let reloaded = DeviceStore::load(Some(path));
        assert_eq!(reloaded.authenticate(&token).expect("paired").space_ids, spaces);
    }

    #[test]
    fn assign_checked_validates_epoch_is_idempotent_and_persists() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (info, token) = store.add("phone");
        let initial = store.authenticate(&token).unwrap();
        assert_eq!(initial.grant_epoch, 1);
        assert!(initial.space_ids.is_empty());

        let spaces: std::collections::BTreeSet<String> =
            ["default".to_string(), "work".to_string()].into_iter().collect();
        let stale = store
            .assign_checked(&info.id, 0, spaces.clone())
            .expect_err("stale epoch must fail");
        assert!(stale.starts_with("stale_epoch:"));
        assert_eq!(store.authenticate(&token).unwrap().grant_epoch, 1);

        let assignment = store
            .assign_checked(&info.id, 1, spaces.clone())
            .expect("assign spaces");
        assert_eq!(assignment.id, info.id);
        assert_eq!(assignment.grant_epoch, 2);
        assert_eq!(assignment.space_ids, spaces);
        let revisions = store.subscribe();
        let again = store
            .assign_checked(&info.id, 2, spaces.clone())
            .expect("identical set is idempotent");
        assert_eq!(again.grant_epoch, 2);
        assert_eq!(again.space_ids, spaces);
        assert!(!revisions.has_changed().unwrap());

        let reloaded = DeviceStore::load(Some(path));
        let caller = reloaded.authenticate(&token).expect("persisted");
        assert_eq!(caller.grant_epoch, 2);
        assert_eq!(caller.space_ids, spaces);

        let cleared = reloaded
            .assign_checked(&info.id, 2, std::collections::BTreeSet::new())
            .expect("clear spaces");
        assert_eq!(cleared.grant_epoch, 3);
        assert!(cleared.space_ids.is_empty());

        assert!(reloaded
            .assign_checked("missing", 1, spaces.clone())
            .expect_err("unknown device")
            .starts_with("unknown_device:"));
        let blank: std::collections::BTreeSet<String> =
            [" ".to_string()].into_iter().collect();
        assert!(reloaded
            .assign_checked(&info.id, 3, blank)
            .expect_err("blank space")
            .starts_with("invalid_params:"));
        assert!(reloaded
            .assign_checked(&info.id, 3, ["".to_string()].into_iter().collect())
            .is_err());
    }

    #[test]
    fn assign_checked_persist_failure_leaves_state_and_epoch_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("blocker");
        fs::write(&blocker, b"not a directory").unwrap();
        let path = blocker.join("remote-devices.json");
        let store = DeviceStore::load(Some(path));
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        let revisions = store.subscribe();
        let spaces: std::collections::BTreeSet<String> =
            ["default".to_string()].into_iter().collect();
        let error = store
            .assign_checked(&info.id, before.grant_epoch, spaces.clone())
            .expect_err("write must fail");
        assert!(error.starts_with("persist_failed:"), "{error}");
        let after = store.authenticate(&token).unwrap();
        assert_eq!(after.grant_epoch, before.grant_epoch);
        assert!(after.space_ids.is_empty());
        assert!(!revisions.has_changed().unwrap());
    }

    #[test]
    fn set_space_ids_admits_then_denies_and_bumps_epoch() {
        let store = store();
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        assert!(before.space_ids.is_empty());
        assert!(!store.device_epoch_ok(&info.id, before.grant_epoch + 99));
        let spaces: std::collections::BTreeSet<String> =
            ["space-a".to_string()].into_iter().collect();
        assert!(store.set_space_ids(&info.id, spaces.clone()));
        // Same token now authenticates into the admitted scope; the old
        // epoch no longer matches, so scopes minted before assignment die.
        let after = store.authenticate(&token).unwrap();
        assert_eq!(after.space_ids, spaces);
        assert!(!store.device_epoch_ok(&info.id, before.grant_epoch));
        assert!(store.device_epoch_ok(&info.id, after.grant_epoch));
        // Clearing assignment returns the device to fail-closed denial.
        assert!(store.set_space_ids(&info.id, std::collections::BTreeSet::new()));
        assert!(store.authenticate(&token).unwrap().space_ids.is_empty());
        assert!(!store.set_space_ids("missing", spaces));
    }

    #[test]
    fn a_pairing_race_does_not_resurrect_a_revoked_device_after_reload() {
        let directory = tempfile::tempdir().unwrap();
        let huge: std::collections::BTreeSet<String> = (0..4000)
            .map(|index| format!("space-{index:05}-{}", "x".repeat(48)))
            .collect();
        let delays = [
            Duration::from_micros(0),
            Duration::from_micros(20),
            Duration::from_micros(50),
            Duration::from_micros(100),
            Duration::from_micros(200),
            Duration::from_micros(500),
            Duration::from_millis(1),
            Duration::from_millis(2),
        ];
        for full in [false, true] {
            for delay in delays {
                let path = directory.path().join(format!(
                    "remote-devices-{full}-{}.json",
                    delay.as_nanos()
                ));
                let store = std::sync::Arc::new(DeviceStore::load(Some(path.clone())));
                let (victim, victim_token) =
                    store.add_with_grant_and_spaces("victim", Grant::ALL, huge.clone());
                let pair_store = store.clone();
                let pair = std::thread::spawn(move || {
                    if full {
                        pair_store.add_first_full(
                            "paired",
                            true,
                            std::collections::BTreeSet::new(),
                        )
                    } else {
                        pair_store.add_with_grant_and_spaces(
                            "paired",
                            Grant::ALL,
                            std::collections::BTreeSet::new(),
                        )
                    }
                });
                std::thread::sleep(delay);
                assert!(store.revoke(&victim.id));
                let _ = pair.join().unwrap();
                let reloaded = DeviceStore::load(Some(path));
                assert!(
                    reloaded.authenticate(&victim_token).is_none(),
                    "revoked device returned after reload (full={full}, delay={delay:?})"
                );
            }
        }
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[test]
    fn set_spaces_cas_stale_epoch_rejected() {
        let store = DeviceStore::memory();
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        let mut spaces = std::collections::BTreeSet::new();
        spaces.insert("sp-a".to_string());
        store
            .assign_checked(&info.id, before.grant_epoch, spaces.clone())
            .unwrap();
        let err = store
            .assign_checked(&info.id, before.grant_epoch, spaces)
            .unwrap_err();
        assert!(err.starts_with("stale_epoch:"), "{err}");
    }

    #[test]
    fn set_spaces_bumps_epoch_and_old_scope_dies() {
        let store = DeviceStore::memory();
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        let mut spaces = std::collections::BTreeSet::new();
        spaces.insert("sp-a".to_string());
        let assigned = store
            .assign_checked(&info.id, before.grant_epoch, spaces.clone())
            .unwrap();
        assert_eq!(assigned.grant_epoch, before.grant_epoch + 1);
        assert_eq!(assigned.space_ids, spaces);
        assert_eq!(
            store.scope_error(&info.id, before.grant_epoch, &before.space_ids),
            Some("grant_changed")
        );
        assert_eq!(
            store.scope_error(&info.id, assigned.grant_epoch, &assigned.space_ids),
            None
        );
    }

    #[test]
    fn add_space_keeps_epoch_and_scope_alive() {
        let store = DeviceStore::memory();
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        // grant an initial space so the session is assigned
        let mut initial = std::collections::BTreeSet::new();
        initial.insert("sp-0".to_string());
        store
            .assign_checked(&info.id, before.grant_epoch, initial.clone())
            .unwrap();
        let before = store.authenticate(&token).unwrap();
        store
            .add_space(&info.id, "sp-new", before.grant_epoch)
            .expect("add space");
        let after = store.authenticate(&token).unwrap();
        assert_eq!(after.grant_epoch, before.grant_epoch);
        assert!(after.space_ids.contains("sp-new"));
        // scope minted before the add still survives (subset).
        assert_eq!(
            store.scope_error(&info.id, before.grant_epoch, &initial),
            None
        );
    }

    #[test]
    fn add_space_stale_epoch_rejected_and_list_unchanged() {
        let store = DeviceStore::memory();
        let (info, _token) = store.add("phone");
        let err = store
            .add_space(&info.id, "sp-new", 0)
            .expect_err("stale epoch");
        assert!(err.starts_with("stale_epoch:"), "{err}");
        let device = store.inventory().into_iter().next().unwrap();
        assert!(!device.space_ids.contains("sp-new"));
    }

    #[test]
    fn add_space_unknown_device_rejected() {
        let store = DeviceStore::memory();
        let err = store
            .add_space("missing", "sp-new", 1)
            .expect_err("unknown device");
        assert!(err.starts_with("unknown_device:"), "{err}");
    }

    #[test]
    fn remove_space_keeps_epoch_and_access_to_space_gone() {
        let store = DeviceStore::memory();
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        let mut initial = std::collections::BTreeSet::new();
        initial.insert("sp-0".to_string());
        initial.insert("sp-1".to_string());
        store
            .assign_checked(&info.id, before.grant_epoch, initial.clone())
            .unwrap();
        let before = store.authenticate(&token).unwrap();
        store
            .remove_space(&info.id, "sp-1", before.grant_epoch)
            .expect("remove space");
        let after = store.authenticate(&token).unwrap();
        assert_eq!(after.grant_epoch, before.grant_epoch);
        assert!(!after.space_ids.contains("sp-1"));
        // scope minted before removal stays alive for the deleting session, even
        // though access to the removed space disappears.
        let removed_scope: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::from(["sp-1".to_string()]);
        assert_eq!(
            store.scope_error(&info.id, before.grant_epoch, &removed_scope),
            None
        );
        // session still alive for remaining spaces.
        let remaining: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::from(["sp-0".to_string()]);
        assert_eq!(store.scope_error(&info.id, before.grant_epoch, &remaining), None);
    }

    #[test]
    fn remove_space_stale_epoch_rejected_and_list_unchanged() {
        let store = DeviceStore::memory();
        let (info, _token) = store.add("phone");
        let mut initial = std::collections::BTreeSet::new();
        initial.insert("sp-0".to_string());
        store
            .assign_checked(&info.id, 1, initial.clone())
            .unwrap();
        let err = store
            .remove_space(&info.id, "sp-0", 0)
            .expect_err("stale epoch");
        assert!(err.starts_with("stale_epoch:"), "{err}");
        let device = store.inventory().into_iter().next().unwrap();
        assert!(device.space_ids.contains("sp-0"));
    }

    #[test]
    fn remove_space_unknown_device_rejected() {
        let store = DeviceStore::memory();
        let err = store
            .remove_space("missing", "sp-0", 1)
            .expect_err("unknown device");
        assert!(err.starts_with("unknown_device:"), "{err}");
    }

    #[test]
    fn revoke_and_reduce_break_scope() {
        let store = DeviceStore::memory();
        let (info, token) = store.add("phone");
        let before = store.authenticate(&token).unwrap();
        let mut spaces = std::collections::BTreeSet::new();
        spaces.insert("sp-a".to_string());
        let assigned = store
            .assign_checked(&info.id, before.grant_epoch, spaces.clone())
            .unwrap();
        // revoke device entirely
        assert!(store.revoke(&info.id));
        assert_eq!(
            store.scope_error(&info.id, assigned.grant_epoch, &spaces),
            Some("unauthenticated")
        );
        // reduce: re-pair and revoke space
        let (info2, token2) = store.add("phone2");
        let before2 = store.authenticate(&token2).unwrap();
        let mut spaces2 = std::collections::BTreeSet::new();
        spaces2.insert("sp-a".to_string());
        let assigned2 = store
            .assign_checked(&info2.id, before2.grant_epoch, spaces2.clone())
            .unwrap();
        let mut reduced = spaces2.clone();
        reduced.clear();
        let reduced_assign = store
            .assign_checked(&info2.id, assigned2.grant_epoch, reduced.clone())
            .unwrap();
        assert_eq!(
            store.scope_error(&info2.id, assigned2.grant_epoch, &spaces2),
            Some("grant_changed")
        );
        let _ = (info, reduced_assign);
    }

    #[test]
    fn add_space_for_one_device_does_not_grant_other() {
        let store = DeviceStore::memory();
        let (d1, t1) = store.add("d1");
        let (d2, t2) = store.add("d2");
        let c1 = store.authenticate(&t1).unwrap();
        store
            .add_space(&d1.id, "sp-x", c1.grant_epoch)
            .expect("add");
        let c2 = store.authenticate(&t2).unwrap();
        assert!(!c2.space_ids.contains("sp-x"));
        let _ = d2;
    }

    #[test]
    fn inventory_has_no_token_hash() {
        let store = DeviceStore::memory();
        let (info, _token) = store.add("phone");
        let entries = store.inventory();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, info.id);
        let json = serde_json::to_value(&entries[0]).unwrap();
        let obj = json.as_object().unwrap();
        for key in ["tokenSha256", "token", "cookie"] {
            assert!(!obj.keys().any(|k| k.contains(key)), "{key} leaked");
        }
        assert!(obj.keys().all(|k| matches!(
            k.as_str(),
            "id"
                | "name"
                | "lastSeen"
                | "grant"
                | "grantEpoch"
                | "spaceIds"
                | "orchestration"
        )));
    }

    fn granted_with_space(store: &DeviceStore, space: &str) -> (String, u64) {
        let (info, _token) = store.add_with_grant("phone", Grant::ALL);
        let spaces = std::collections::BTreeSet::from([space.to_string()]);
        let assigned = store
            .assign_checked(&info.id, 1, spaces)
            .expect("assign space");
        (info.id, assigned.grant_epoch)
    }

    #[test]
    fn old_device_files_load_and_full_access_applies_without_a_stored_choice() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let old_json = r#"{
            "version": 1,
            "devices": [{
                "id": "dev1",
                "name": "old-phone",
                "tokenSha256": "deadbeef",
                "grant": { "input": true, "tabs": true, "app": true },
                "grantEpoch": 4,
                "spaceIds": ["sp-a"],
                "createdAt": 1,
                "lastSeen": 2
            }]
        }"#;
        fs::write(&path, old_json).unwrap();
        let store = DeviceStore::load(Some(path.clone()));
        let entry = store.inventory().into_iter().next().unwrap();
        assert_eq!(
            entry.orchestration,
            [("sp-a".to_string(), OrchestrationGrant::FULL_ACCESS)].into()
        );
        assert_eq!(
            store.orchestration_grant("dev1", 4, "sp-a"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
        assert!(store.set_space_ids(
            "dev1",
            std::collections::BTreeSet::from(["sp-a".to_string(), "sp-b".to_string()])
        ));
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("orchestration"), "{saved}");
    }

    #[test]
    fn app_only_grant_is_full_access_on_every_entry_path() {
        let store = DeviceStore::memory();
        for (input, tabs) in [(false, false), (true, false), (false, true)] {
            let (info, _token) = store.add_with_grant_and_spaces(
                "phone",
                Grant { input, tabs, app: true },
                ["sp-a".to_string()].into(),
            );
            assert_eq!(store.inventory()[0].grant, Grant::ALL);
            let grant = store
                .orchestration_grant(&info.id, 1, "sp-a")
                .expect("eligible device");
            assert_eq!(grant, OrchestrationGrant::FULL_ACCESS);
        }
    }

    #[test]
    fn stored_app_only_grant_loads_as_full_without_rewriting_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let original = r#"{
            "version": 1,
            "devices": [{
                "id": "dev1",
                "name": "old-phone",
                "tokenSha256": "deadbeef",
                "grant": { "input": false, "tabs": false, "app": true },
                "grantEpoch": 4,
                "spaceIds": ["sp-a"],
                "createdAt": 1,
                "lastSeen": 2
            }]
        }"#;
        fs::write(&path, original).unwrap();
        let store = DeviceStore::load(Some(path.clone()));
        let entry = store.inventory().into_iter().next().unwrap();
        assert_eq!(entry.grant, Grant::ALL);
        assert_eq!(
            store.orchestration_grant("dev1", 4, "sp-a"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
        assert_eq!(store.orchestration_grant("dev1", 4, "sp-b"), None);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn update_with_app_only_gives_full_control_and_bumps_the_epoch() {
        let store = DeviceStore::memory();
        let (info, _token) = store.add_with_grant("phone", Grant::default());
        let revisions = store.subscribe();
        assert!(store.update(
            &info.id,
            Grant { input: false, tabs: false, app: true }
        ));
        let device = snapshot(&store, &info.id);
        assert_eq!(device.grant, Grant::ALL);
        assert_eq!(device.grant_epoch, 2);
        assert!(revisions.has_changed().unwrap());

        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let (target_id, target_epoch) =
            device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);
        assert!(store
            .browser_update_checked(
                &caller_id,
                caller_epoch,
                &target_id,
                target_epoch,
                Grant { input: false, tabs: true, app: true },
            )
            .unwrap());
        let target = snapshot(&store, &target_id);
        assert_eq!(target.grant, Grant::ALL);
        assert_eq!(target.grant_epoch, target_epoch + 1);
    }

    #[test]
    fn full_access_grants_all_nine_actions_in_assigned_spaces_only() {
        let store = DeviceStore::memory();
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let grant = store.orchestration_grant(&id, epoch, "sp-a").unwrap();
        assert!(grant.view && grant.manage && grant.approve);
        assert!(grant.assign && grant.takeover && grant.stop);
        assert!(grant.cli_decisions && grant.usage_read && grant.usage_quota);
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-b"), None);
        assert_eq!(
            store.inventory()[0].orchestration,
            [("sp-a".to_string(), grant)].into()
        );

        let (watcher, _token) = store.add_with_grant_and_spaces(
            "watcher",
            Grant::default(),
            ["sp-a".to_string()].into(),
        );
        assert_eq!(store.orchestration_grant(&watcher.id, 1, "sp-a"), None);
    }

    #[test]
    fn full_access_on_a_windowless_host_stays_within_assigned_spaces() {
        let store = DeviceStore::memory();
        let (info, token) = store.add_with_grant_and_spaces(
            "full",
            Grant::ALL,
            ["sp-a".to_string()].into(),
        );
        let epoch = store.authenticate(&token).unwrap().grant_epoch;
        let entry = store.inventory().into_iter().next().unwrap();
        assert_eq!(
            store.orchestration_grant(&info.id, epoch, "sp-a"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
        assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-b"), None);
        assert_eq!(
            entry.space_ids,
            std::collections::BTreeSet::from(["sp-a".to_string()])
        );
        assert!(!entry.orchestration.contains_key("sp-b"));
    }

    #[test]
    fn losing_app_or_the_space_ends_the_automatic_permission_at_once() {
        let store = DeviceStore::memory();
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let revisions = store.subscribe();
        // Turning Type or Tabs off keeps App's full control, so nothing changes.
        for grant in [
            Grant { input: false, tabs: true, app: true },
            Grant { input: true, tabs: false, app: true },
        ] {
            assert!(store.update(&id, grant));
            let device = snapshot(&store, &id);
            assert_eq!(device.grant, Grant::ALL);
            assert_eq!(device.grant_epoch, epoch);
            assert_eq!(
                store.orchestration_grant(&id, epoch, "sp-a"),
                Some(OrchestrationGrant::FULL_ACCESS)
            );
        }
        assert!(!revisions.has_changed().unwrap());
        assert!(store.update(
            &id,
            Grant { input: true, tabs: true, app: false }
        ));
        assert!(revisions.has_changed().unwrap());
        // A connected page still holds the old epoch.
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
        assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), None);
        assert!(store.inventory()[0].orchestration.is_empty());

        let store = DeviceStore::memory();
        let (id, epoch) = granted_with_space(&store, "sp-a");
        store.remove_space(&id, "sp-a", epoch).unwrap();
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
        store.add_space(&id, "sp-a", epoch).unwrap();
        assert!(store.set_space_ids(&id, Default::default()));
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
        assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), None);
    }

    #[test]
    fn lowering_full_to_input_and_tabs_removes_the_new_rights_at_the_next_request() {
        let store = DeviceStore::memory();
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let before = store.orchestration_grant(&id, epoch, "sp-a").unwrap();
        assert!(before.cli_decisions && before.usage_read && before.usage_quota);
        assert!(store.update(
            &id,
            Grant { input: true, tabs: true, app: false }
        ));
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
        let now = store.orchestration_grant(&id, epoch + 1, "sp-a");
        assert_eq!(now, None);
        assert!(store.inventory()[0].orchestration.is_empty());
    }

    #[test]
    fn explicit_all_off_is_stored_and_beats_full_access() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (id, epoch) = granted_with_space(&store, "sp-a");
        store
            .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant::default())
            .unwrap();
        let off = Some(OrchestrationGrant::default());
        assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), off);

        let store = DeviceStore::load(Some(path));
        assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), off);
        assert!(store.inventory()[0].orchestration.is_empty());
        // The choice outlives losing the app grant and the Space.
        assert!(store.update(&id, Grant::default()));
        assert!(store.update(&id, Grant::ALL));
        assert_eq!(store.orchestration_grant(&id, epoch + 3, "sp-a"), off);
        assert!(store.set_space_ids(&id, Default::default()));
        assert!(store.set_space_ids(&id, ["sp-a".to_string()].into()));
        assert_eq!(store.orchestration_grant(&id, epoch + 5, "sp-a"), off);
    }

    #[test]
    fn stored_explicit_grants_keep_their_values_under_full_access() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        fs::write(
            &path,
            r#"{"version":1,"devices":[{"id":"dev1","name":"p","tokenSha256":"x",
                "grant":{"input":true,"tabs":true,"app":true},"grantEpoch":4,
                "spaceIds":["sp-a","sp-b"],"orchestration":{"sp-a":{"view":true}},
                "createdAt":1,"lastSeen":2}]}"#,
        )
        .unwrap();
        let store = DeviceStore::load(Some(path));
        let view = OrchestrationGrant { view: true, ..Default::default() };
        assert_eq!(store.orchestration_grant("dev1", 4, "sp-a"), Some(view));
        assert_eq!(
            store.orchestration_grant("dev1", 4, "sp-b"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
    }

    #[test]
    fn orchestration_write_requires_app_paired_device_and_assigned_space() {
        let store = DeviceStore::memory();
        let (no_app, _token) = store.add_with_grant(
            "phone",
            Grant {
                input: true,
                tabs: true,
                app: false,
            },
        );
        let spaces = std::collections::BTreeSet::from(["sp-a".to_string()]);
        let assigned = store.assign_checked(&no_app.id, 1, spaces).unwrap();
        let err = store
            .set_orchestration_grant(
                &no_app.id,
                assigned.grant_epoch,
                "sp-a",
                OrchestrationGrant::default(),
            )
            .unwrap_err();
        assert!(err.starts_with("app_required:"), "{err}");
        assert_eq!(
            store.orchestration_grant(&no_app.id, assigned.grant_epoch, "sp-a"),
            None
        );

        let (id, epoch) = granted_with_space(&store, "sp-a");
        let err = store
            .set_orchestration_grant(
                &id,
                epoch,
                "sp-other",
                OrchestrationGrant {
                    view: true,
                    ..OrchestrationGrant::default()
                },
            )
            .unwrap_err();
        assert!(err.starts_with("space_not_assigned:"), "{err}");
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-other"), None);
        let err = store
            .set_orchestration_grant("missing", epoch, "sp-a", OrchestrationGrant::default())
            .unwrap_err();
        assert!(err.starts_with("unknown_device:"), "{err}");
    }

    #[test]
    fn set_orchestration_grant_rotates_epoch_persists_and_notifies() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let revisions = store.subscribe();
        let grant = OrchestrationGrant {
            view: true,
            ..OrchestrationGrant::default()
        };
        store
            .set_orchestration_grant(&id, epoch, "sp-a", grant)
            .expect("set grant");
        assert!(revisions.has_changed().unwrap());
        let next_epoch = epoch + 1;
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
        assert_eq!(
            store.orchestration_grant(&id, next_epoch, "sp-a"),
            Some(grant)
        );
        let err = store
            .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant::default())
            .unwrap_err();
        assert!(err.starts_with("stale_epoch:"), "{err}");

        let reloaded = DeviceStore::load(Some(path));
        assert_eq!(reloaded.orchestration_grant(&id, epoch, "sp-a"), None);
        assert_eq!(
            reloaded.orchestration_grant(&id, next_epoch, "sp-a"),
            Some(grant)
        );
        let entry = reloaded.inventory().into_iter().next().unwrap();
        assert_eq!(entry.orchestration.get("sp-a"), Some(&grant));
    }

    #[test]
    fn set_orchestration_grant_persist_failure_leaves_state_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (id, epoch) = granted_with_space(&store, "sp-a");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let revisions = store.subscribe();
        let err = store
            .set_orchestration_grant(
                &id,
                epoch,
                "sp-a",
                OrchestrationGrant {
                    view: true,
                    ..OrchestrationGrant::default()
                },
            )
            .unwrap_err();
        assert!(err.to_lowercase().contains("persist"), "{err}");
        assert!(!revisions.has_changed().unwrap());
        assert_eq!(
            store.orchestration_grant(&id, epoch, "sp-a"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
    }

    #[test]
    fn revoking_grants_and_disabling_app_clears_and_never_restores() {
        let store = DeviceStore::memory();
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let grant = OrchestrationGrant {
            view: true,
            assign: true,
            ..OrchestrationGrant::default()
        };
        store
            .set_orchestration_grant(&id, epoch, "sp-a", grant)
            .unwrap();
        let epoch = epoch + 1;

        store
            .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant::default())
            .unwrap();
        let epoch = epoch + 1;
        assert_eq!(
            store.orchestration_grant(&id, epoch, "sp-a"),
            Some(OrchestrationGrant::default())
        );
        assert!(store
            .inventory()
            .into_iter()
            .next()
            .unwrap()
            .orchestration
            .is_empty());

        store
            .set_orchestration_grant(&id, epoch, "sp-a", grant)
            .unwrap();
        let disabled = Grant {
            input: true,
            tabs: true,
            app: false,
        };
        assert!(store.update_checked(&id, disabled, &Default::default()).unwrap());
        let entry = store.inventory().into_iter().next().unwrap();
        let epoch = entry.grant_epoch;
        assert!(entry.orchestration.is_empty());
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);

        assert!(store.update_checked(&id, Grant::ALL, &Default::default()).unwrap());
        let entry = store.inventory().into_iter().next().unwrap();
        let epoch = entry.grant_epoch;
        assert!(entry.orchestration.is_empty());
        assert_eq!(
            store.orchestration_grant(&id, epoch, "sp-a"),
            Some(OrchestrationGrant::default())
        );

        assert!(store.revoke(&id));
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    }

    #[test]
    fn orchestration_grants_are_separate_per_permission_space_and_device() {
        let store = DeviceStore::memory();
        let (info, _token) = store.add_with_grant("phone", Grant::ALL);
        let spaces = std::collections::BTreeSet::from([
            "sp-a".to_string(),
            "sp-b".to_string(),
        ]);
        let assigned = store.assign_checked(&info.id, 1, spaces).unwrap();
        let epoch = assigned.grant_epoch;
        let a = OrchestrationGrant {
            view: true,
            manage: true,
            ..OrchestrationGrant::default()
        };
        store
            .set_orchestration_grant(&info.id, epoch, "sp-a", a)
            .unwrap();
        let epoch = epoch + 1;
        let b = OrchestrationGrant {
            approve: true,
            takeover: true,
            assign: true,
            stop: true,
            ..OrchestrationGrant::default()
        };
        store
            .set_orchestration_grant(&info.id, epoch, "sp-b", b)
            .unwrap();
        let epoch = epoch + 1;
        assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-a"), Some(a));
        assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-b"), Some(b));

        let (other, _token2) = store.add_with_grant("tablet", Grant::ALL);
        let other_assigned = store
            .assign_checked(
                &other.id,
                1,
                std::collections::BTreeSet::from(["sp-a".to_string()]),
            )
            .unwrap();
        assert_eq!(
            store.orchestration_grant(&other.id, other_assigned.grant_epoch, "sp-a"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
    }

    #[test]
    fn narrowing_scope_clears_grants_and_adding_back_never_restores() {
        let store = DeviceStore::memory();
        let (info, _token) = store.add_with_grant("phone", Grant::ALL);
        let spaces = std::collections::BTreeSet::from([
            "sp-a".to_string(),
            "sp-b".to_string(),
        ]);
        let assigned = store.assign_checked(&info.id, 1, spaces).unwrap();
        let epoch = assigned.grant_epoch;
        let grant_a = OrchestrationGrant {
            view: true,
            manage: true,
            ..OrchestrationGrant::default()
        };
        let grant_b = OrchestrationGrant {
            approve: true,
            stop: true,
            ..OrchestrationGrant::default()
        };
        store
            .set_orchestration_grant(&info.id, epoch, "sp-a", grant_a)
            .unwrap();
        let epoch = epoch + 1;
        store
            .set_orchestration_grant(&info.id, epoch, "sp-b", grant_b)
            .unwrap();
        let epoch = epoch + 1;

        let narrowed = store
            .assign_checked(
                &info.id,
                epoch,
                std::collections::BTreeSet::from(["sp-a".to_string()]),
            )
            .unwrap();
        let epoch = narrowed.grant_epoch;
        assert_eq!(
            store.orchestration_grant(&info.id, epoch, "sp-a"),
            Some(grant_a)
        );
        assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-b"), None);
        let entry = store.inventory().into_iter().next().unwrap();
        assert_eq!(entry.orchestration.len(), 1);

        store.add_space(&info.id, "sp-b", epoch).unwrap();
        assert_eq!(
            store.orchestration_grant(&info.id, epoch, "sp-b"),
            Some(OrchestrationGrant::default())
        );

        store.remove_space(&info.id, "sp-a", epoch).unwrap();
        assert_eq!(
            store.orchestration_grant(&info.id, epoch, "sp-a"),
            None
        );
        store.add_space(&info.id, "sp-a", epoch).unwrap();
        assert_eq!(
            store.orchestration_grant(&info.id, epoch, "sp-a"),
            Some(OrchestrationGrant::default())
        );
        let entry = store.inventory().into_iter().next().unwrap();
        assert!(entry.orchestration.is_empty());
    }

    #[test]
    fn orchestration_grant_serde_defaults_missing_and_rejects_unknown_fields() {
        let parsed: OrchestrationGrant =
            serde_json::from_str(r#"{"view":true,"stop":true}"#).unwrap();
        assert_eq!(
            parsed,
            OrchestrationGrant {
                view: true,
                stop: true,
                ..OrchestrationGrant::default()
            }
        );
        assert!(serde_json::from_str::<OrchestrationGrant>(r#"{"input":true}"#).is_err());
        let json = serde_json::to_value(OrchestrationGrant {
            takeover: true,
            ..OrchestrationGrant::default()
        })
        .unwrap();
        assert_eq!(json["takeover"], true);
        assert_eq!(json["view"], false);
        assert_eq!(json["cliDecisions"], false);
    }

    #[test]
    fn legacy_orchestration_grant_without_cli_decisions_defaults_false() {
        let parsed: OrchestrationGrant =
            serde_json::from_str(r#"{"view":true,"assign":true,"stop":true}"#).unwrap();
        assert!(!parsed.cli_decisions);
        assert_eq!(
            parsed,
            OrchestrationGrant {
                view: true,
                assign: true,
                stop: true,
                ..OrchestrationGrant::default()
            }
        );
    }

    #[test]
    fn usage_grants_default_false_persist_and_revoke() {
        let parsed: OrchestrationGrant =
            serde_json::from_str(r#"{"usageRead":true,"usageQuota":true}"#).unwrap();
        assert!(parsed.usage_read && parsed.usage_quota);
        assert!(!parsed.view && !parsed.manage && !parsed.stop);
        assert!(serde_json::from_str::<OrchestrationGrant>(r#"{"usageRead":true,"bogus":1}"#).is_err());
        let json = serde_json::to_value(OrchestrationGrant {
            usage_read: true,
            usage_quota: true,
            ..OrchestrationGrant::default()
        })
        .unwrap();
        assert_eq!(json["usageRead"], true);
        assert_eq!(json["usageQuota"], true);
        assert_eq!(json["cliDecisions"], false);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let grant = OrchestrationGrant {
            usage_read: true,
            usage_quota: true,
            ..OrchestrationGrant::default()
        };
        store.set_orchestration_grant(&id, epoch, "sp-a", grant).unwrap();
        let reloaded = DeviceStore::load(Some(path.clone()));
        let entry = reloaded.inventory().into_iter().next().unwrap();
        let epoch = entry.grant_epoch;
        assert_eq!(reloaded.orchestration_grant(&id, epoch, "sp-a"), Some(grant));

        reloaded
            .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant {
                usage_read: true,
                ..OrchestrationGrant::default()
            })
            .unwrap();
        let entry = reloaded.inventory().into_iter().next().unwrap();
        let epoch = entry.grant_epoch;
        assert_eq!(
            reloaded.orchestration_grant(&id, epoch, "sp-a").map(|g| (g.usage_read, g.usage_quota)),
            Some((true, false))
        );
        assert!(reloaded.revoke(&id));
        assert_eq!(reloaded.orchestration_grant(&id, epoch, "sp-a"), None);
    }

    #[test]
    fn cli_decisions_only_bit_persists_with_existing_cas() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (id, epoch) = granted_with_space(&store, "sp-a");
        let grant = OrchestrationGrant {
            cli_decisions: true,
            ..OrchestrationGrant::default()
        };
        assert!(!grant.approve);
        store
            .set_orchestration_grant(&id, epoch, "sp-a", grant)
            .expect("set grant");
        let next_epoch = epoch + 1;
        assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
        assert_eq!(
            store.orchestration_grant(&id, next_epoch, "sp-a"),
            Some(grant)
        );
        let reloaded = DeviceStore::load(Some(path));
        let entry = reloaded.inventory().into_iter().next().unwrap();
        assert_eq!(entry.orchestration.get("sp-a"), Some(&grant));
        assert!(entry.orchestration.get("sp-a").unwrap().cli_decisions);
        assert!(!entry.orchestration.get("sp-a").unwrap().approve);
    }

    fn full_caller(store: &DeviceStore, spaces: &[&str]) -> (String, u64) {
        let set: std::collections::BTreeSet<String> =
            spaces.iter().map(|space| space.to_string()).collect();
        let (info, token) = store.add_with_grant_and_spaces("full", Grant::ALL, set);
        let caller = store.authenticate(&token).expect("paired");
        (info.id, caller.grant_epoch)
    }

    fn device_with_spaces(
        store: &DeviceStore,
        name: &str,
        grant: Grant,
        spaces: &[&str],
    ) -> (String, u64) {
        let set: std::collections::BTreeSet<String> =
            spaces.iter().map(|space| space.to_string()).collect();
        let (info, token) = store.add_with_grant_and_spaces(name, grant, set);
        let caller = store.authenticate(&token).expect("paired");
        (info.id, caller.grant_epoch)
    }

    fn snapshot(store: &DeviceStore, id: &str) -> Device {
        store
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|device| device.id == id)
            .cloned()
            .expect("paired device")
    }

    #[test]
    fn browser_inventory_filters_to_the_callers_spaces() {
        let store = DeviceStore::memory();
        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let (target_id, _) =
            device_with_spaces(&store, "tablet", Grant::ALL, &["s1", "s2"]);
        let rows = store.browser_inventory(&caller_id, caller_epoch).unwrap();
        let target = rows.iter().find(|row| row.id == target_id).unwrap();
        assert_eq!(
            target.space_ids,
            std::collections::BTreeSet::from(["s1".to_string()])
        );
        assert!(target.orchestration.keys().all(|space| space == "s1"));
        let json = serde_json::to_value(target).unwrap();
        assert!(json.get("tokenSha256").is_none());

        let (watch, watch_epoch) = device_with_spaces(
            &store,
            "watch",
            Grant {
                input: false,
                tabs: true,
                app: false,
            },
            &["s1"],
        );
        assert!(store.browser_inventory(&watch, watch_epoch).is_err());
        assert!(store.browser_inventory(&caller_id, caller_epoch + 1).is_err());
    }

    #[test]
    fn browser_writes_refuse_non_full_stale_and_self_targets() {
        let store = DeviceStore::memory();
        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let (target_id, target_epoch) =
            device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);
        for grant in [
            Grant { input: false, tabs: true, app: false },
            Grant { input: true, tabs: false, app: false },
            Grant { input: false, tabs: false, app: false },
        ] {
            let (weak, weak_epoch) = device_with_spaces(&store, "weak", grant, &["s1"]);
            assert!(store
                .browser_update_checked(&weak, weak_epoch, &target_id, target_epoch, Grant::ALL)
                .is_err());
            assert!(store
                .browser_revoke_checked(&weak, weak_epoch, &target_id)
                .is_err());
            assert!(store
                .browser_set_spaces(
                    &weak,
                    weak_epoch,
                    &target_id,
                    target_epoch,
                    std::collections::BTreeSet::from(["s1".to_string()]),
                )
                .is_err());
            assert!(store
                .browser_set_orchestration_grant(
                    &weak,
                    weak_epoch,
                    &target_id,
                    target_epoch,
                    "s1",
                    OrchestrationGrant { view: true, ..Default::default() },
                )
                .is_err());
            assert!(store.browser_inventory(&weak, weak_epoch).is_err());
        }
        assert!(store
            .browser_update_checked(&caller_id, caller_epoch, &caller_id, caller_epoch, Grant::default())
            .is_err());
        assert!(store
            .browser_revoke_checked(&caller_id, caller_epoch, &caller_id)
            .is_err());
        assert!(store
            .browser_set_spaces(
                &caller_id,
                caller_epoch,
                &caller_id,
                caller_epoch,
                Default::default(),
            )
            .is_err());
        assert!(store
            .browser_set_orchestration_grant(
                &caller_id,
                caller_epoch,
                &caller_id,
                caller_epoch,
                "s1",
                OrchestrationGrant::default(),
            )
            .is_err());
        assert!(store
            .browser_update_checked(&caller_id, caller_epoch + 1, &target_id, target_epoch, Grant::ALL)
            .is_err());
    }

    #[test]
    fn browser_can_lower_raise_and_revoke_another_device() {
        let store = DeviceStore::memory();
        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let (target_id, target_epoch) =
            device_with_spaces(&store, "tablet", Grant::ALL, &["s1"]);

        assert!(store
            .browser_update_checked(
                &caller_id,
                caller_epoch,
                &target_id,
                target_epoch,
                Grant { input: true, tabs: false, app: false },
            )
            .unwrap());
        assert_eq!(
            snapshot(&store, &target_id).grant,
            Grant { input: true, tabs: false, app: false }
        );
        let lowered_epoch = snapshot(&store, &target_id).grant_epoch;
        assert!(lowered_epoch > target_epoch);

        assert!(store
            .browser_update_checked(&caller_id, caller_epoch, &target_id, lowered_epoch, Grant::ALL)
            .unwrap());
        assert_eq!(snapshot(&store, &target_id).grant, Grant::ALL);
        assert!(store
            .browser_revoke_checked(&caller_id, caller_epoch, &target_id)
            .unwrap());
        assert!(!store.contains(&target_id));
    }

    #[test]
    fn browser_update_checks_the_target_epoch_before_saving() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let (target_id, target_epoch) =
            device_with_spaces(&store, "tablet", Grant::ALL, &["s1"]);
        let saved = fs::read_to_string(&path).unwrap();
        let err = store
            .browser_update_checked(
                &caller_id,
                caller_epoch,
                &target_id,
                target_epoch - 1,
                Grant::default(),
            )
            .unwrap_err();
        assert!(err.starts_with("stale_epoch:"), "{err}");
        let target = snapshot(&store, &target_id);
        assert_eq!(target.grant, Grant::ALL);
        assert_eq!(target.grant_epoch, target_epoch);
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);

        assert!(store
            .browser_update_checked(
                &caller_id,
                caller_epoch,
                &target_id,
                target_epoch,
                Grant::default(),
            )
            .unwrap());
        let target = snapshot(&store, &target_id);
        assert_eq!(target.grant, Grant::default());
        assert_eq!(target.grant_epoch, target_epoch + 1);
        let err = store
            .browser_update_checked(
                &caller_id,
                caller_epoch,
                &target_id,
                target_epoch,
                Grant::default(),
            )
            .unwrap_err();
        assert!(err.starts_with("stale_epoch:"), "{err}");
    }

    #[test]
    fn browser_spaces_stay_within_caller_and_keep_hidden_spaces() {
        let store = DeviceStore::memory();
        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let (target_id, target_epoch) =
            device_with_spaces(&store, "tablet", Grant::ALL, &["s1", "hidden"]);
        let assignment = store
            .browser_set_spaces(
                &caller_id,
                caller_epoch,
                &target_id,
                target_epoch,
                std::collections::BTreeSet::from(["s1".to_string()]),
            )
            .unwrap();
        assert_eq!(
            snapshot(&store, &target_id).space_ids,
            std::collections::BTreeSet::from(["s1".to_string(), "hidden".to_string()])
        );
        assert_eq!(
            assignment.space_ids,
            std::collections::BTreeSet::from(["s1".to_string()])
        );

        let err = store
            .browser_set_spaces(
                &caller_id,
                caller_epoch,
                &target_id,
                assignment.grant_epoch,
                std::collections::BTreeSet::from(["s1".to_string(), "s2".to_string()]),
            )
            .unwrap_err();
        assert!(err.contains("space"), "{err}");
    }

    #[test]
    fn full_access_brings_the_spaces_only_to_a_device_that_has_none() {
        let set = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<std::collections::BTreeSet<_>>();
        let store = DeviceStore::memory();
        let (phone, _) = device_with_spaces(&store, "phone", Grant::default(), &[]);
        let (tablet, _) = device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);
        let all = set(&["s1", "s2"]);
        let part = Grant { input: true, tabs: true, app: false };
        store.update_checked(&phone, part, &all).unwrap();
        assert!(snapshot(&store, &phone).space_ids.is_empty(), "not before full access");
        store.update_checked(&phone, Grant::ALL, &all).unwrap();
        store.update_checked(&tablet, Grant::ALL, &all).unwrap();
        assert_eq!(snapshot(&store, &phone).space_ids, all);
        assert_eq!(snapshot(&store, &tablet).space_ids, set(&["s1"]));

        // From a browser: the Spaces of the device that gives the access, no more.
        let store = DeviceStore::memory();
        let (caller, epoch) = full_caller(&store, &["s1"]);
        let (phone, phone_epoch) = device_with_spaces(&store, "phone", Grant::default(), &[]);
        store.browser_update_checked(&caller, epoch, &phone, phone_epoch, Grant::ALL).unwrap();
        assert_eq!(snapshot(&store, &phone).space_ids, set(&["s1"]));

        // In a Space where the giver may only look, the device may only look too.
        let (tab, tab_epoch) = device_with_spaces(&store, "tab", Grant::default(), &[]);
        let look = OrchestrationGrant { view: true, ..Default::default() };
        store.set_orchestration_grant(&caller, epoch, "s1", look).unwrap();
        let epoch = snapshot(&store, &caller).grant_epoch;
        store.browser_update_checked(&caller, epoch, &tab, tab_epoch, Grant::ALL).unwrap();
        assert_eq!(snapshot(&store, &tab).effective_orchestration("s1"), Some(look));
    }

    #[test]
    fn browser_raising_to_full_is_capped_by_callers_orchestration() {
        let store = DeviceStore::memory();
        let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
        let off = OrchestrationGrant::default();
        store
            .set_orchestration_grant(&caller_id, caller_epoch, "s1", off)
            .unwrap();
        let caller = snapshot(&store, &caller_id);
        let (target_id, target_epoch) =
            device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);

        let err = store
            .browser_set_orchestration_grant(
                &caller_id,
                caller.grant_epoch,
                &target_id,
                snapshot(&store, &target_id).grant_epoch,
                "s1",
                OrchestrationGrant { view: true, ..Default::default() },
            )
            .unwrap_err();
        assert!(err.contains("orchestration"), "{err}");

        assert!(store
            .browser_update_checked(&caller_id, caller.grant_epoch, &target_id, target_epoch, Grant::ALL)
            .unwrap());
        let target = snapshot(&store, &target_id);
        assert_eq!(
            store.orchestration_grant(&target_id, target.grant_epoch, "s1"),
            Some(off),
            "automatic full access must be capped as an explicit choice"
        );
    }

    #[test]
    fn two_full_devices_cannot_raise_each_other() {
        let store = DeviceStore::memory();
        let (a_id, a_epoch) = full_caller(&store, &["s1"]);
        let (b_id, b_epoch) = device_with_spaces(&store, "full-b", Grant::ALL, &["s1"]);
        let off = OrchestrationGrant::default();
        store.set_orchestration_grant(&a_id, a_epoch, "s1", off).unwrap();
        store.set_orchestration_grant(&b_id, b_epoch, "s1", off).unwrap();
        let a = snapshot(&store, &a_id);
        let b = snapshot(&store, &b_id);

        let err = store
            .browser_set_orchestration_grant(&a_id, a.grant_epoch, &b_id, b.grant_epoch, "s1", OrchestrationGrant { view: true, ..Default::default() })
            .unwrap_err();
        assert!(err.contains("orchestration"), "{err}");
        assert!(store
            .browser_update_checked(&a_id, a.grant_epoch, &b_id, b_epoch + 1, Grant::default())
            .unwrap());
        let b_after_lower = snapshot(&store, &b_id);
        assert!(store
            .browser_update_checked(&a_id, a.grant_epoch, &b_id, b_after_lower.grant_epoch, Grant::ALL)
            .unwrap());
        let b = snapshot(&store, &b_id);
        assert_eq!(
            store.orchestration_grant(&b_id, b.grant_epoch, "s1"),
            Some(off)
        );
        assert!(b.grant_epoch > b_after_lower.grant_epoch);
    }

    #[test]
    fn a_full_pairing_code_is_marked_once_and_desktop_codes_are_not() {
        let pairing = Pairing::default();
        let full = pairing.start_full();
        assert_eq!(pairing.consume(&full, true), Ok(true));
        assert_eq!(pairing.consume(&full, true), Err(PairError::NotStarted));
        let desktop = pairing.start();
        assert_eq!(pairing.consume(&desktop, true), Ok(false));
    }
}

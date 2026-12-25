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

mod pairing;
mod grants;
mod spaces;
mod inventory;
mod saving;

pub use pairing::*;
use grants::*;
use spaces::*;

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

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }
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

#[cfg(test)]
mod tests;

#[cfg(test)]
mod owner_tests;

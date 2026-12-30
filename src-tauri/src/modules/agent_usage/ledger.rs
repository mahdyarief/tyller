use super::Sample;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const RETENTION_MS: u64 = 90 * 24 * 60 * 60 * 1000;
/// 2: every reason for missing usage is named, and Claude's subagent logs are read.
const VERSION: u32 = 2;
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// Why recorded usage is less than what was used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Gap {
    /// Old records were removed.
    Pruned,
    /// Part of a log could not be read or belongs to another folder.
    Skipped,
    /// A session was already in use when it was first seen.
    Past,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Ledger {
    version: u32,
    pub(super) enabled_since: Option<u64>,
    /// Only in an older ledger, which did not say why.
    #[serde(rename = "partial", skip_serializing)]
    old_partial: bool,
    pub(super) gaps: BTreeSet<Gap>,
    /// Sessions, keyed as `owned`, read again from the start to find out
    /// whether an older ledger's missing part is still missing.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    recheck: BTreeSet<String>,
    pub(super) rows: Vec<Row>,
    pub(super) cursors: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    baselines: BTreeMap<String, Baseline>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    seen: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pruned_before: Option<u64>,
    /// Ownership changes keyed by provider + session: time -> opened (true) or
    /// closed (false). Keyed by time so late background tasks land in order.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    owned: BTreeMap<String, BTreeMap<u64, bool>>,
    /// Sessions, keyed as `owned`, whose log may hold tokens not read yet, with
    /// who owned them. Absent in an older ledger: then every session may.
    #[serde(skip_serializing_if = "Option::is_none")]
    unread: Option<BTreeMap<String, Owner>>,
    /// The model Codex named last, for the events after the read cursor.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) models: BTreeMap<String, String>,
}

/// Who a session's tokens belong to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Owner {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) worker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) worker_name: Option<String>,
    /// Kept only until the session's log is read to its end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pane: Option<String>,
    /// The added account it runs with: the log's quotas are that account's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) account: Option<String>,
}

/// Cumulative baselines are keyed by provider + session, matching how the
/// store's file path already binds the workspace and root fingerprint.
pub(super) fn owner_key(provider: &str, session: &str) -> String {
    format!("{provider}\u{0}{session}")
}

/// Cursor of a subagent's log, beside that of its session.
pub(super) fn subagent_cursor_key(session_cursor: &str, file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    format!("{session_cursor}/{}", super::opaque(&name))
}

/// Read cursor key: provider plus the opaque session id, so cursors never store
/// raw session identity.
pub(super) fn cursor_key(provider: &str, session: &str) -> String {
    format!("{provider}:{}", super::opaque(session))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Row {
    pub(super) at: u64,
    pub(super) provider: String,
    pub(super) session: String,
    pub(super) worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worker_name: Option<String>,
    /// Host endpoint identity of the pane that owned the tokens, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) host: Option<String>,
    /// Stable pane id of the owning leaf, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pane: Option<String>,
    pub(super) model: String,
    pub(super) input: u64,
    pub(super) output: u64,
    pub(super) cache_read: u64,
    pub(super) cache_write: u64,
    /// The part of `cache_write` kept for an hour, when the log tells.
    #[serde(
        default,
        rename = "cacheWrite1h",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) cache_write_1h: Option<u64>,
    pub(super) cost_micros: Option<u64>,
    /// A whole reply, which can hold several requests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) whole_reply: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Baseline {
    at: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost_micros: Option<u64>,
    /// False in an older ledger, where `input` still held the cache writes.
    #[serde(default)]
    writes_apart: bool,
}

fn note_pruned(max: &mut Option<u64>, at: u64) {
    *max = Some(max.map_or(at, |m| m.max(at)));
}
impl Ledger {
    pub(super) fn load(path: &Path) -> Result<Self, String> {
        use std::io::Read;
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err("Cannot open usage ledger".into()),
        };
        let mut bytes = Vec::new();
        file.take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read usage ledger")?;
        if bytes.len() > MAX_BYTES {
            return Err("Usage ledger is too large".into());
        }
        let mut ledger: Self =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid usage ledger")?;
        if ledger.version < VERSION {
            let owner = |key: &String| {
                let row = ledger
                    .rows
                    .iter()
                    .rev()
                    .find(|r| owner_key(&r.provider, &r.session) == *key);
                row.map(|r| Owner {
                    worker: r.worker.clone(),
                    worker_name: r.worker_name.clone(),
                    folder: None,
                    host: r.host.clone(),
                    pane: r.pane.clone(),
                    account: None,
                })
            };
            let all = ledger
                .owned
                .keys()
                .map(|key| (key.clone(), owner(key).unwrap_or_default()));
            let mut unread: BTreeMap<_, _> = all.collect();
            unread.extend(ledger.unread.take().unwrap_or_default());
            ledger.unread = Some(unread);
            if ledger.old_partial {
                ledger.explain_old_partial();
            }
            ledger.version = VERSION;
        }
        Ok(ledger)
    }

    pub(super) fn save(&mut self, path: &Path, now: u64) -> Result<(), String> {
        self.version = VERSION;
        self.prune(now);
        let bytes = serde_json::to_vec(&*self).map_err(|_| "Invalid usage ledger")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| "Cannot create usage ledger directory")?;
        }
        super::super::fs::file::write_atomic(path, &bytes)
            .map_err(|_| "Cannot save usage ledger".to_string())
    }

    /// An older ledger never said what was missing. Read its logs once more:
    /// what is known already counts once, and a real gap shows up again.
    fn explain_old_partial(&mut self) {
        if self.pruned_before.is_some() {
            self.gaps.insert(Gap::Pruned);
        }
        let owned = &self.owned;
        let (known, unknown): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cursors)
            .into_keys()
            .map(|key| key.replacen(':', "\u{0}", 1))
            .partition(|key| owned.contains_key(key));
        if !unknown.is_empty() {
            self.gaps.insert(Gap::Past);
        }
        self.recheck.extend(known);
        self.models.clear();
        if self.gaps.is_empty() && self.recheck.is_empty() {
            self.gaps.insert(Gap::Skipped);
        }
    }

    /// The session's logs were read to the end, or none was `found`.
    pub(super) fn checked(&mut self, key: &str, found: bool) -> bool {
        let pending = self.recheck.remove(key);
        if pending && !found {
            self.gaps.insert(Gap::Skipped);
        }
        pending
    }

    pub(super) fn rechecking(&self) -> bool {
        !self.recheck.is_empty()
    }

    #[cfg(test)]
    pub(super) fn partial(&self) -> bool {
        self.rechecking() || !self.gaps.is_empty()
    }

    fn encoded_len(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |b| b.len())
    }

    fn prune(&mut self, now: u64) {
        let cutoff = now.saturating_sub(RETENTION_MS);
        let mut pruned_at: Option<u64> = None;
        let rows = std::mem::take(&mut self.rows);
        self.rows = rows
            .into_iter()
            .filter(|row| {
                if row.at < cutoff {
                    note_pruned(&mut pruned_at, row.at);
                    false
                } else {
                    true
                }
            })
            .collect();
        self.seen.retain(|_, at| *at >= cutoff);
        self.baselines.retain(|_, b| b.at >= cutoff);
        self.owned.retain(|_, changes| {
            let recent = changes.split_off(&cutoff);
            let last = changes.pop_last().filter(|(_, open)| *open);
            *changes = recent;
            changes.extend(last);
            !changes.is_empty()
        });
        let owned = &self.owned;
        self.models.retain(|key, _| owned.contains_key(key));
        if let Some(unread) = &mut self.unread {
            unread.retain(|key, _| owned.contains_key(key));
        }
        self.recheck.retain(|key| owned.contains_key(key));
        self.cursors.retain(|key, _| match key.split_once('/') {
            Some((session, _)) => owned.contains_key(&session.replacen(':', "\u{0}", 1)),
            None => true,
        });

        if self.encoded_len() > MAX_BYTES {
            self.rows.sort_by_key(|row| row.at);
            while self.encoded_len() > MAX_BYTES && !self.rows.is_empty() {
                let remove = (self.rows.len() / 8).max(1);
                for row in self.rows.drain(..remove) {
                    note_pruned(&mut pruned_at, row.at);
                }
            }
            while self.encoded_len() > MAX_BYTES && !self.seen.is_empty() {
                let mut pts: Vec<(String, u64)> =
                    self.seen.iter().map(|(k, at)| (k.clone(), *at)).collect();
                pts.sort_by_key(|(_, at)| *at);
                let remove = (pts.len() / 4).max(1);
                for (key, _) in pts.into_iter().take(remove) {
                    self.seen.remove(&key);
                }
            }
            while self.encoded_len() > MAX_BYTES && !self.baselines.is_empty() {
                let mut keys: Vec<(String, u64)> = self
                    .baselines
                    .iter()
                    .map(|(k, b)| (k.clone(), b.at))
                    .collect();
                keys.sort_by_key(|(_, at)| *at);
                let remove = (keys.len() / 4).max(1);
                for (key, _) in keys.into_iter().take(remove) {
                    self.baselines.remove(&key);
                }
            }
        }

        if let Some(at) = pruned_at {
            self.gaps.insert(Gap::Pruned);
            self.pruned_before = Some(self.pruned_before.map_or(at, |m| m.max(at)));
        }
    }
}

impl Ledger {
    /// This workspace owns the session from `at` on.
    pub(super) fn open_window(&mut self, provider: &str, session: &str, at: u64) {
        self.owned
            .entry(owner_key(provider, session))
            .or_default()
            .insert(at, true);
    }

    /// Ownership ends at `at`. Cursors and baselines stay so a resume in this
    /// workspace never resurveys byte 0.
    pub(super) fn close_window(&mut self, provider: &str, session: &str, at: u64) {
        self.owned
            .entry(owner_key(provider, session))
            .or_default()
            .insert(at, false);
    }

    /// End ownership at `at` and forget what came before it: another live leaf
    /// shared the session, so its unread samples cannot be attributed.
    pub(super) fn drop_window(&mut self, provider: &str, session: &str, at: u64) {
        if let Some(changes) = self.owned.get_mut(&owner_key(provider, session)) {
            changes.retain(|change, _| *change > at);
        }
        self.close_window(provider, session, at);
        self.all_read(&owner_key(provider, session));
    }

    /// Remember that the session's log has to be read to its end.
    pub(super) fn expect_usage(&mut self, key: String, owner: Owner) {
        self.unread.get_or_insert_default().insert(key, owner);
    }

    pub(super) fn all_read(&mut self, key: &str) {
        if let Some(unread) = &mut self.unread {
            unread.remove(key);
        }
    }

    pub(super) fn unread(&self) -> impl Iterator<Item = (&String, &Owner)> {
        self.unread.iter().flatten()
    }

    /// Open a window whose real start is unknown. The close just before it
    /// marks earlier samples as unowned with an unknown past (`unknown_past`).
    pub(super) fn open_unknown(&mut self, provider: &str, session: &str, at: u64) {
        self.close_window(provider, session, at.saturating_sub(1));
        self.open_window(provider, session, at);
    }

    pub(super) fn window_known(&self, key: &str) -> bool {
        self.owned.contains_key(key)
    }

    pub(super) fn open_at(&self, key: &str, at: u64) -> bool {
        self.owned
            .get(key)
            .and_then(|changes| changes.range(..=at).next_back())
            .is_some_and(|(_, open)| *open)
    }

    /// A close later than `at` was already recorded, with no open in between.
    pub(super) fn closed_after(&self, key: &str, at: u64) -> bool {
        self.owned
            .get(key)
            .and_then(|changes| changes.range(at.saturating_add(1)..).next())
            .is_some_and(|(_, open)| !*open)
    }

    /// When ownership ended, if the latest change is a close.
    pub(super) fn closed_at(&self, key: &str) -> Option<u64> {
        let (at, open) = self.owned.get(key)?.last_key_value()?;
        (!*open).then_some(*at)
    }

    /// True when this workspace owns a sample at `at`; the closing instant
    /// still belongs to the window it ends.
    pub(super) fn inside_window(&self, key: &str, at: u64) -> bool {
        self.open_at(key, at) || (at > 0 && self.open_at(key, at - 1))
    }

    /// The first change is a close at or after `at`: this workspace held the
    /// session from a time it does not know.
    fn unknown_past(&self, key: &str, at: u64) -> bool {
        self.owned
            .get(key)
            .and_then(|changes| changes.first_key_value())
            .is_some_and(|(close, open)| !*open && at <= *close)
    }

    fn start_unknown(&self, key: &str) -> bool {
        self.owned
            .get(key)
            .and_then(|changes| changes.first_key_value())
            .is_some_and(|(_, open)| !*open)
    }

    /// Usage turned off, or the ledger was cleared: everything learned about
    /// ownership goes too, so a resume after re-enable is not read as closed.
    pub(super) fn reset_progress(&mut self) {
        self.cursors.clear();
        self.baselines.clear();
        self.owned.clear();
        self.seen.clear();
        self.unread = None;
        self.models.clear();
        if !std::mem::take(&mut self.recheck).is_empty() {
            self.gaps.insert(Gap::Skipped);
        }
    }
}

mod ingest;

#[cfg(test)]
mod tests;

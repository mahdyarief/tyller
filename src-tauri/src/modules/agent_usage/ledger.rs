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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pane: Option<String>,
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
    #[serde(default, rename = "cacheWrite1h", skip_serializing_if = "Option::is_none")]
    pub(super) cache_write_1h: Option<u64>,
    pub(super) cost_micros: Option<u64>,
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
        let mut ledger: Self = serde_json::from_slice(&bytes).map_err(|_| "Invalid usage ledger")?;
        if ledger.version < VERSION {
            let owner = |key: &String| {
                let row = ledger.rows.iter().rev().find(|r| owner_key(&r.provider, &r.session) == *key);
                row.map(|r| Owner {
                    worker: r.worker.clone(),
                    worker_name: r.worker_name.clone(),
                    host: r.host.clone(),
                    pane: r.pane.clone(),
                })
            };
            let all = ledger.owned.keys().map(|key| (key.clone(), owner(key).unwrap_or_default()));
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
        super::super::fs::file::write_atomic(path, &bytes).map_err(|_| "Cannot save usage ledger".to_string())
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

    #[cfg(test)]
    pub(super) fn ingest(
        &mut self,
        provider: &str,
        session: &str,
        worker: Option<&str>,
        sample: Sample,
    ) {
        let owner = Owner { worker: worker.map(str::to_string), ..Owner::default() };
        self.ingest_bound(provider, session, &owner, sample);
    }

    /// Ingest one sample together with the evidence of the leaf that owned it,
    /// so each row records where its tokens came from.
    pub(super) fn ingest_bound(
        &mut self,
        provider: &str,
        session: &str,
        by: &Owner,
        sample: Sample,
    ) {
        if let Some(before) = self.pruned_before {
            if sample.at <= before {
                return;
            }
        }
        let owner = owner_key(provider, session);
        let enabled = matches!(self.enabled_since, Some(since) if sample.at >= since);
        let owns = self.inside_window(&owner, sample.at);
        if enabled && !owns && self.unknown_past(&owner, sample.at) {
            self.gaps.insert(Gap::Past);
        }
        let active = enabled && owns;
        let has_key = !sample.key.is_empty();
        if active && has_key {
            if let Some(at) = self.seen.get(&sample.key).copied() {
                self.complete_row(provider, session, at, &sample);
                return;
            }
        }
        let mut input = sample.input;
        let mut output = sample.output;
        let mut cache_read = sample.cache_read;
        let mut cache_write = sample.cache_write;
        let mut cost = sample.cost_micros;
        if sample.cumulative {
            let key = format!("{provider}\u{0}{session}");
            let prev = self.baselines.get(&key).cloned();
            if let Some(base) = &prev {
                if sample.at < base.at {
                    return;
                }
            }
            let total = |b: &Baseline| b.input + b.output + b.cache_read + b.cache_write;
            let now_total = sample.input + sample.output + sample.cache_read + sample.cache_write;
            match &prev {
                Some(base) if now_total >= total(base) => {
                    let before = if base.writes_apart {
                        input = sample.input.saturating_sub(base.input);
                        base.cache_write
                    } else {
                        // Writes so far are unknown: leave them in this one input.
                        input = (sample.input + sample.cache_write).saturating_sub(base.input);
                        sample.cache_write
                    };
                    output = sample.output.saturating_sub(base.output);
                    cache_read = sample.cache_read.saturating_sub(base.cache_read);
                    cache_write = sample.cache_write.saturating_sub(before);
                    cost = match (sample.cost_micros, base.cost_micros) {
                        (Some(cur), Some(before)) => Some(cur.saturating_sub(before)),
                        _ => None,
                    };
                }
                // The first total, or a counter that began again. The request's
                // own tokens count, unless the window's real start is unknown.
                _ => {
                    let known = prev.is_some() || !self.start_unknown(&owner);
                    [input, output, cache_read, cache_write] =
                        sample.last.filter(|_| known).unwrap_or_default();
                    cost = None;
                }
            }
            let cost_base = match (
                sample.cost_micros,
                prev.as_ref().and_then(|b| b.cost_micros),
            ) {
                (Some(cur), _) => Some(cur),
                (None, before) => before,
            };
            self.baselines.insert(
                key,
                Baseline {
                    at: sample.at,
                    input: sample.input,
                    output: sample.output,
                    cache_read: sample.cache_read,
                    cache_write: sample.cache_write,
                    cost_micros: cost_base,
                    writes_apart: true,
                },
            );
        }

        if !active {
            return;
        }
        if has_key {
            self.seen.insert(sample.key, sample.at);
        }
        let nonzero = input != 0
            || output != 0
            || cache_read != 0
            || cache_write != 0
            || cost.unwrap_or(0) != 0;
        if nonzero {
            self.rows.push(Row {
                at: sample.at,
                provider: provider.to_string(),
                session: session.to_string(),
                worker: by.worker.clone(),
                worker_name: by.worker_name.clone(),
                host: by.host.clone(),
                pane: by.pane.clone(),
                model: sample.model,
                input,
                output,
                cache_read,
                cache_write,
                cache_write_1h: sample.cache_write_1h,
                cost_micros: cost,
            });
        }
    }

    /// Claude writes one line per part of a message, each with the usage so
    /// far: the largest output is the billed one.
    fn complete_row(&mut self, provider: &str, session: &str, at: u64, sample: &Sample) {
        let row = self
            .rows
            .iter_mut()
            .rev()
            .find(|r| r.at == at && r.session == session && r.provider == provider);
        if let Some(row) = row.filter(|_| !sample.cumulative) {
            if row.model == sample.model && sample.output > row.output {
                row.output = sample.output;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const DAY: u64 = 24 * 60 * 60 * 1000;
    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn enabled(since: u64) -> Ledger {
        Ledger {
            enabled_since: Some(since),
            ..Ledger::default()
        }
    }

    fn temp_path(name: &str) -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tyller-ledger-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("ledger.json")
    }

    fn sample(key: &str, at: u64, input: u64, cumulative: bool) -> Sample {
        Sample {
            at,
            key: key.to_string(),
            model: "m".to_string(),
            input,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: None,
            cumulative,
            last: None,
            cost_micros: None,
        }
    }

    #[test]
    fn load_missing_returns_default() {
        let path = temp_path("missing");
        let ledger = Ledger::load(&path).unwrap();
        assert!(ledger.enabled_since.is_none());
        assert!(!ledger.partial());
        assert!(ledger.rows.is_empty());
        assert!(ledger.cursors.is_empty());
    }

    #[test]
    fn save_and_load_roundtrip_uses_camel_case() {
        let path = temp_path("roundtrip");
        let mut ledger = enabled(10);
        ledger.cursors.insert("src".into(), 42);
        ledger.open_window("claude", "sess", 10);
        let mut s = sample("k1", 20, 7, false);
        s.cost_micros = Some(1234);
        ledger.ingest("claude", "sess", Some("w1"), s);
        ledger.save(&path, 1000).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"cacheRead\""));
        assert!(raw.contains("\"costMicros\":1234"));
        assert!(raw.contains("\"enabledSince\":10"));
        let loaded = Ledger::load(&path).unwrap();
        assert_eq!(loaded.enabled_since, Some(10));
        assert_eq!(loaded.cursors.get("src"), Some(&42));
        assert_eq!(loaded.rows.len(), 1);
        assert_eq!(loaded.rows[0].input, 7);
        assert_eq!(loaded.rows[0].worker.as_deref(), Some("w1"));
        assert_eq!(loaded.rows[0].cost_micros, Some(1234));
    }

    #[test]
    fn cumulative_counts_only_deltas_and_handles_reset() {
        let mut ledger = enabled(100);
        ledger.open_window("claude", "sess", 0);
        for (at, input) in [(1000, 100), (1100, 140), (1200, 140), (1300, 170)] {
            ledger.ingest(
                "claude",
                "sess",
                None,
                sample(&format!("c{at}"), at, input, true),
            );
        }
        assert_eq!(ledger.rows.len(), 2);
        assert_eq!(ledger.rows[0].input, 40);
        assert_eq!(ledger.rows[1].input, 30);
        let total: u64 = ledger.rows.iter().map(|r| r.input).sum();
        assert_eq!(total, 70);

        ledger.ingest("claude", "sess", None, sample("c1400", 1400, 50, true));
        assert_eq!(ledger.rows.len(), 2);
        ledger.ingest("claude", "sess", None, sample("c1500", 1500, 80, true));
        assert_eq!(ledger.rows.len(), 3);
        assert_eq!(ledger.rows[2].input, 30);
    }

    #[test]
    fn cumulative_cost_tracks_delta() {
        let mut ledger = enabled(100);
        ledger.open_window("claude", "sess", 0);
        let mut first = sample("c1", 1000, 100, true);
        first.cost_micros = Some(1000);
        ledger.ingest("claude", "sess", None, first);
        assert!(ledger.rows.is_empty());

        let mut second = sample("c2", 1100, 140, true);
        second.cost_micros = Some(1500);
        ledger.ingest("claude", "sess", None, second);
        assert_eq!(ledger.rows.len(), 1);
        assert_eq!(ledger.rows[0].cost_micros, Some(500));

        let mut third = sample("c3", 1200, 140, true);
        third.cost_micros = Some(1500);
        ledger.ingest("claude", "sess", None, third);
        assert_eq!(ledger.rows.len(), 1);
    }

    #[test]
    fn preactivation_ignored_but_updates_baseline() {
        let mut ledger = enabled(1000);
        ledger.open_window("claude", "sess", 1000);
        ledger.ingest("claude", "sess", None, sample("old-cum", 900, 100, true));
        ledger.ingest("claude", "sess", None, sample("old-non", 900, 50, false));
        assert!(ledger.rows.is_empty());
        ledger.ingest("claude", "sess", None, sample("new-cum", 1000, 140, true));
        assert_eq!(ledger.rows.len(), 1);
        assert_eq!(ledger.rows[0].input, 40);

        let mut idle = Ledger::default();
        idle.ingest("claude", "sess", None, sample("k", 100, 5, false));
        assert!(idle.rows.is_empty());
    }

    #[test]
    fn dedup_same_key_once() {
        let mut ledger = enabled(0);
        ledger.open_window("claude", "sess", 0);
        ledger.ingest("claude", "sess", None, sample("dup", 100, 9, false));
        ledger.ingest("claude", "sess", None, sample("dup", 100, 9, false));
        ledger.ingest("claude", "sess", None, sample("other", 101, 4, false));
        assert_eq!(ledger.rows.len(), 2);
    }

    #[test]
    fn retention_prunes_and_blocks_reimport() {
        let path = temp_path("retention");
        let now = 100 * DAY;
        let mut ledger = enabled(0);
        ledger.open_window("claude", "sess", 0);
        ledger.ingest(
            "claude",
            "sess",
            None,
            sample("old", now - 91 * DAY, 5, false),
        );
        ledger.ingest("claude", "sess", None, sample("fresh", now - DAY, 7, false));
        ledger.save(&path, now).unwrap();
        assert!(ledger.partial());
        assert_eq!(ledger.rows.len(), 1);
        assert_eq!(ledger.rows[0].input, 7);

        ledger.ingest(
            "claude",
            "sess",
            None,
            sample("old", now - 91 * DAY, 5, false),
        );
        assert_eq!(ledger.rows.len(), 1);

        let mut reloaded = Ledger::load(&path).unwrap();
        assert!(reloaded.partial());
        reloaded.ingest(
            "claude",
            "sess",
            None,
            sample("old2", now - 91 * DAY, 3, false),
        );
        assert_eq!(reloaded.rows.len(), 1);
    }

    #[test]
    fn size_cap_drops_oldest_rows() {
        let path = temp_path("size");
        let mut ledger = enabled(0);
        ledger.open_window("claude", "sess", 0);
        let big_model = "m".repeat(900);
        let count = MAX_BYTES / 800 + 500;
        for i in 0..count as u64 {
            let mut s = sample(&format!("k{i}"), 1000 + i, 1, false);
            s.model = big_model.clone();
            ledger.ingest("claude", "sess", None, s);
        }
        assert_eq!(ledger.rows.len(), count);
        ledger.save(&path, 1000 + count as u64).unwrap();
        assert!(ledger.partial());
        assert!(!ledger.rows.is_empty());
        assert!(ledger.rows.len() < count);
        let meta = std::fs::metadata(&path).unwrap();
        assert!(meta.len() <= MAX_BYTES as u64);
        assert_eq!(ledger.rows.last().unwrap().at, 1000 + count as u64 - 1);
        let loaded = Ledger::load(&path).unwrap();
        assert!(loaded.partial());
        assert_eq!(loaded.rows.len(), ledger.rows.len());
    }

    #[test]
    fn close_window_keeps_progress_and_stops_attributing() {
        // Workspace A owns "sess": baseline 100, then 140 before the close.
        let mut a = enabled(0);
        a.cursors.insert(cursor_key("claude", "sess"), 1);
        a.open_window("claude", "sess", 0);
        a.ingest("claude", "sess", None, sample("a1", 1000, 100, true));
        a.ingest("claude", "sess", None, sample("a2", 1100, 140, true));
        assert_eq!(a.rows.iter().map(|r| r.input).sum::<u64>(), 40);

        // Leaf cleared: window closes, but baseline and cursor stay so a resume
        // in this workspace does not rescan from byte 0.
        a.close_window("claude", "sess", 1200);
        assert!(a.baselines.contains_key(&owner_key("claude", "sess")));
        assert!(a.cursors.contains_key(&cursor_key("claude", "sess")));
        assert_eq!(a.rows.len(), 1);
        assert!(!a.inside_window(&owner_key("claude", "sess"), 1250));

        // Resume in the same workspace: the kept baseline means the 40 already
        // counted is never repeated and only the new 60 lands.
        a.open_window("claude", "sess", 1300);
        a.ingest("claude", "sess", None, sample("a3", 1300, 200, true));
        assert_eq!(a.rows.len(), 2);
        assert_eq!(a.rows.iter().map(|r| r.input).sum::<u64>(), 100);
    }

    #[test]
    fn old_ledger_without_new_fields_still_loads() {
        // A ledger written before baseline/host/pane extras existed.
        let path = temp_path("old-format");
        let raw = br#"{
            "enabledSince": 10,
            "partial": false,
            "rows": [
                {"at": 20, "provider": "claude", "session": "sess",
                 "model": "m", "input": 5, "output": 0, "cacheRead": 0, "cacheWrite": 0}
            ],
            "cursors": {"claude:abc": 3}
        }"#;
        std::fs::write(&path, raw).unwrap();
        let mut ledger = Ledger::load(&path).unwrap();
        assert_eq!(ledger.enabled_since, Some(10));
        assert_eq!(ledger.rows.len(), 1);
        assert_eq!(ledger.rows[0].input, 5);
        assert_eq!(ledger.cursors.get("claude:abc"), Some(&3));
        // Reload must not drop the pre-existing row when saved again.
        ledger.save(&path, 1000).unwrap();
        let reloaded = Ledger::load(&path).unwrap();
        assert_eq!(reloaded.rows.len(), 1);
        assert_eq!(reloaded.rows[0].input, 5);
    }

    #[test]
    fn reset_progress_drops_baselines_and_cursors() {
        let mut ledger = enabled(0);
        ledger.cursors.insert("src".into(), 5);
        ledger.open_window("claude", "sess", 0);
        ledger.ingest("claude", "sess", None, sample("k1", 100, 90, true));
        ledger.ingest("claude", "sess", None, sample("k2", 200, 120, true));
        assert_eq!(ledger.rows.len(), 1);
        ledger.enabled_since = None;
        ledger.reset_progress();
        assert!(ledger.cursors.is_empty());
        assert!(ledger.baselines.is_empty());
        ledger.enabled_since = Some(300);
        ledger.ingest("claude", "sess", None, sample("k3", 400, 500, true));
        assert_eq!(ledger.rows.len(), 1);
        assert!(ledger.cursors.is_empty());
    }
}

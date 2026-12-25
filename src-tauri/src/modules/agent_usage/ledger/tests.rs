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

//! Live directory change notifications, independent of the app shell.
//!
//! Directories are registered in a [`plan::WatchSet`]; an OS backend reports
//! raw events into a [`Sink`]; one drain thread debounces them, re-reads the
//! touched listings and reports only what moved. The app supplies where the
//! results go ([`Reporter`]) and what to invalidate ([`ChangeNotes`]); the
//! remote agent will run the same engine on the server.

pub mod plan;
#[cfg(not(target_os = "macos"))]
pub mod portable;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::paths::to_canon;
use plan::{Batch, DirSet, FileStamp, ListingSnapshot, ListingStamp, Pending, WatchSet};

// Quiet-gap before a batch flushes; MAX_WINDOW caps latency under a long stream.
const DEBOUNCE: Duration = Duration::from_millis(150);
const MAX_WINDOW: Duration = Duration::from_millis(1000);

pub trait Backend: Send {
    /// Brings the OS watches in line with `set`. Called after every change to
    /// the set; implementations must be a no-op when nothing relevant moved.
    fn sync(&mut self, set: &WatchSet);
}

/// Told about every path a change touched, so caches built from the tree
/// (the file finder's index) can drop what went stale.
pub trait ChangeNotes: Send + Sync {
    fn note_change(&self, path: &str);
}

/// Where a burst's results go.
pub trait Reporter: Send + Sync {
    /// Every watched directory the burst touched, before the listing filter,
    /// so in-place file edits are included. Runs on the drain thread: it must
    /// only hand the paths off.
    fn touched(&self, dirs: &[String]);
    /// Watched directories whose listing moved, plus registered files whose
    /// stamp moved: what the UI needs to refresh.
    fn changed(&self, paths: Vec<String>);
}

/// What a backend callback needs: the live set of watched directories to
/// filter against, a way to report a batch, and the change notes.
#[derive(Clone)]
pub struct Sink {
    pub tx: mpsc::Sender<Batch>,
    pub dirs: Arc<RwLock<Arc<DirSet>>>,
    pub notes: Arc<dyn ChangeNotes>,
}

impl Sink {
    pub fn send(&self, batch: Batch) {
        if !batch.is_empty() {
            let _ = self.tx.send(batch);
        }
    }

    pub fn dirs(&self) -> Arc<DirSet> {
        self.dirs.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Any directory-level change, watched or not, can stale a file list.
    pub fn note_path(&self, path: &[u8]) {
        if let Ok(text) = std::str::from_utf8(path) {
            self.notes.note_change(text);
        }
    }
}

struct Shared {
    set: Mutex<WatchSet>,
    dirs: Arc<RwLock<Arc<DirSet>>>,
}

/// A running watcher: the watched set, the OS backend, and the queue its
/// events go through.
pub struct Watcher {
    shared: Arc<Shared>,
    backend: Box<dyn Backend>,
    tx: mpsc::Sender<Batch>,
}

impl Watcher {
    /// Starts the drain thread and the backend `make_backend` builds around
    /// the sink it is given.
    pub fn start(
        notes: Arc<dyn ChangeNotes>,
        reporter: Arc<dyn Reporter>,
        make_backend: impl FnOnce(Sink) -> Result<Box<dyn Backend>, String>,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<Batch>();
        let shared = Arc::new(Shared {
            set: Mutex::new(WatchSet::default()),
            dirs: Arc::new(RwLock::new(Arc::new(DirSet::new()))),
        });
        let sink = Sink {
            tx: tx.clone(),
            dirs: shared.dirs.clone(),
            notes: notes.clone(),
        };
        let backend = make_backend(sink)?;

        let drain_shared = shared.clone();
        std::thread::Builder::new()
            .name("tyller-fs-watch".into())
            .stack_size(256 * 1024)
            .spawn(move || drain_loop(rx, drain_shared, notes, reporter))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            backend,
            tx,
        })
    }
}

fn drain_loop(
    rx: mpsc::Receiver<Batch>,
    shared: Arc<Shared>,
    notes: Arc<dyn ChangeNotes>,
    reporter: Arc<dyn Reporter>,
) {
    loop {
        let Ok(first) = rx.recv() else { return };
        let mut pending = Pending::default();
        pending.merge(first);

        let deadline = Instant::now() + MAX_WINDOW;
        loop {
            let timeout = DEBOUNCE.min(deadline.saturating_duration_since(Instant::now()));
            match rx.recv_timeout(timeout) {
                Ok(batch) => pending.merge(batch),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= deadline {
                break;
            }
        }

        let Changes { touched, report } = resolve_changes(pending, &shared);
        // The file list cache hears about every touched directory, whether or not the
        // frontend does: an edited ignore file changes the list without changing a name.
        for path in &touched {
            notes.note_change(path);
        }
        if !touched.is_empty() {
            reporter.touched(&touched);
        }
        if report.is_empty() {
            continue;
        }
        reporter.changed(report);
    }
}

/// What one burst resolved to.
struct Changes {
    /// Watched directories the backend reported.
    touched: Vec<String>,
    /// What the frontend is told: the touched directories whose listing moved, plus registered
    /// files inside them whose stamp moved.
    report: Vec<String>,
}

/// Watched directories that changed, plus registered files inside them whose
/// stamp moved. A directory whose listing is the one the frontend already has (a file edited
/// in place, a build rewriting a file) is left out: see `WatchSet::listing_changed`.
fn resolve_changes(pending: Pending, shared: &Shared) -> Changes {
    resolve_changes_with(pending, shared, &plan::listing_signature)
}

fn resolve_changes_with(
    pending: Pending,
    shared: &Shared,
    scan: &dyn Fn(&std::path::Path) -> Option<u64>,
) -> Changes {
    let (touched, locations) = {
        let set = shared.set.lock().unwrap_or_else(|e| e.into_inner());
        let touched = pending.resolve(set.dir_keys());
        let locations: Vec<_> = touched
            .iter()
            .map(|dir| {
                (
                    set.dir_path(dir),
                    set.listing_stamp(dir),
                    pending.listing_change(dir),
                )
            })
            .collect();
        (touched, locations)
    };
    // Reading the directories happens outside the lock: add/remove never wait for the disk.
    let snapshots: Vec<_> = locations
        .iter()
        .map(|(path, previous, change)| {
            let path = path.as_deref()?;
            if !change.forced
                && ListingStamp::of(path)
                    .zip(*previous)
                    .is_some_and(|(now, before)| now.can_skip(&before, change.content_only))
            {
                return None;
            }
            Some(ListingSnapshot::read(path, scan))
        })
        .collect();
    let mut set = shared.set.lock().unwrap_or_else(|e| e.into_inner());
    let stamp_of = |path: &str| FileStamp::of(std::path::Path::new(path));
    let mut report = Vec::new();
    for (dir, snapshot) in touched.iter().zip(snapshots) {
        if let Some(snapshot) = snapshot {
            if set.listing_changed(dir, snapshot.signature) {
                report.push(dir.clone());
            }
            set.record_listing_stamp(dir, snapshot.stamp);
        }
        report.extend(set.changed_files_in(dir, &stamp_of));
    }
    Changes { touched, report }
}

impl Watcher {
    pub fn add(
        &mut self,
        dirs: impl IntoIterator<Item = (PathBuf, ListingSnapshot)>,
        files: impl IntoIterator<Item = (String, String, Option<FileStamp>)>,
    ) {
        let mut recheck = HashSet::new();
        let mut file_recheck = HashSet::new();
        self.apply(|set| {
            let mut moved = false;
            for (dir, baseline) in dirs {
                let key = to_canon(&dir);
                if set.add_dir(key.clone(), dir) {
                    set.record_listing(&key, baseline.signature);
                    set.record_listing_stamp(&key, baseline.stamp);
                    recheck.insert(key);
                    moved = true;
                }
            }
            for (dir, key, stamp) in files {
                if set.add_file(dir.clone(), key, stamp) && !recheck.contains(&dir) {
                    file_recheck.insert(dir);
                }
            }
            moved
        });
        // Changes between baseline capture and OS registration have no callback.
        // Reconcile after sync, through the same queue as subsequent native events.
        for (dirs, forced) in [(recheck, true), (file_recheck, false)] {
            if !dirs.is_empty() {
                let _ = self.tx.send(Batch {
                    dirs: dirs.into_iter().collect(),
                    listing: plan::ListingChange {
                        forced,
                        content_only: !forced,
                    },
                    ..Batch::default()
                });
            }
        }
    }

    /// `change` reports whether the set of watched directories moved; file
    /// bookkeeping alone never touches the OS watches.
    pub fn apply(&mut self, change: impl FnOnce(&mut WatchSet) -> bool) {
        let mut set = self.shared.set.lock().unwrap_or_else(|e| e.into_inner());
        if !change(&mut set) {
            return;
        }
        *self.shared.dirs.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(set.snapshot());
        self.backend.sync(&set);
    }
}

#[cfg(test)]
mod tests;

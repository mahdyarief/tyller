//! Which terminal tabs exist, as the process last built them.
//!
//! The snapshot is rebuilt from the spaces store plus the live shells
//! (`snapshot.rs`), keyed by the window the store says shows each space. A
//! remote viewer reads the merged snapshot. Nothing here touches a PTY or a
//! window.

#[cfg(test)]
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
#[cfg(test)]
use tokio::sync::watch;

/// The workspace a tab's terminal runs in, as the frontend spells it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkspace {
    /// `local`, `wsl:<distro>` or `ssh:<host>`.
    pub key: String,
    /// The name a person recognizes ("WSL: Ubuntu", "SSH: box").
    pub label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePane {
    pub leaf_id: u32,
    /// Absent until the pane has a live PTY.
    pub pty_id: Option<u32>,
    /// It had a terminal that is gone, unlike one that is still to open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    pub active: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgent {
    /// No hook reported yet: that it runs is all that is known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
    /// The agent's name when known ("claude", "codex", ...).
    pub kind: Option<String>,
    /// `working`, `attention`, `finished`, `idle` or `quiet`.
    pub state: String,
    /// Since when it prints nothing, while it is `quiet`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_since: Option<u64>,
    /// The leaf this agent's terminal runs in, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<u32>,
}

/// One tab, terminal or not. A window never sends itself as the owner; the
/// label comes from the calling webview.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTab {
    pub id: u32,
    pub title: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<RemoteWorkspace>,
    /// The space's name, so the monitor can group tabs by space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_name: Option<String>,
    /// The space's accent colour, an index into the app's space palette.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_color: Option<u8>,
    /// The tab's working directory, as the window last saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// `terminal` or `blocks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<RemotePane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<RemoteAgent>,
}

#[cfg(test)]
impl RemoteTab {
    fn is_terminal(&self) -> bool {
        self.kind == "terminal"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTabEntry {
    /// The window that owns and hosts the tab.
    pub window: String,
    #[serde(flatten)]
    pub tab: RemoteTab,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSnapshot {
    pub version: u64,
    pub tabs: Vec<RemoteTabEntry>,
}

#[cfg(test)]
struct Inner {
    /// Label -> tabs, in the order the window reported them.
    windows: HashMap<String, Vec<RemoteTab>>,
    version: u64,
}

/// The merged view every remote viewer sees.
#[cfg(test)]
pub struct TabRegistry {
    inner: Mutex<Inner>,
    updates: watch::Sender<Arc<TabSnapshot>>,
    /// Keeps the channel open with no viewers: a send with no receiver would
    /// fail and the snapshot would go stale.
    _updates_keepalive: watch::Receiver<Arc<TabSnapshot>>,
    /// Bumped whenever the set of live PTYs changes, so streams can validate
    /// an id without racing a publish.
    pty_updates: watch::Sender<u64>,
    _pty_keepalive: watch::Receiver<u64>,
}

#[cfg(test)]
impl Default for TabRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl TabRegistry {
    pub fn new() -> Self {
        let (updates, updates_keepalive) = watch::channel(Arc::new(TabSnapshot::default()));
        let (pty_updates, pty_keepalive) = watch::channel(0u64);
        Self {
            inner: Mutex::new(Inner {
                windows: HashMap::new(),
                version: 0,
            }),
            updates,
            _updates_keepalive: updates_keepalive,
            pty_updates,
            _pty_keepalive: pty_keepalive,
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<TabSnapshot>> {
        self.updates.subscribe()
    }

    pub fn snapshot(&self) -> Arc<TabSnapshot> {
        self.updates.borrow().clone()
    }

    /// Replaces the whole snapshot: the process built it from the store and
    /// the live shells, so no partial report exists. An unchanged set is a
    /// no-op and does not wake a viewer.
    pub fn replace_all(&self, entries: Vec<RemoteTabEntry>) -> Arc<TabSnapshot> {
        let mut windows: HashMap<String, Vec<RemoteTab>> = HashMap::new();
        for entry in entries {
            windows.entry(entry.window).or_default().push(entry.tab);
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.windows == windows {
            return self.updates.borrow().clone();
        }
        inner.windows = windows;
        let snapshot = Self::snapshot_of(&mut inner);
        let _ = self.updates.send(snapshot.clone());
        snapshot
    }

    /// Replaces one window's tabs. Only tests report per window now: a real
    /// snapshot comes from the store through [`Self::replace_all`].
    #[cfg(test)]
    pub fn publish(&self, window: &str, tabs: Vec<RemoteTab>) -> Arc<TabSnapshot> {
        let mut inner = self.inner.lock().unwrap();
        if inner.windows.get(window) == Some(&tabs) {
            return self.updates.borrow().clone();
        }
        inner.windows.insert(window.to_string(), tabs);
        let snapshot = Self::snapshot_of(&mut inner);
        let _ = self.updates.send(snapshot.clone());
        snapshot
    }

    /// The window is gone (closed, or its page navigated away): its tabs are
    /// no longer live.
    pub fn remove_window(&self, window: &str) -> Arc<TabSnapshot> {
        let mut inner = self.inner.lock().unwrap();
        if inner.windows.remove(window).is_none() {
            return self.updates.borrow().clone();
        }
        let snapshot = Self::snapshot_of(&mut inner);
        let _ = self.updates.send(snapshot.clone());
        snapshot
    }

    /// Every PTY a viewer may open a stream for. Ids outside this set are
    /// not listed to anybody.
    pub fn pty_ids(&self) -> HashSet<u32> {
        self.inner
            .lock()
            .unwrap()
            .windows
            .values()
            .flat_map(|tabs| tabs.iter())
            .filter(|tab| tab.is_terminal())
            .flat_map(|tab| tab.panes.iter())
            .filter_map(|pane| pane.pty_id)
            .collect()
    }

    /// The window whose space hosts a tab action, as the last build spelled
    /// it. The store answers authoritatively now; this reads the build.
    pub fn window_for_space(&self, space_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .windows
            .iter()
            .find(|(_, tabs)| {
                tabs.iter()
                    .any(|tab| tab.space_id.as_deref() == Some(space_id))
            })
            .map(|(window, _)| window.clone())
    }

    /// Every window label with a published tab list.
    pub fn windows(&self) -> Vec<String> {
        self.inner.lock().unwrap().windows.keys().cloned().collect()
    }

    /// A tab as one window's list holds it. Tab ids are process-wide now, so
    /// this is only for callers that already know the window.
    pub fn tab_in(&self, window: &str, tab_id: u32) -> Option<RemoteTab> {
        let inner = self.inner.lock().unwrap();
        inner
            .windows
            .get(window)?
            .iter()
            .find(|tab| tab.id == tab_id)
            .cloned()
    }

    /// The pty was published or dropped with its tab.
    pub fn note_pty_change(&self) {
        self.pty_updates.send_modify(|version| *version += 1);
    }

    pub fn subscribe_pty_ids(&self) -> watch::Receiver<u64> {
        self.pty_updates.subscribe()
    }

    fn snapshot_of(inner: &mut Inner) -> Arc<TabSnapshot> {
        inner.version += 1;
        let mut tabs: Vec<RemoteTabEntry> = inner
            .windows
            .iter()
            .flat_map(|(window, tabs)| {
                tabs.iter().map(move |tab| RemoteTabEntry {
                    window: window.clone(),
                    tab: tab.clone(),
                })
            })
            .collect();
        tabs.sort_by(|a, b| a.window.cmp(&b.window).then(a.tab.id.cmp(&b.tab.id)));
        Arc::new(TabSnapshot {
            version: inner.version,
            tabs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_windows_notifies_pty_watchers_only_on_request() {
        let registry = TabRegistry::new();
        let changed = registry.subscribe_pty_ids();
        registry.replace_all(vec![RemoteTabEntry {
            window: "main".into(),
            tab: tab(1, "local", Some(7)),
        }]);
        assert_eq!(registry.windows(), ["main"]);
        assert!(!changed.has_changed().unwrap());
        registry.note_pty_change();
        assert!(changed.has_changed().unwrap());
    }

    fn tab(id: u32, space: &str, pty: Option<u32>) -> RemoteTab {
        RemoteTab {
            id,
            title: format!("shell {id}"),
            kind: "terminal".into(),
            space_id: Some(space.into()),
            workspace: Some(RemoteWorkspace {
                key: "local".into(),
                label: "Local".into(),
            }),
            space_name: None,
            space_color: None,
            cwd: None,
            mode: Some("terminal".into()),
            panes: vec![RemotePane {
                leaf_id: id * 10,
                pty_id: pty,
                ended: false,
                active: true,
            }],
            agent: None,
        }
    }

    #[test]
    fn two_windows_merge_into_one_snapshot() {
        let registry = TabRegistry::new();
        registry.publish("main", vec![tab(1, "a", Some(11))]);
        let merged = registry.publish("space-b", vec![tab(2, "b", Some(12))]);
        assert_eq!(merged.tabs.len(), 2);
        assert_eq!(merged.version, 2);
        assert_eq!(
            merged
                .tabs
                .iter()
                .map(|entry| entry.window.as_str())
                .collect::<Vec<_>>(),
            ["main", "space-b"]
        );
        assert_eq!(registry.pty_ids(), HashSet::from([11, 12]));
        assert_eq!(registry.window_for_space("b").as_deref(), Some("space-b"));
        assert!(registry.tab_in("space-b", 2).is_some());
        assert!(registry.tab_in("main", 2).is_none());
        assert!(registry.tab_in("space-b", 1).is_none());
    }

    #[test]
    fn a_closed_window_takes_its_tabs_and_ptys_with_it() {
        let registry = TabRegistry::new();
        registry.publish("main", vec![tab(1, "a", Some(11))]);
        registry.publish("space-b", vec![tab(2, "b", Some(12))]);
        let after = registry.remove_window("space-b");
        assert_eq!(after.tabs.len(), 1);
        assert_eq!(after.version, 3);
        assert_eq!(registry.pty_ids(), HashSet::from([11]));
        assert!(registry.window_for_space("b").is_none());
        // Removing it again changes nothing.
        assert_eq!(registry.remove_window("space-b").version, 3);
    }

    #[test]
    fn republishing_identical_tabs_does_not_wake_viewers() {
        let registry = TabRegistry::new();
        let mut updates = registry.subscribe();
        let mut published = false;
        let tabs = vec![tab(1, "a", Some(11))];
        let first = registry.publish("main", tabs.clone());
        assert!(updates.has_changed().unwrap());
        updates.borrow_and_update();
        let again = registry.publish("main", tabs);
        published |= again.version != first.version;
        assert!(!published, "an unchanged report bumps nothing");
        assert!(!updates.has_changed().unwrap());
        // A real change does.
        registry.publish("main", vec![tab(1, "a", Some(13))]);
        assert!(updates.has_changed().unwrap());
    }
}

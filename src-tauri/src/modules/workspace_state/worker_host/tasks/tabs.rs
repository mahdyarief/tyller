//! The tabs that may close with their task, by the durable id of their pane: tab
//! and leaf numbers are given out again at each start.

use super::*;

pub(in super::super) struct OwnTab {
    pub space: String,
    pub pane: String,
    /// When it came from the file. Nothing else is known of that worker now.
    pub restored: Option<u64>,
}

/// A file of its own, which older builds do not open.
#[derive(Serialize, Deserialize)]
struct Saved {
    /// The runs it was written with. An older build writes only those, and then
    /// nobody watched the tabs.
    runs: String,
    /// Pane ids by run.
    tabs: HashMap<String, String>,
}

pub(in super::super) fn tabs_path(runs: &Path) -> PathBuf {
    runs.with_extension("tabs.json")
}

fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Default)]
pub(in super::super) struct OwnTabs {
    pub by_run: HashMap<String, OwnTab>,
    /// Tabs to close whose worker this start never knew.
    pub due: Vec<Closing>,
    /// Runs whose keyboard is watched.
    pub watched: HashSet<String>,
}

impl Tasks {
    pub(super) fn restore_tabs(&mut self, space: &str, path: &Path, now: u64) {
        let runs = read_bytes(path).unwrap_or_default();
        let old = serde_json::from_slice::<File>(&runs).map(|file| file.tabs);
        let mut tabs = old.unwrap_or_default();
        if !tabs.is_empty() {
            self.touch(space);
        } else if let Some(saved) = read_bytes(&tabs_path(path))
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
            .filter(|saved| saved.runs == digest(&runs))
        {
            tabs = saved.tabs;
        }
        for (run, pane) in tabs {
            self.tabs.by_run.entry(run).or_insert(OwnTab {
                space: space.to_owned(),
                pane,
                restored: Some(now),
            });
        }
    }

    /// What to write beside the runs of this Space.
    pub(super) fn encode_tabs(
        &self,
        space: &str,
        path: &Path,
        runs: &[u8],
    ) -> Option<(PathBuf, Vec<u8>)> {
        let own = self.tabs.by_run.iter().filter(|(_, t)| t.space == space);
        let saved = Saved {
            runs: digest(runs),
            tabs: own.map(|(run, t)| (run.clone(), t.pane.clone())).collect(),
        };
        let path = tabs_path(path);
        if saved.tabs.is_empty() && !path.exists() {
            return None;
        }
        let bytes = serde_json::to_vec(&saved).unwrap_or_default();
        Some((path, bytes))
    }

    /// `None`: this tab no longer closes with its task.
    pub(in super::super) fn mark_tab(&mut self, space: &str, run: &str, pane: Option<String>) {
        let tabs = &mut self.tabs.by_run;
        if tabs.get(run).map(|t| &t.pane) == pane.as_ref() {
            return;
        }
        match pane {
            Some(pane) => {
                let (space, restored) = (space.to_owned(), None);
                let tab = OwnTab {
                    space,
                    pane,
                    restored,
                };
                tabs.insert(run.to_owned(), tab);
            }
            None => {
                tabs.remove(run);
            }
        }
        self.touch(space);
    }

    /// The Spaces with a tab from before this start.
    pub(in super::super) fn restored_spaces(&self) -> HashSet<String> {
        let tabs = self.tabs.by_run.values();
        tabs.filter(|t| t.restored.is_some())
            .map(|t| t.space.clone())
            .collect()
    }
}

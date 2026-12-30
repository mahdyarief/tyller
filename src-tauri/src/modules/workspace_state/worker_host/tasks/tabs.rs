//! The tabs that may close with their task, by the durable id of their pane: tab
//! and leaf numbers are given out again at each start.

use super::*;

pub(in super::super) struct OwnTab {
    pub space: String,
    pub pane: String,
    /// When it came from the file. Nothing else is known of that worker now.
    pub restored: Option<u64>,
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
        for (run, pane) in read_file(path).map(|file| file.tabs).unwrap_or_default() {
            self.tabs.by_run.entry(run).or_insert(OwnTab {
                space: space.to_owned(),
                pane,
                restored: Some(now),
            });
        }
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

//! Task files: what is written, what is archived and what comes back.

use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct File {
    pub tasks: Vec<Task>,
    /// Pane ids of the tabs that may close with their task, by run.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub tabs: HashMap<String, String>,
}

pub(super) fn read_file(path: &Path) -> Option<File> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(in super::super) fn read(path: &Path) -> Vec<Task> {
    read_file(path).map(|file| file.tasks).unwrap_or_default()
}

impl Tasks {
    pub(super) fn encode(&self, finished: Vec<Task>, running: Vec<Task>) -> Vec<u8> {
        let mut tasks = running;
        tasks.extend(finished);
        let own = |t: &Task| {
            Some((
                t.task_id.clone(),
                self.tabs.by_run.get(&t.task_id)?.pane.clone(),
            ))
        };
        let tabs = tasks.iter().filter_map(own).collect();
        let mut file = File { tasks, tabs };
        let mut bytes = serde_json::to_vec(&file).unwrap_or_default();
        if bytes.len() > MAX_BYTES {
            // Running records come first, followed by the newest outcomes.
            let mut size = bytes.len();
            while size > MAX_BYTES {
                let Some(last) = file.tasks.pop() else { break };
                size = size.saturating_sub(serde_json::to_vec(&last).unwrap_or_default().len() + 1);
            }
            bytes = serde_json::to_vec(&file).unwrap_or_default();
        }
        bytes
    }
}

pub(in super::super) fn flush(writes: Vec<(PathBuf, Vec<u8>)>) -> Vec<PathBuf> {
    let mut failed = Vec::new();
    for (path, bytes) in writes {
        if crate::modules::fs::file::write_atomic(&path, &bytes).is_err() {
            failed.push(path);
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
    failed
}

impl TaskLists {
    /// Returns whether a list became unsaved or saved again, or got shorter.
    pub(super) fn note_written(&mut self, written: &[PathBuf], failed: &[PathBuf]) -> bool {
        let mut turned = false;
        for space in self.spaces.values_mut() {
            for page in std::mem::take(&mut space.moves) {
                if written.contains(&page.page) && !failed.contains(&page.page) {
                    task_list::moved(&mut space.list, &page);
                    space.archived = true;
                    turned = true;
                }
            }
            if written.contains(&space.path) {
                let unsaved = failed.contains(&space.path);
                turned |= space.unsaved != unsaved;
                space.unsaved = unsaved;
            }
        }
        turned
    }

    /// Brings an archived task back into the list, so that it can change.
    pub(in super::super) fn recall(&mut self, space: &str, id: u32) -> Result<(), String> {
        let Some(s) = self.spaces.get_mut(space) else {
            return Ok(());
        };
        if !s.archived || s.list.task(id).is_some() {
            return Ok(());
        }
        let found = task_list::archived(&s.path, id).map_err(|_| "unavailable")?;
        s.list.tasks.extend(found);
        Ok(())
    }

    pub(in super::super) fn has_older(&self, space: &str) -> bool {
        self.spaces.get(space).is_some_and(|s| s.archived)
    }

    /// Closed tasks from the archive, and the number to go on before.
    pub(in super::super) fn older(
        &self,
        space: &str,
        before: Option<u32>,
    ) -> Result<(Vec<ListTask>, Option<u32>), String> {
        let Some(s) = self.spaces.get(space).filter(|s| s.archived) else {
            return Ok((Vec::new(), None));
        };
        task_list::older(&s.path, &s.list, before).map_err(|_| "unavailable".into())
    }

    /// Tasks of the list and the archive below `before`, and where to go on.
    pub(in super::super) fn walk(
        &self,
        space: &str,
        before: Option<u32>,
        enough: usize,
        keep: impl Fn(&ListTask, bool) -> bool,
    ) -> Result<(Vec<ListTask>, Option<u32>), String> {
        let Some(s) = self.spaces.get(space).filter(|_| !self.is_blocked(space)) else {
            return Err("unavailable".into());
        };
        task_list::walk(&s.path, &s.list, before, enough, keep).map_err(|_| "unavailable".into())
    }

    pub(in super::super) fn found_commits(
        &mut self,
        space: &str,
        id: u32,
        branch: &str,
        commits: &[String],
        now: u64,
    ) -> bool {
        let Some(s) = self.spaces.get_mut(space) else {
            return false;
        };
        let changed = task_list::found_commits(&mut s.list, id, branch, commits, now);
        s.dirty |= changed;
        changed
    }

    /// Adds planned tasks of the person: all of them, on disk, or none.
    pub(in super::super) fn import(
        &mut self,
        space: &str,
        rows: &[(String, String)],
        now: u64,
    ) -> Result<(), String> {
        let s = self.space_mut(space);
        let before = s.list.clone();
        task_list::person_import(&mut s.list, rows, now).map_err(error_code)?;
        if !s.save() {
            s.list = before;
            return Err("Could not save the tasks. Check the disk and try again.".into());
        }
        Ok(())
    }

    /// The pages of the archive come before the list that still has their tasks.
    pub(in super::super) fn take_writes(
        &mut self,
        live: &HashMap<String, Live>,
    ) -> Vec<(PathBuf, Vec<u8>)> {
        let spaces: Vec<String> = self
            .spaces
            .iter()
            .filter(|(_, s)| s.dirty)
            .map(|(space, _)| space.clone())
            .collect();
        let mut writes = Vec::new();
        for space in spaces {
            let Some(s) = self.spaces.get_mut(&space) else {
                continue;
            };
            if s.path.as_os_str().is_empty() {
                continue;
            }
            let Ok(bytes) = task_list::encode_list(&s.list) else {
                s.unsaved = true;
                continue;
            };
            s.dirty = false;
            // A late event of a live run still has to find its task.
            s.moves = task_list::plan_moves(&s.path, &s.list, |task| {
                task.runs.iter().any(|run| live.contains_key(run))
            });
            writes.extend(s.moves.iter().map(|m| (m.page.clone(), m.bytes.clone())));
            writes.push((s.path.clone(), bytes));
        }
        writes
    }
}

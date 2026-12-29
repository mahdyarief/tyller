//! Removing old closed tasks: what would go, by hand, and automatically.

use super::*;
use task_list::{closed_until, GRACE_MS, KEEP_MS};

const NOT_REMOVED: &str = "Could not remove the tasks. Check the disk and try again.";
const CHANGED: &str = "The tasks changed meanwhile. Check the new number and try again.";

/// What only a cleanup needs from the rest of the host.
pub(in super::super) struct Around<'a> {
    pub live: &'a HashMap<String, Live>,
    pub history: &'a Tasks,
}

impl Around<'_> {
    /// A late event of a live run still has to find its task.
    fn busy(&self, task: &ListTask) -> bool {
        task.runs.iter().any(|run| self.live.contains_key(run))
    }
}

/// Names exactly these tasks as they are now.
fn digest(tasks: &[ListTask]) -> Result<String, String> {
    let named: Vec<_> = tasks
        .iter()
        .map(|t| (t.id, t.revision, t.created_at))
        .collect();
    super::super::super::worker_request::fingerprint(named)
}

impl TaskLists {
    fn readable(&mut self, space: &str) -> Result<&mut SpaceTasks, String> {
        self.spaces
            .get_mut(space)
            .ok_or_else(|| "unavailable".into())
    }

    /// How many closed tasks last changed at `until` or before, and their digest.
    pub(in super::super) fn old_closed(
        &mut self,
        space: &str,
        until: u64,
        around: &Around,
    ) -> Result<(Vec<ListTask>, String), String> {
        let s = self.readable(space)?;
        let tasks =
            closed_until(&s.path, &s.list, until, |t| around.busy(t)).map_err(|_| "unavailable")?;
        let digest = digest(&tasks)?;
        Ok((tasks, digest))
    }

    /// Removes them if they are still the ones that `digest` names.
    pub(in super::super) fn remove_closed(
        &mut self,
        space: &str,
        until: u64,
        expected: &str,
        around: &Around,
    ) -> Result<usize, String> {
        let (tasks, digest) = self.old_closed(space, until, around)?;
        if digest != expected {
            return Err(CHANGED.into());
        }
        self.remove(space, &tasks, around)
    }

    fn remove(
        &mut self,
        space: &str,
        tasks: &[ListTask],
        around: &Around,
    ) -> Result<usize, String> {
        if tasks.is_empty() {
            return Ok(0);
        }
        let s = self.readable(space)?;
        let removed = task_list::remove(&s.path, &mut s.list, tasks, |run| {
            around.history.contains_finished(run)
        });
        // Also after an error: some pages may be written.
        s.cleaned += 1;
        // A page can still hold the old copy of a task that came back to the list.
        s.archived =
            task_list::older(&s.path, &s.list, None).map_or(true, |(left, _)| !left.is_empty());
        removed.map_err(|_| NOT_REMOVED)?;
        s.dirty = true;
        Ok(tasks.len())
    }

    pub(in super::super) fn set_auto_cleanup(
        &mut self,
        space: &str,
        on: bool,
        now: u64,
        around: &Around,
    ) -> Result<(), String> {
        let s = self.readable(space)?;
        if s.list.cleanup.off == on {
            // Turned on again, it shows first what it will remove.
            s.list.cleanup = task_list::Cleanup {
                off: !on,
                from: on.then_some(now + GRACE_MS),
            };
            s.dirty = true;
        }
        self.announce(space, now, around)
    }

    /// Finds out whether the person has to see what the first cleanup removes.
    fn announce(&mut self, space: &str, now: u64, around: &Around) -> Result<(), String> {
        let cleanup = self.readable(space)?.list.cleanup;
        let from = cleanup.from.filter(|from| !cleanup.off && now < *from);
        let due = match from {
            Some(at) => !self
                .old_closed(space, at.saturating_sub(KEEP_MS), around)?
                .0
                .is_empty(),
            None => false,
        };
        self.readable(space)?.announced = from.filter(|_| due);
        Ok(())
    }

    /// The automatic cleanup of one Space. Returns how many tasks it removed.
    pub(in super::super) fn clean_up(
        &mut self,
        space: &str,
        now: u64,
        around: &Around,
    ) -> Result<usize, String> {
        let s = self.readable(space)?;
        let cleanup = s.list.cleanup;
        if cleanup.off {
            return Ok(0);
        }
        let Some(from) = cleanup.from else {
            // Without a closed task there is nothing to announce or remove yet.
            if s.archived || s.list.closed_count() > 0 {
                s.list.cleanup.from = Some(now + GRACE_MS);
                s.dirty = true;
            }
            return self.announce(space, now, around).map(|()| 0);
        };
        self.announce(space, now, around)?;
        if now < from {
            return Ok(0);
        }
        let (tasks, _) = self.old_closed(space, now.saturating_sub(KEEP_MS), around)?;
        self.remove(space, &tasks, around)
    }

    /// Whether the automatic cleanup is on, and from when if that is to come.
    pub(in super::super) fn auto_cleanup(&self, space: &str, now: u64) -> (bool, Option<u64>) {
        let cleanup = self
            .spaces
            .get(space)
            .map(|s| s.list.cleanup)
            .unwrap_or_default();
        (!cleanup.off, cleanup.from.filter(|from| now < *from))
    }

    /// What a list reply says about the cleanup of its Space.
    pub(in super::super) fn cleanup_state(&self, space: &str) -> (Option<u64>, u32) {
        self.spaces
            .get(space)
            .map_or((None, 0), |s| (s.announced, s.cleaned))
    }
}

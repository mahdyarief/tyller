//! Removing old finished tasks from the list. Workers, branches, worktrees, pull
//! requests and chat stay.

use super::super::tasks::Around;
use super::*;
use crate::modules::workspace_state::task_list::days;

impl Workers {
    /// The tasks and what a cleanup needs of the rest.
    fn for_cleanup(&mut self) -> (&mut tasks::TaskLists, Around<'_>) {
        let Self {
            tasklists,
            live,
            tasks,
            ..
        } = self;
        let around = Around {
            live,
            history: tasks,
        };
        (tasklists, around)
    }

    /// What a cleanup of tasks finished at least `age` days ago would remove.
    /// `until` and `digest` name exactly this selection.
    pub(super) fn preview_cleanup(&mut self, view: &HostView, age: u32) -> Result<Value, String> {
        may_clean(view)?;
        let space = view.scope.space_id.as_str();
        let now = clock();
        let until = now.saturating_sub(days(age));
        let (lists, around) = self.for_cleanup();
        let (found, digest) = lists.old_closed(space, until, &around)?;
        let (auto, from) = lists.auto_cleanup(space, now);
        let mut reply =
            json!({"count": found.len(), "until": until, "digest": digest, "auto": auto});
        put(&mut reply, "autoFrom", from);
        Ok(reply)
    }

    pub(super) fn apply_cleanup(
        &mut self,
        view: &HostView,
        until: u64,
        digest: &str,
    ) -> Result<Value, String> {
        may_clean(view)?;
        let (lists, around) = self.for_cleanup();
        let removed = lists.remove_closed(&view.scope.space_id, until, digest, &around)?;
        Ok(json!({ "removed": removed }))
    }

    pub(super) fn set_cleanup(&mut self, view: &HostView, on: bool) -> Result<Value, String> {
        may_clean(view)?;
        let space = view.scope.space_id.as_str();
        let now = clock();
        let (lists, around) = self.for_cleanup();
        lists.set_auto_cleanup(space, on, now, &around)?;
        let (auto, from) = lists.auto_cleanup(space, now);
        let mut reply = json!({ "auto": auto });
        put(&mut reply, "autoFrom", from);
        Ok(reply)
    }

    pub(in super::super) fn clean_up(&mut self, space: &str, now: u64) -> Result<usize, String> {
        let (lists, around) = self.for_cleanup();
        lists.clean_up(space, now, &around)
    }

    /// Adds when the first automatic cleanup comes, and how often tasks were
    /// removed since Tyller started.
    pub(in super::super) fn put_cleanup(&self, reply: &mut Value, space: &str) {
        let (at, cleaned) = self.tasklists.cleanup_state(space);
        reply["cleanupAt"] = json!(at);
        reply["cleaned"] = json!(cleaned);
    }
}

/// The right that clearing the finished tasks always needed.
fn may_clean(view: &HostView) -> Result<(), String> {
    if !view.permissions.allows(Permission::Assign) {
        return Err("permission denied".into());
    }
    Ok(())
}

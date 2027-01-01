//! Tasks leave as rows for a file and come back as new planned tasks. The page
//! writes and reads the file; what a row may hold is decided here.

use super::*;
use crate::modules::workspace_state::task_list::{is_old, validate_note, validate_title, MAX_OPEN};
use crate::modules::workspace_state::worker_request::ImportRow;
use std::collections::HashSet;

/// How many tasks one read of an export looks for.
const EXPORT: usize = 500;
/// The rows of one import, valid or not.
pub(super) const MAX_ROWS: usize = 10_000;

impl Workers {
    /// Every task has one number for good, so pages by number hold each once,
    /// also when it moves to the archive meanwhile.
    pub(super) fn export_tasks(
        &self,
        view: &HostView,
        before: Option<u32>,
        closed_until: Option<u64>,
    ) -> Result<Value, String> {
        let space = view.scope.space_id.as_str();
        let wanted = |task: &ListTask, _| {
            closed_until.is_none_or(|until| {
                is_old(task, until) && !task.runs.iter().any(|run| self.live.contains_key(run))
            })
        };
        let (tasks, next) = self.tasklists.walk(space, before, EXPORT, wanted)?;
        let rows: Vec<Value> = tasks
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "title": t.title,
                    "note": t.note,
                    "status": t.status.as_str(),
                    "createdAt": t.created_at,
                    "updatedAt": t.updated_at,
                    "links": t.links,
                })
            })
            .collect();
        let mut reply = json!({ "tasks": rows });
        put(&mut reply, "next", next);
        Ok(reply)
    }

    /// Without `apply` it changes nothing. A task with the same title and note
    /// is not added again, so an import can safely be repeated.
    pub(super) fn import_tasks(
        &mut self,
        view: &HostView,
        rows: &[ImportRow],
        apply: bool,
    ) -> Result<Value, String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        if rows.len() > MAX_ROWS {
            return Err("The file has more than 10,000 tasks for one Space.".into());
        }
        let space = view.scope.space_id.as_str();
        let (known, _) = self.tasklists.walk(space, None, usize::MAX, |_, _| true)?;
        let mut seen: HashSet<(String, String)> = known
            .iter()
            .map(|task| (task.title.trim().to_owned(), task.note.trim().to_owned()))
            .collect();
        let (mut fresh, mut invalid, mut duplicates) = (Vec::new(), Vec::new(), 0);
        for (index, row) in rows.iter().enumerate() {
            let (title, note) = (row.title.trim(), row.note.trim());
            if validate_title(title).is_err() {
                invalid.push(json!({"index": index, "field": "title"}));
            } else if validate_note(note).is_err() {
                invalid.push(json!({"index": index, "field": "note"}));
            } else if seen.insert((title.to_owned(), note.to_owned())) {
                fresh.push((title.to_owned(), note.to_owned()));
            } else {
                duplicates += 1;
            }
        }
        let room = MAX_OPEN.saturating_sub(self.tasklists.open_count(space));
        if apply && !fresh.is_empty() {
            self.tasklists.import(space, &fresh, clock())?;
        }
        Ok(json!({
            "count": fresh.len(),
            "duplicates": duplicates,
            "invalid": invalid,
            "room": room,
        }))
    }
}

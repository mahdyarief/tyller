//! The history of one task, as its owner reads it.

use super::super::coordinator_bot::{Context, TaskActivity, TaskComment};
use super::super::task_list::{self, EntryKind, Task};
use super::*;

/// Saves what the owner says on a task.
pub(in super::super) fn comment_task(
    app: &AppHandle,
    c: &Context,
    ask: &TaskComment,
    prepare: bot::Prepare,
) -> Result<(), String> {
    bot::change_list(app, c, true, "Could not save your comment.", |list, now| {
        let (key, images) = (&ask.request, ask.images.len());
        let task = task_list::comment(list, ask.task, key, &ask.text, images, now)?;
        prepare(&task)?;
        Ok((None, ()))
    })
}

/// Saves what the Coordinator answered. This is the host's own note.
pub(in super::super) fn comment_ended(
    app: &AppHandle,
    c: &Context,
    end: &task_list::Ended,
) -> Result<(), String> {
    bot::change_list(app, c, false, "unavailable", |list, now| {
        task_list::comment_ended(list, end, now);
        Ok((None, ()))
    })
}

/// The caller checked that this person may read the Space.
pub(in super::super) fn task_activity(
    app: &AppHandle,
    c: &Context,
    id: u32,
) -> Result<TaskActivity, String> {
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root)?;
    let registry = app.state::<Mutex<Workers>>();
    let mut host = registry.lock().map_err(|_| "unavailable")?;
    host.ensure_tasklist(&c.space.id, path.clone());
    let task = match host.tasklists.task(&c.space.id, id) {
        Some(task) => task.clone(),
        None => task_list::archived(&path, id)
            .map_err(|_| "unavailable")?
            .ok_or("not_found")?,
    };
    let mut activity = host.activity(&c.space.id, task);
    drop(host);
    activity.link_messages(c);
    Ok(activity)
}

impl Workers {
    fn activity(&self, space: &str, task: Task) -> TaskActivity {
        let mut entries = task.history;
        for entry in entries.iter_mut().filter(|entry| entry.worker.is_none()) {
            let Some(run) = &entry.run else { continue };
            let live = self.live.get(run).filter(|live| live.space == space);
            entry.worker = live.map(|live| live.name.clone()).or_else(|| {
                let mut finished = self.tasks.finished(space).iter();
                Some(finished.find(|past| past.task_id == *run)?.tab_name.clone())
            });
        }
        TaskActivity {
            task: task.id,
            earlier: entries.first().map(|entry| entry.kind) != Some(EntryKind::Created),
            entries,
            sources: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use task_list::{TaskList, WorkerEvent};

    #[test]
    fn a_worker_is_named_from_its_own_space_and_a_lost_start_is_said() {
        let mut host = Workers::default();
        let mut run = super::super::tests::live("s");
        run.name = "oak".into();
        host.live.insert("r1".into(), run);
        let mut list = TaskList::new();
        task_list::create(&mut list, "Export", "", 1).unwrap();
        let started = WorkerEvent::Started { run: "r1".into() };
        task_list::worker_event(&mut list, 1, started, true, 2).unwrap();
        let own = host.activity("s", list.tasks[0].clone());
        assert_eq!(own.entries[1].worker.as_deref(), Some("oak"));
        assert!(!own.earlier);
        let other = host.activity("other", list.tasks[0].clone());
        assert_eq!(other.entries[1].worker, None);
        list.tasks[0].history.remove(0);
        assert!(host.activity("s", list.tasks[0].clone()).earlier);
    }
}

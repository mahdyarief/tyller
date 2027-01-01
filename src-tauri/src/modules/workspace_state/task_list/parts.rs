//! The parts that a worker split off its own task. They are linked by task, not
//! by run: whoever works on the parent task leads them, also after a restart.

use super::*;

impl Task {
    /// The task whose worker split this one off.
    pub fn split_from(&self) -> Option<u32> {
        self.parent_task.filter(|_| self.by_worker)
    }
}

/// 1 for the work of the Coordinator's own workers, one more for each split.
pub fn level(tasks: &[Task], id: u32) -> u32 {
    let mut level = 1;
    let mut at = id;
    // A parent always has a lower number, so this ends.
    while let Some(parent) = find(tasks, at)
        .and_then(Task::split_from)
        .filter(|p| *p < at)
    {
        level += 1;
        at = parent;
    }
    level
}

fn find(tasks: &[Task], id: u32) -> Option<&Task> {
    tasks.iter().find(|t| t.id == id)
}

/// What the worker of this task still has to settle before it can report done.
/// The owner put the others aside.
pub fn open_parts(tasks: &[Task], id: u32) -> impl Iterator<Item = &Task> {
    tasks
        .iter()
        .filter(move |t| t.split_from() == Some(id) && !t.status.is_closed() && !t.backlog())
}

/// The parts whose parent task is still open.
pub(super) fn with_open_parent(list: &TaskList) -> Vec<u32> {
    let open = |id| list.task(id).is_some_and(|t| !t.status.is_closed());
    let required: std::collections::HashSet<_> = list
        .tasks
        .iter()
        .filter(|t| !t.status.is_closed())
        .filter_map(|t| t.flow.as_ref()?.combined.as_ref())
        .flat_map(|data| data.parts())
        .collect();
    list.tasks
        .iter()
        .filter(|t| t.split_from().is_some_and(open) || required.contains(&t.id))
        .map(|t| t.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> TaskList {
        let mut list = TaskList::new();
        for (title, parent, by_worker) in [
            ("Export", None, false),
            ("Rows", Some(1), true),
            ("Header", Some(2), true),
            ("Step of the Coordinator", Some(1), false),
        ] {
            let id = create(&mut list, title, "", 1).unwrap().id;
            let task = list.tasks.iter_mut().find(|t| t.id == id).unwrap();
            (task.parent_task, task.by_worker) = (parent, by_worker);
        }
        list
    }

    #[test]
    fn only_a_split_by_a_worker_goes_one_level_deeper() {
        let mut list = list();
        let levels: Vec<_> = (1..=4).map(|id| level(&list.tasks, id)).collect();
        assert_eq!(levels, [1, 2, 3, 1]);
        // A damaged file cannot make this run for ever.
        list.tasks[0].parent_task = Some(3);
        list.tasks[0].by_worker = true;
        assert_eq!(level(&list.tasks, 3), 3);
    }

    #[test]
    fn a_part_that_is_closed_or_put_aside_holds_nobody_up() {
        let mut list = list();
        let open = |list: &TaskList| open_parts(&list.tasks, 1).map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(open(&list), [2]);
        list.tasks[1].set_by = SetBy::Person;
        assert_eq!(open(&list), [0; 0], "the owner declined it");
        list.tasks[1].set_by = SetBy::Agent;
        list.tasks[1].status = Status::Canceled;
        assert_eq!(open(&list), [0; 0]);
    }

    #[test]
    fn a_restart_asks_once_for_a_task_and_its_parts() {
        let mut list = list();
        for (id, run) in [(1, "a"), (2, "b"), (3, "c")] {
            let run = String::from(run);
            worker_event(&mut list, id, WorkerEvent::Started { run }, true, 2).unwrap();
        }
        assert_eq!(after_restart(&mut list, &[], false, 3), 3);
        let asked: Vec<_> = list.tasks.iter().map(Task::pending).collect();
        assert_eq!(asked, [true, false, false, false]);
        assert_eq!(list.tasks[1].status, Status::Waiting);
        assert_eq!(after_restart(&mut list, &[], false, 4), 0);
        // Without its parent a part is ordinary work again.
        let mut alone = self::list();
        alone.tasks[0].status = Status::Canceled;
        let run = String::from("b");
        worker_event(&mut alone, 2, WorkerEvent::Started { run }, true, 2).unwrap();
        after_restart(&mut alone, &[], false, 3);
        assert!(alone.tasks[1].pending());
    }
}

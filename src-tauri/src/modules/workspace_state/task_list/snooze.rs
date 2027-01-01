//! A task that the owner does not want to be asked about for a while. Its work
//! goes on, and any later entry of its history ends the snooze.

use super::*;

const MAX_AHEAD: u64 = 366 * 86_400_000;

impl Task {
    /// Until when it is snoozed, if it still is.
    pub fn snoozed(&self, now: u64) -> Option<u64> {
        self.snoozed.filter(|until| *until > now)
    }
}

/// `None` ends it. The revision stays, as nothing about the work changed, but a
/// change that the person has not seen refuses it.
pub fn snooze(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    until: Option<u64>,
    now: u64,
) -> Result<(), &'static str> {
    let task = list.tasks.iter_mut().find(|task| task.id == id);
    let task = task.ok_or("not_found")?;
    if task.revision != revision {
        return Err("stale_context");
    }
    if task.status.is_closed() {
        return Err("task_closed");
    }
    if until.is_some_and(|until| until <= now || until > now + MAX_AHEAD) {
        return Err("invalid_params");
    }
    task.snoozed = until;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400_000;

    fn snoozed() -> TaskList {
        let mut list = TaskList::new();
        create(&mut list, "Export", "", 1).unwrap();
        snooze(&mut list, 1, 1, Some(DAY), 2).unwrap();
        list
    }

    #[test]
    fn it_ends_by_time_by_hand_and_by_anything_that_happens() {
        let list = snoozed();
        assert_eq!(list.tasks[0].snoozed(DAY - 1), Some(DAY));
        assert_eq!(list.tasks[0].snoozed(DAY), None);
        assert_eq!(list.tasks[0].revision, 1);

        let mut hand = list.clone();
        snooze(&mut hand, 1, 1, None, 3).unwrap();
        assert_eq!(hand.tasks[0].snoozed(3), None);

        let mut said = list.clone();
        comment(&mut said, 1, "a", "Use CSV", 0, 3).unwrap();
        assert_eq!(said.tasks[0].snoozed(3), None);

        let mut moved = list.clone();
        let change = Change {
            status: Some(Status::NeedsYou),
            note: Some("Which?".into()),
            ..Default::default()
        };
        agent_update(&mut moved, 1, 1, change, WorkerView::default(), 3).unwrap();
        assert_eq!(moved.tasks[0].snoozed(3), None);
    }

    #[test]
    fn a_changed_or_closed_task_and_a_wrong_time_are_refused() {
        let mut list = snoozed();
        let mut set = |revision, until| snooze(&mut list, 1, revision, until, 2 * DAY);
        assert_eq!(set(2, Some(3 * DAY)), Err("stale_context"));
        assert_eq!(set(1, Some(2 * DAY)), Err("invalid_params"));
        assert_eq!(set(1, Some(369 * DAY)), Err("invalid_params"));
        assert_eq!(set(1, Some(368 * DAY)), Ok(()));
        list.tasks[0].status = Status::Done;
        assert_eq!(snooze(&mut list, 1, 1, None, 3), Err("task_closed"));
        assert_eq!(snooze(&mut list, 9, 1, None, 3), Err("not_found"));
    }
}

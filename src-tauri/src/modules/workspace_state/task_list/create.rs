//! New tasks: by an agent, by the person.

use super::*;

pub fn create(list: &mut TaskList, title: &str, note: &str, now: u64) -> Result<Task, TaskError> {
    create_with_criteria(list, title, note, "", now)
}

/// A task the person adds to the backlog.
pub fn person_create(
    list: &mut TaskList,
    title: &str,
    note: &str,
    now: u64,
) -> Result<Task, TaskError> {
    add(list, title, note, "", SetBy::Person, now)
}

pub fn create_with_criteria(
    list: &mut TaskList,
    title: &str,
    note: &str,
    criteria: &str,
    now: u64,
) -> Result<Task, TaskError> {
    add(list, title, note, criteria, SetBy::Agent, now)
}

fn add(
    list: &mut TaskList,
    title: &str,
    note: &str,
    criteria: &str,
    set_by: SetBy,
    now: u64,
) -> Result<Task, TaskError> {
    validate_title(title)?;
    validate_note(note)?;
    let done_means = text::criteria_value(criteria)?;
    if list.open_count() >= MAX_OPEN {
        return Err(TaskError::new("queue_full", "close tasks first"));
    }
    let previous = list.next_id;
    let id = next_id(list);
    let task = Task {
        id,
        title: title.to_owned(),
        status: Status::Planned,
        note: note.to_owned(),
        done_means,
        runs: Vec::new(),
        set_by,
        revision: 1,
        person_revision: u64::from(set_by == SetBy::Person),
        created_at: now,
        updated_at: now,
        reported_run: None,
        proposed: false,
        parent_task: None,
        decision: None,
        checked: false,
    };
    store::insert(list, task.clone(), previous)?;
    Ok(task)
}

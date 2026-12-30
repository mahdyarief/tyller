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

/// Adds all of them or none.
pub fn person_import(
    list: &mut TaskList,
    rows: &[(String, String)],
    now: u64,
) -> Result<(), TaskError> {
    let mut candidate = list.clone();
    for (title, note) in rows {
        let task = build(&mut candidate, title, note, "", SetBy::Person, now)?;
        candidate.tasks.push(task);
    }
    encode_list(&candidate)?;
    *list = candidate;
    Ok(())
}

fn add(
    list: &mut TaskList,
    title: &str,
    note: &str,
    criteria: &str,
    set_by: SetBy,
    now: u64,
) -> Result<Task, TaskError> {
    let previous = list.next_id;
    let task = build(list, title, note, criteria, set_by, now)?;
    store::insert(list, task.clone(), previous)?;
    Ok(task)
}

/// A new task with the next number, not in the list yet.
fn build(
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
    let id = next_id(list);
    Ok(history::born(Task {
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
        by_worker: false,
        decision: None,
        checked: false,
        links: Vec::new(),
        branch: None,
        history: Vec::new(),
        prior_updates: Vec::new(),
        snoozed: None,
        flow: None,
    }))
}

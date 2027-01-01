use super::*;
use crate::modules::workspace_state::coordinator_bot::TaskAnswer;

pub fn respond(list: &mut TaskList, ask: &TaskAnswer, now: u64) -> Result<Task, String> {
    let (id, revision, text, close) = (ask.task, ask.revision, ask.text.as_str(), ask.close);
    let stale =
        "This question has changed or was already answered. Check Tasks for the latest question.";
    let index = lookup(list, id).map_err(|_| stale)?;
    let mut task = list.tasks[index].clone();
    if !task.pending() || task.revision < revision {
        return Err(stale.into());
    }
    let d = task.decision.as_mut().ok_or(stale)?;
    if !d.questions.is_empty() {
        if d.respond_part(ask)? {
            task.status = Status::InProgress;
        }
        return save(list, index, task, now, 0);
    }
    if ask.part.is_some() || task.revision != revision {
        return Err(stale.into());
    }
    if close && !(d.confirm || d.next.is_some())
        || !close && (text.trim().is_empty() || text.len() > 2048)
    {
        return Err("Enter an answer of up to 2048 bytes.".into());
    }
    d.closed = close;
    d.answer = Some(match close {
        true if d.next.is_some() => NO_FOLLOW_UP.into(),
        true => "Yes, close it".into(),
        false => text.trim().into(),
    });
    // A picked step turns this question into the task for exactly that work.
    let picked = d
        .answer
        .clone()
        .filter(|a| d.choices.contains(a) && a != NO_FOLLOW_UP);
    if let (Some(from), Some(step)) = (d.next, picked) {
        task.done_means = Some(format!("Follow-up to #{from}: {step}"));
        task.title = step;
    }
    flow::answered(&mut task, ask)?;
    task.status = if close {
        Status::Done
    } else {
        idle::answered(task.decision.as_ref())
    };
    save(list, index, task, now, ask.images.len())
}

fn save(
    list: &mut TaskList,
    index: usize,
    mut task: Task,
    now: u64,
    images: usize,
) -> Result<Task, String> {
    task.set_by = SetBy::Person;
    task.revision = task.revision.checked_add(1).ok_or("stale_context")?;
    task.person_revision = task.person_revision.saturating_add(1);
    task.updated_at = now;
    store::replace_with_images(list, index, task, images)
        .map(|u| u.task)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
pub fn answer(
    list: &mut TaskList,
    task: u32,
    revision: u64,
    text: &str,
    close: bool,
    now: u64,
) -> Result<Task, String> {
    respond(
        list,
        &TaskAnswer {
            task,
            revision,
            text: text.into(),
            close,
            ..Default::default()
        },
        now,
    )
}

#[cfg(test)]
pub fn approve_plan(
    list: &mut TaskList,
    task: u32,
    revision: u64,
    now: u64,
) -> Result<Task, String> {
    let d = list.task(task).unwrap().decision.as_ref().unwrap();
    let ask = TaskAnswer {
        task,
        revision,
        text: "Start with this plan".into(),
        approve_plan_revision: Some(d.revision),
        ..Default::default()
    };
    respond(list, &ask, now)
}

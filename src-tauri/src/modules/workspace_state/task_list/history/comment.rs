//! What the owner says on a task, and what the Coordinator answers there.

use super::*;

/// The chat keeps the whole text.
const MAX_TALK: usize = 1500;

/// Adds a comment of the owner to an open task. It is no decision: status, note
/// and revision stay. The same `key` is the same comment.
pub fn comment(
    list: &mut TaskList,
    id: u32,
    key: &str,
    text: &str,
    images: usize,
    now: u64,
) -> Result<Task, String> {
    let task = list.tasks.iter_mut().find(|task| task.id == id);
    let task = task.ok_or("not_found")?;
    let known =
        |entry: &Entry| entry.kind == EntryKind::Comment && entry.key.as_deref() == Some(key);
    if !task.history.iter().any(known) {
        if task.status.is_closed() {
            return Err("task_closed".into());
        }
        task.push(Entry {
            key: Some(key.to_owned()),
            images: (images > 0).then_some(images as u32),
            ..Entry::new(EntryKind::Comment, SetBy::Person, now, &cut(text, MAX_TALK))
        });
    }
    Ok(task.clone())
}

/// How the turn of a comment ended, and what it answered.
pub struct Ended<'a> {
    pub task: u32,
    pub key: &'a str,
    pub state: &'a str,
    pub reply: &'a str,
}

impl<'a> Ended<'a> {
    /// The turn could not start.
    pub fn silent(task: u32, key: &'a str) -> Self {
        Self {
            task,
            key,
            state: "failed",
            reply: "",
        }
    }
}

/// A turn that goes on later replaces what an interruption left here. The task
/// may be closed by then.
pub fn comment_ended(list: &mut TaskList, end: &Ended, now: u64) {
    let Some(task) = list.tasks.iter_mut().find(|task| task.id == end.task) else {
        return;
    };
    let own = |entry: &&mut Entry| {
        matches!(entry.kind, EntryKind::Comment | EntryKind::Reply)
            && entry.key.as_deref() == Some(end.key)
    };
    let Some(asked) = task.history.iter_mut().find(own) else {
        return;
    };
    asked.outcome = Some(end.state.to_owned());
    if end.reply.trim().is_empty() {
        return;
    }
    let text = cut(end.reply, MAX_TALK);
    let last = task.history.iter_mut().filter(own).last();
    match last.filter(|entry| entry.kind == EntryKind::Reply) {
        Some(entry) => entry.text = text,
        None => task.push(Entry {
            key: Some(end.key.to_owned()),
            ..Entry::new(EntryKind::Reply, SetBy::Agent, now, &text)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end<'a>(state: &'a str, reply: &'a str) -> Ended<'a> {
        Ended {
            task: 1,
            key: "a",
            state,
            reply,
        }
    }

    #[test]
    fn a_comment_is_kept_once_and_changes_no_state() {
        let mut list = TaskList::new();
        let before = create(&mut list, "Export", "", 1).unwrap();
        let task = comment(&mut list, 1, "a", "Use CSV", 2, 5).unwrap();
        assert_eq!(comment(&mut list, 1, "a", "Use CSV", 2, 6).unwrap(), task);
        assert_eq!(
            (task.status, task.revision, task.updated_at, task.activity()),
            (before.status, before.revision, before.updated_at, 2)
        );
        let entry = &task.history[1];
        assert_eq!((entry.by, entry.images), (SetBy::Person, Some(2)));
        assert_eq!(
            comment(&mut list, 9, "a", "x", 0, 6).unwrap_err(),
            "not_found"
        );
        list.tasks[0].status = Status::Done;
        assert_eq!(
            comment(&mut list, 1, "b", "x", 0, 6).unwrap_err(),
            "task_closed"
        );
        assert_eq!(
            comment(&mut list, 1, "a", "Use CSV", 2, 6)
                .unwrap()
                .activity(),
            2
        );
    }

    #[test]
    fn one_comment_has_one_reply_also_after_an_interruption_or_a_closing() {
        let mut list = TaskList::new();
        create(&mut list, "Export", "", 1).unwrap();
        comment(&mut list, 1, "a", "Use CSV", 0, 2).unwrap();
        comment_ended(&mut list, &end("interrupted", ""), 3);
        assert_eq!(
            list.tasks[0].history[1].outcome.as_deref(),
            Some("interrupted")
        );
        assert_eq!(list.tasks[0].activity(), 2);
        list.tasks[0].status = Status::Done;
        comment_ended(&mut list, &end("answered", "Done"), 4);
        comment_ended(&mut list, &end("answered", &"y".repeat(5000)), 5);
        let history = &list.tasks[0].history;
        assert_eq!(history.len(), 3);
        assert_eq!(
            (history[2].kind, history[2].by),
            (EntryKind::Reply, SetBy::Agent)
        );
        assert_eq!(history[2].text.chars().count(), MAX_TALK);
        assert_eq!(history[1].outcome.as_deref(), Some("answered"));
    }
}

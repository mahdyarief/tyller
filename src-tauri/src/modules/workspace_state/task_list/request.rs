//! What a chat request leaves in the list when its turn ended without a task.
//! A request that names a task stays on that task, open or closed.

use super::*;

/// What the owner closed stays closed. Only an answer of the owner goes on there.
const CLOSED: &str = "You closed this task. What should happen with your new request?";
const WHICH: &str = "Your request names more than one task. Which one is it about?";
const NONE: &str = "None of these, it is new work";

impl Default for TaskList {
    fn default() -> Self {
        Self::new()
    }
}

/// Turn IDs are assigned by the journal. Persist the binding in the same
/// task-list write, even when the task moves to the archive later.
pub fn record_request(
    list: &mut TaskList,
    request: &str,
    (activation, turn): (u64, &str),
    now: u64,
    named: &[u64],
) -> Result<u32, String> {
    if turn.is_empty() || turn.len() > 128 {
        return Err("invalid_request".into());
    }
    let key = format!("{activation}/{turn}");
    if let Some(id) = list.turns.get(&key) {
        return Ok(*id);
    }
    let mut staged = list.clone();
    let id = attach(&mut staged, request, &format!("request/{key}"), now, named)?;
    staged.turns.insert(key, id);
    *list = staged;
    Ok(id)
}

fn attach(
    list: &mut TaskList,
    request: &str,
    key: &str,
    now: u64,
    named: &[u64],
) -> Result<u32, String> {
    let named: Vec<&Task> = list
        .tasks
        .iter()
        .filter(|t| named.contains(&t.id.into()))
        .collect();
    let choices: Vec<String> = named
        .iter()
        .take(3)
        .map(|t| text::one_line(&format!("#{} {}", t.id, t.title), MAX_TITLE))
        .collect();
    if let [task] = named[..] {
        let id = task.id;
        return go_on(list, id, request, key, now).map_err(|e| e.code.to_owned());
    }
    let first = request.trim().lines().next().unwrap_or_default();
    let title = text::one_line(first, MAX_TITLE);
    let note = text::one_line(request, MAX_NOTE);
    let asks = !choices.is_empty();
    let note = if note == title && !asks { "" } else { &note };
    let task = create(list, &title, note, now).map_err(|e| e.code)?;
    let change = Change {
        status: Some(if asks {
            Status::NeedsYou
        } else {
            Status::Waiting
        }),
        ask: asks.then(|| Decision {
            questions: Vec::new(),
            revision: task.revision.saturating_add(1),
            question: WHICH.into(),
            recommended: None,
            choices: choices.into_iter().chain([NONE.into()]).collect(),
            confirm: false,
            answer: None,
            closed: false,
            next: None,
        }),
        ..Default::default()
    };
    let worker = WorkerView::default();
    agent_update(list, task.id, task.revision, change, worker, now).map_err(|e| e.code)?;
    Ok(task.id)
}

/// Puts the owner's words on the task and gives it back to the Coordinator.
fn go_on(
    list: &mut TaskList,
    id: u32,
    request: &str,
    key: &str,
    now: u64,
) -> Result<u32, TaskError> {
    let task = list.tasks[lookup(list, id)?].clone();
    if task.history.iter().any(|e| e.key.as_deref() == Some(key)) {
        return Ok(id);
    }
    if task.closed_by_person() {
        if let Some(open) = follow_up(&list.tasks, id) {
            return go_on(list, open, request, key, now);
        }
        let next = NextSteps {
            choices: vec![text::one_line(request, MAX_TITLE), NO_FOLLOW_UP.into()],
            why: text::one_line(request, MAX_NOTE),
        };
        return link_next(list, &task, CLOSED, next, now).map(|t| t.id);
    }
    // The words are newer than a wait or a plan.
    if task.status.is_closed() || task.status == Status::Planned || task.waits_outside() {
        let change = Change {
            status: Some(Status::InProgress),
            ..Default::default()
        };
        agent_update(list, id, task.revision, change, WorkerView::default(), now)?;
    }
    let _ = comment(list, id, key, request, 0, now);
    let index = lookup(list, id)?;
    let task = &mut list.tasks[index];
    if let Some(said) = task.history.last_mut() {
        // Its reply is in the chat.
        said.outcome = Some("answered".into());
    }
    if !task.pending() {
        task.remember_update(task.updated_at);
        task.revision = task.revision.saturating_add(1);
        task.person_revision = task.person_revision.saturating_add(1);
        task.updated_at = now;
    }
    Ok(id)
}

/// The open task that already goes on after a closed one.
pub(super) fn follow_up(tasks: &[Task], id: u32) -> Option<u32> {
    let after = |t: &&Task| t.decision.as_ref().and_then(|d| d.next) == Some(id);
    let open = tasks.iter().filter(|t| !t.status.is_closed());
    open.rev().find(after).map(|t| t.id)
}

impl Task {
    pub fn closed_by_person(&self) -> bool {
        self.status.is_closed() && self.set_by == SetBy::Person
    }

    /// What its newest worker last reported.
    pub fn last_report(&self) -> Option<&str> {
        let current = self.current_run();
        let own = |e: &&Entry| e.kind == EntryKind::Report && e.run.as_ref() == current;
        let newest = self.history.iter().rev().find(own);
        newest.map(|e| e.text.as_str())
    }

    /// What the owner last said on it, while the Coordinator has written nothing since.
    pub fn owner_said(&self) -> Option<&str> {
        let newest = self.history.iter().rev();
        let mut said = newest.take_while(|e| e.by != SetBy::Agent);
        said.find(|e| {
            e.by == SetBy::Person && matches!(e.kind, EntryKind::Comment | EntryKind::Answer)
        })
        .map(|e| e.text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = "verify #1 and close it";

    fn list(status: Status, by: SetBy) -> TaskList {
        let mut list = TaskList::new();
        create(&mut list, "Export", "Rows are complete", 1).unwrap();
        let task = &mut list.tasks[0];
        (task.status, task.set_by) = (status, by);
        list
    }

    fn say(list: &mut TaskList, named: &[u64]) -> u32 {
        record_request(list, SAID, (1, &format!("turn-{named:?}")), 11, named).unwrap()
    }

    #[test]
    fn a_named_task_keeps_its_history_and_gets_the_words_once() {
        use Status::*;
        for (status, by, expected) in [
            (Planned, SetBy::Person, InProgress),
            (InProgress, SetBy::Agent, InProgress),
            (Waiting, SetBy::Agent, InProgress),
            (Waiting, SetBy::Tyller, Waiting),
            (Done, SetBy::Agent, InProgress),
            (Done, SetBy::Tyller, InProgress),
            (Canceled, SetBy::Agent, InProgress),
        ] {
            let mut list = list(status, by);
            let before = list.tasks[0].clone();
            assert_eq!(say(&mut list, &[1]), 1);
            let after = list.clone();
            assert_eq!(say(&mut list, &[1]), 1);
            assert_eq!(list, after, "a retry or a restart says it once");
            let task = &list.tasks[0];
            assert_eq!((list.tasks.len(), task.status), (1, expected), "{status:?}");
            assert_eq!(task.owner_said(), Some(SAID));
            assert_eq!(task.history[..before.history.len()], before.history[..]);
            assert!(task.revision > before.revision && task.person_revision == 1);
            assert!(task.accepted() && !task.waits_outside());
        }
    }

    #[test]
    fn what_the_owner_closed_stays_closed_and_leads_to_one_linked_question() {
        for status in [Status::Done, Status::Canceled] {
            let mut list = list(status, SetBy::Person);
            let closed = list.tasks[0].clone();
            assert_eq!(say(&mut list, &[1]), 2);
            assert_eq!(say(&mut list, &[1]), 2);
            assert_eq!((list.tasks.len(), &list.tasks[0]), (2, &closed));
            let asked = list.tasks[1].clone();
            let d = asked.decision.clone().unwrap();
            assert!(asked.pending() && d.next == Some(1) && d.question == CLOSED);
            assert_eq!(d.choices, [SAID, NO_FOLLOW_UP]);
            let task = answer(&mut list, 2, asked.revision, SAID, false, 12).unwrap();
            assert_eq!(
                (task.title.as_str(), task.status),
                (SAID, Status::InProgress)
            );
            // The same number again means the work that goes on.
            assert_eq!(
                record_request(&mut list, SAID, (1, "again"), 21, &[1]),
                Ok(2)
            );
            assert_eq!((list.tasks.len(), &list.tasks[0]), (2, &closed));
        }
    }

    #[test]
    fn an_open_question_stays_open_and_two_numbers_ask_which() {
        let mut list = list(Status::InProgress, SetBy::Agent);
        ask_idle(&mut list, 1, 1, "How should it go on?", 2).unwrap();
        let (revision, decision) = (list.tasks[0].revision, list.tasks[0].decision.clone());
        assert_eq!(say(&mut list, &[1]), 1);
        let task = &list.tasks[0];
        assert!(task.pending() && task.owner_said() == Some(SAID));
        assert_eq!((task.revision, &task.decision), (revision, &decision));

        create(&mut list, "Import", "", 3).unwrap();
        assert_eq!(say(&mut list, &[1, 2]), 3);
        assert_eq!(say(&mut list, &[1, 2]), 3);
        let asked = &list.tasks[2];
        assert!(asked.pending() && list.tasks.len() == 3);
        let choices = &asked.decision.as_ref().unwrap().choices;
        assert_eq!(choices, &["#1 Export", "#2 Import", NONE]);
        // A number that no task has names nothing.
        assert_eq!(
            record_request(&mut list, "fix #99", (1, "unknown"), 31, &[99]),
            Ok(4)
        );
    }

    #[test]
    fn a_full_list_still_takes_a_request_about_a_task_in_it() {
        let mut list = list(Status::Waiting, SetBy::Agent);
        for i in 1..MAX_OPEN {
            create(&mut list, &format!("Task {i}"), "", 1).unwrap();
        }
        assert_eq!(say(&mut list, &[1]), 1);
        assert_eq!(list.tasks[0].owner_said(), Some(SAID));
        let new = record_request(&mut list, "fix it", (1, "new"), 11, &[]);
        assert_eq!(new.unwrap_err(), "queue_full");
        assert_eq!(list.tasks.len(), MAX_OPEN);
    }
}

#[test]
fn request_tracking_parallel_retries_and_activation_are_independent() {
    let list = std::sync::Mutex::new(TaskList::new());
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let mut tasks = list.lock().unwrap();
                assert_eq!(
                    record_request(&mut tasks, "Fix export", (1, "a"), 1, &[]),
                    Ok(1)
                );
            });
        }
    });
    let mut list = list.into_inner().unwrap();
    assert_eq!(list.tasks.len(), 1);
    assert_eq!(
        record_request(&mut list, "Fix export", (2, "a"), 1, &[]),
        Ok(2)
    );
    let mut other = TaskList::new();
    assert_eq!(
        record_request(&mut other, "Fix import", (2, "a"), 1, &[]),
        Ok(1)
    );
    let mut legacy = serde_json::to_value(other).unwrap();
    legacy.as_object_mut().unwrap().remove("turns");
    let mut old = serde_json::from_value(legacy).unwrap();
    assert_eq!(
        record_request(&mut old, "Fix import", (2, "a"), 1, &[]),
        Ok(2)
    );
}

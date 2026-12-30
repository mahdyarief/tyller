//! What has to hold before an agent closes a task as done, on every path. The
//! host checks facts. Whether the evidence is enough is for the reviewer.

use super::*;

/// The parts of a task that still have to be done. The owner put the others aside.
pub(super) fn open_steps(list: &TaskList, id: u32) -> impl Iterator<Item = u32> + '_ {
    let steps = list.tasks.iter().filter(move |t| t.parent_task == Some(id));
    let open = steps.filter(|t| !t.status.is_closed() && !t.backlog());
    open.map(|t| t.id)
}

pub fn check(list: &TaskList, task: &Task, change: &Change) -> Result<(), TaskError> {
    let refuse = |code, message: &str| Err(TaskError::new(code, message).current(task));
    if task.pending() && !task.asks_host() {
        return refuse("owner_answer_pending", "the owner has not answered yet");
    }
    let new = change.done_means.as_deref().map(str::trim);
    if new.is_some_and(|new| task.done_means.as_deref().is_some_and(|old| old != new)) {
        return refuse("criteria_changed", "Nothing was saved. A result is judged by the criteria that stood before. Send done without doneMeans, or change the criteria first and check the result against them");
    }
    let open: Vec<String> = open_steps(list, task.id)
        .map(|id| format!("#{id}"))
        .collect();
    if !open.is_empty() {
        let text = format!(
            "Nothing was saved. Task #{} still has open parts: {}. Finish or cancel them first",
            task.id,
            open.join(", ")
        );
        return refuse("steps_open", &text);
    }
    let flow = change.flow.as_ref().or(task.flow.as_ref());
    if let Some(saved) = task.flow.as_ref().and_then(|f| f.combined.as_ref()) {
        if !change
            .candidate
            .as_ref()
            .is_some_and(|v| v.matches(task.id, task.revision))
            || flow.and_then(|f| f.combined.as_ref()) != Some(saved)
        {
            return refuse("candidate_required","Use task_update done on the parent after fresh Review and Test on the combined checkout.");
        }
    }
    flow.map_or(Ok(()), |flow| flow::check(task, flow))
}

impl flow::Flow {
    /// A task predating test policies may still close with a note on retry.
    pub fn lacks_summary(&self, task: &Task) -> bool {
        if self.test_policy.is_some() {
            return false;
        }
        let refused = flow::check(task, self);
        self.summary.is_none() && refused.is_err_and(|e| e.message.ends_with(flow::SUMMARY))
    }

    /// The Coordinator was asked for the summary and still sent only a note. The work
    /// is done, so it closes with that, and says what nobody told.
    pub fn close_with_note(&mut self, note: &str) {
        let parts = self.plan.as_ref().map_or(1, |plan| plan.parts.len());
        self.summary = Some(flow::Summary {
            done: note.to_owned(),
            parts: vec!["No separate result was given.".into(); parts],
            files: vec![],
            passed: 0,
            total: 0,
            unchecked: "The Coordinator gave no test numbers and no list of files.".into(),
            tested_by: self.tester().map(str::to_owned),
            test_outcome: Some(flow::TestOutcome::Untested),
        });
    }
}

impl Change {
    /// Editing a closed summary must pass the same checks as sending Done.
    pub(super) fn confirms_done(&self, old: &Task) -> bool {
        self.status == Some(Status::Done)
            || self.status.is_none() && old.status == Status::Done && self.flow.is_some()
    }

    /// A terminal Coordinator closes with a note too, unless the worker reported.
    pub fn names_result(&self, old: &Task) -> Result<(), String> {
        let note = self.note.as_deref().unwrap_or(&old.note);
        if self.status == Some(Status::Done) && note.trim().is_empty() && !old.reported() {
            return Err("note_required: say in note what was checked".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAN: WorkerView = WorkerView {
        running: true,
        reported_done: false,
    };

    fn list() -> TaskList {
        let mut list = TaskList::new();
        create_with_criteria(&mut list, "Export", "", "The file opens", 1).unwrap();
        list
    }
    fn close(list: &mut TaskList, change: Change, worker: WorkerView) -> Result<Update, TaskError> {
        let revision = list.tasks[0].revision;
        agent_update(list, 1, revision, change, worker, 5)
    }
    fn done() -> Change {
        Change {
            status: Some(Status::Done),
            note: Some("Opened the file".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_replacement_that_still_works_keeps_its_task_open() {
        let mut list = list();
        for run in ["old", "new"] {
            let run = String::from(run);
            worker_event(&mut list, 1, WorkerEvent::Started { run }, true, 2).unwrap();
        }
        // The first worker reports late. The newest one decides.
        let run = String::from("old");
        worker_event(&mut list, 1, WorkerEvent::ReportedDone { run }, false, 3).unwrap();
        assert_eq!(list.tasks[0].status, Status::InProgress);
        assert_eq!(
            close(&mut list, done(), RAN).unwrap_err().code,
            "worker_running"
        );
        let reported = WorkerView {
            reported_done: true,
            ..RAN
        };
        assert!(close(&mut list, done(), reported).unwrap().changed);
    }

    #[test]
    fn an_open_question_or_part_and_other_criteria_keep_it_open() {
        let mut list = list();
        let args = serde_json::json!({"task":1,"context":"Two formats","question":"Which one?","choices":["PDF","CSV"]});
        ask_owner(&mut list, &args, Default::default(), 2).unwrap();
        let error = close(&mut list, done(), Default::default()).unwrap_err();
        assert_eq!(error.code, "owner_answer_pending");
        let revision = list.tasks[0].revision;
        answer(&mut list, 1, revision, "CSV", false, 3).unwrap();

        let easier = Change {
            done_means: Some("A file exists".into()),
            ..done()
        };
        let error = close(&mut list, easier, Default::default()).unwrap_err();
        assert_eq!(error.code, "criteria_changed");
        // The owner changed them after the result was read.
        let read = list.tasks[0].revision;
        let harder = Change {
            done_means: Some("The file opens in Excel".into()),
            ..Default::default()
        };
        person_update(&mut list, 1, read, harder, 4).unwrap();
        let stale = agent_update(&mut list, 1, read, done(), Default::default(), 5);
        assert_eq!(stale.unwrap_err().code, "stale_context");

        create(&mut list, "Header row", "", 4).unwrap();
        list.tasks[1].parent_task = Some(1);
        let error = close(&mut list, done(), Default::default()).unwrap_err();
        assert!(error.code == "steps_open" && error.message.contains("#2"));
        // The report of a worker alone does not close it either.
        let run = String::from("r");
        for event in [
            WorkerEvent::Started { run: run.clone() },
            WorkerEvent::ReportedDone { run },
        ] {
            worker_event(&mut list, 1, event, false, 5).unwrap();
        }
        assert_eq!(list.tasks[0].status, Status::Waiting);
        list.tasks[1].status = Status::Canceled;
        assert!(
            close(&mut list, done(), Default::default())
                .unwrap()
                .changed
        );
    }

    #[test]
    fn dropping_a_task_needs_no_result() {
        let mut list = list();
        create(&mut list, "Header row", "", 4).unwrap();
        list.tasks[1].parent_task = Some(1);
        let drop = Change {
            status: Some(Status::Canceled),
            ..Default::default()
        };
        assert!(close(&mut list, drop, Default::default()).unwrap().changed);
        assert_eq!(list.tasks[0].status, Status::Canceled);
    }

    #[test]
    fn what_needs_the_owner_always_has_a_question() {
        let mut list = list();
        let mut change = Change {
            status: Some(Status::NeedsYou),
            note: Some("Worker disconnected".into()),
            ..Default::default()
        };
        let none = serde_json::json!({});
        let error = change.coordinator(&list.tasks[0], &none).unwrap_err();
        assert!(error.starts_with("question_missing:"));
        // Left by an earlier version: the Coordinator goes on with its own task
        // and the owner gets something to decide about any other.
        for (mine, expected) in [(true, Status::Waiting), (false, Status::NeedsYou)] {
            list = TaskList::new();
            if mine {
                create(&mut list, "Export", "", 1).unwrap();
            } else {
                person_create(&mut list, "Export", "", 1).unwrap();
            }
            let task = &mut list.tasks[0];
            (task.status, task.set_by) = (Status::NeedsYou, SetBy::Tyller);
            task.note = "Worker disconnected".into();
            assert_eq!(after_restart(&mut list, &[], false, 3), 1);
            assert_eq!(after_restart(&mut list, &[], false, 4), 0);
            let task = &list.tasks[0];
            assert_eq!((task.status, task.pending()), (expected, !mine));
        }
    }
}

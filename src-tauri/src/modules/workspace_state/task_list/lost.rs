//! Work that stopped with Tyller. The Coordinator goes on with it by itself. Only
//! when it cannot does the owner get one question.

use super::*;

/// The card shows it as waiting, not as something for the owner.
pub const LOST_NOTE: &str =
    "Tyller restarted and this work stopped. The Coordinator checks what is done and goes on.";
/// Begins the host's own words in the event of a worker that a restart ended.
pub const LOST_EVENT: &str = "Tyller restarted and lost this worker.";
const QUESTION: &str = "This work stopped when Tyller restarted. How should it go on?";
const CHOICES: [&str; 3] = [
    "Check what is done, then continue",
    "Start again",
    "Close it as it is",
];
/// What earlier versions wrote on such a task. It told the owner to look at a
/// terminal and asked nothing.
const OLD: [&str; 7] = [
    "Worker disconnected. Check the terminal before restarting the task.",
    "Worker tab unavailable. Check the task history before starting another worker.",
    "Worker terminal reconnected. Check its progress in the tab.",
    "Could not reach the worker terminal. Retry connecting in its tab.",
    "Agent resume is off. Open the worker tab and review the task.",
    "Open the worker tab to resume its conversation. Check the last action before continuing.",
    "No resumable worker conversation. Check the last action before assigning the task again.",
];

impl Task {
    /// Nobody works on it since the restart, also when an earlier version left it so.
    /// An answer that the Coordinator still has to read is no lost work.
    pub fn lost(&self, live_runs: &[String]) -> bool {
        let answered = self.set_by == SetBy::Person
            && self.decision.as_ref().is_some_and(|d| d.answer.is_some());
        let left = self.set_by == SetBy::Tyller
            && matches!(self.status, Status::NeedsYou | Status::Waiting)
            && !self.pending()
            && OLD.contains(&self.note.as_str());
        (left || self.status == Status::InProgress && !answered)
            && !self.runs.iter().any(|run| live_runs.contains(run))
    }

    /// The newest worker reported a result, so that is what is left to check.
    pub fn reported(&self) -> bool {
        self.reported_run.is_some() && self.reported_run.as_ref() == self.current_run()
    }

    /// Only the host asks this, so the Coordinator may still go on with the task.
    pub(super) fn asks_lost(&self) -> bool {
        self.pending()
            && self
                .decision
                .as_ref()
                .is_some_and(|d| d.questions.is_empty() && d.question == QUESTION)
    }

    fn host_sets(&mut self, status: Status, note: &str, now: u64) {
        let old = self.clone();
        self.status = status;
        self.note = note.to_owned();
        self.set_by = SetBy::Tyller;
        self.revision = self.revision.saturating_add(1);
        self.updated_at = now;
        if status == Status::NeedsYou {
            self.decision = Some(Decision {
                questions: Vec::new(),
                revision: self.revision,
                question: QUESTION.into(),
                choices: CHOICES.map(String::from).into(),
                recommended: Some(CHOICES[0].into()),
                confirm: false,
                answer: None,
                closed: false,
                next: None,
            });
        }
        history::record(&old, self);
    }

    /// As if the worker were still there: its report stands, or its end is reviewed.
    pub fn hand_over(&mut self, now: u64) {
        let note = if self.reported() {
            REVIEW_NOTE
        } else {
            LOST_NOTE
        };
        self.host_sets(Status::Waiting, note, now);
    }

    pub fn ask_lost(&mut self, now: u64) {
        let note = if self.reported() {
            "The worker had reported a result. Nobody has checked it yet."
        } else {
            "The Coordinator could not go on by itself. What the worker did last is not known."
        };
        self.host_sets(Status::NeedsYou, note, now);
    }
}

/// Takes the old instructions out of the activity. Returns whether there were any.
pub(super) fn clear_old_words(task: &mut Task) -> bool {
    let mut changed = false;
    for entry in &mut task.history {
        if OLD.contains(&entry.text.as_str()) {
            entry.text = "The work stopped when Tyller restarted.".into();
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> TaskList {
        let mut list = TaskList::new();
        create(&mut list, "Sync the table", "", 1).unwrap();
        event(&mut list, WorkerEvent::Started { run: "r1".into() });
        list
    }
    fn event(list: &mut TaskList, event: WorkerEvent) {
        worker_event(list, 1, event, true, 2).unwrap();
    }

    #[test]
    fn an_old_dead_end_is_lost_work_and_its_words_leave_the_activity() {
        for note in OLD {
            let mut list = list();
            let task = &mut list.tasks[0];
            task.host_sets(Status::Waiting, note, 3);
            assert!(task.lost(&[]) && !task.lost(&["r1".into()]));
            task.set_by = SetBy::Agent;
            assert!(!task.lost(&[]), "the Coordinator set this one");
            task.set_by = SetBy::Tyller;
            assert_eq!(after_restart(&mut list, &[], false, 4), 1);
            assert!(list.tasks[0].pending());
            let saved = serde_json::to_string(&list).unwrap();
            assert!(!saved.contains(note), "{saved}");
            assert_eq!(after_restart(&mut list, &[], false, 5), 0);
        }
    }

    #[test]
    fn a_new_worker_or_the_coordinator_ends_the_question_of_the_host() {
        let mut list = list();
        list.tasks[0].ask_lost(3);
        let mut started = list.clone();
        event(&mut started, WorkerEvent::Started { run: "r2".into() });
        let task = &started.tasks[0];
        assert_eq!((task.status, &task.decision), (Status::InProgress, &None));

        let old = list.tasks[0].clone();
        let mut change = Change {
            status: Some(Status::Done),
            note: Some("Checked the pushed commit".into()),
            ..Default::default()
        };
        change.coordinator(&old, &serde_json::json!({})).unwrap();
        let worker = WorkerView::default();
        agent_update(&mut list, 1, old.revision, change, worker, 4).unwrap();
        assert_eq!(list.tasks[0].verdict(), Some("checked"));
    }

    #[test]
    fn a_reported_result_stands_when_its_worker_ends_or_is_lost() {
        let mut list = list();
        event(&mut list, WorkerEvent::ReportedDone { run: "r1".into() });
        let go = Change {
            status: Some(Status::InProgress),
            ..Default::default()
        };
        let worker = WorkerView::default();
        let revision = list.tasks[0].revision;
        agent_update(&mut list, 1, revision, go, worker, 3).unwrap();
        let mut lost = list.clone();
        assert!(lost.tasks[0].lost(&[]));
        lost.tasks[0].hand_over(4);
        let (run, reason) = ("r1".into(), None);
        event(&mut list, WorkerEvent::Ended { run, reason });
        for list in [&lost, &list] {
            let task = &list.tasks[0];
            assert_eq!(task.status, Status::Waiting);
            assert_eq!(task.note, REVIEW_NOTE);
        }
    }
}

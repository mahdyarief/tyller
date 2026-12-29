//! The one question the host asks about an open task that nobody moves any more,
//! and what its choices do by themselves.

use super::*;

const GO_ON: &str = "Continue it now";
const KEEP: &str = "Keep it for later";
const CANCEL: &str = "Cancel it";

impl Task {
    /// Only the host asks this, so a new worker or the Coordinator may answer it.
    pub(super) fn asks_idle(&self) -> bool {
        self.pending()
            && self
                .decision
                .as_ref()
                .is_some_and(|d| d.choices == [GO_ON, KEEP, CANCEL])
    }

    /// Put aside on purpose: by the owner's own hand or answer. A task that an
    /// agent planned was accepted, so somebody has to start it.
    pub fn backlog(&self) -> bool {
        let kept = self.decision.as_ref().and_then(|d| d.answer.as_deref()) == Some(KEEP);
        self.status == Status::Planned && (kept || self.set_by == SetBy::Person)
    }

    /// The Coordinator took it on: it wrote or changed the task, or got an answer.
    pub fn accepted(&self) -> bool {
        let made = self
            .history
            .first()
            .is_some_and(|e| e.kind == EntryKind::Created && e.by == SetBy::Agent);
        !self.backlog() && (made || self.set_by == SetBy::Agent || self.decision.is_some())
    }

    /// Waits for something outside Tyller that its note names. The task of a chat
    /// request that ended without one is made and set in the same write. It says
    /// what was asked, not what it waits for.
    pub fn waits_outside(&self) -> bool {
        let request = self.revision == 2 && self.created_at == self.updated_at;
        self.status == Status::Waiting
            && self.set_by != SetBy::Tyller
            && !self.note.trim().is_empty()
            && !request
    }
}

pub fn ask_idle(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    question: &str,
    now: u64,
) -> Result<(), String> {
    let old = list.task(id).ok_or("not_found")?;
    if old.status.is_closed() || old.pending() {
        return Err("stale_context".into());
    }
    let note = old.note.trim().is_empty().then(|| question.to_owned());
    let change = Change {
        status: Some(Status::NeedsYou),
        note,
        ask: Some(Decision {
            revision: revision.saturating_add(1),
            question: question.into(),
            choices: [GO_ON, KEEP, CANCEL].map(String::from).into(),
            recommended: Some(GO_ON.into()),
            confirm: false,
            answer: None,
            closed: false,
            next: None,
        }),
        ..Default::default()
    };
    agent_update(list, id, revision, change, WorkerView::default(), now)
        .map(|_| ())
        .map_err(|e| e.code.to_owned())
}

/// Where an answer puts the task. The host does it, whatever the turn says.
pub(super) fn answered(answer: Option<&str>) -> Status {
    match answer {
        Some(KEEP) => Status::Planned,
        Some(CANCEL) => Status::Canceled,
        _ => Status::InProgress,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> (TaskList, u64) {
        let mut list = TaskList::new();
        create(&mut list, "Export", "", 1).unwrap();
        ask_idle(&mut list, 1, 1, "How should it go on?", 2).unwrap();
        let revision = list.tasks[0].decision.as_ref().unwrap().revision;
        assert!(list.tasks[0].pending() && revision == list.tasks[0].revision);
        (list, revision)
    }

    #[test]
    fn each_choice_leaves_a_state_that_asks_nothing_more_by_itself() {
        for (text, status, backlog) in [
            (GO_ON, Status::InProgress, false),
            (KEEP, Status::Planned, true),
            (CANCEL, Status::Canceled, false),
            ("Let Oak do it", Status::InProgress, false),
        ] {
            let (mut list, revision) = asked();
            let task = answer(&mut list, 1, revision, text, false, 3).unwrap();
            assert_eq!((task.status, task.backlog()), (status, backlog), "{text}");
            assert!(
                ask_idle(&mut list, 1, revision, "Again?", 4).is_err(),
                "stale"
            );
        }
    }

    #[test]
    fn a_new_worker_or_the_coordinator_ends_the_question() {
        let (mut list, revision) = asked();
        let mut started = list.clone();
        let run = "r".to_owned();
        worker_event(&mut started, 1, WorkerEvent::Started { run }, true, 3).unwrap();
        let task = &started.tasks[0];
        assert_eq!((task.status, &task.decision), (Status::InProgress, &None));

        let mut change = Change {
            status: Some(Status::Done),
            note: Some("The file opens".into()),
            ..Default::default()
        };
        change
            .coordinator(&list.tasks[0], &serde_json::Value::Null)
            .unwrap();
        agent_update(&mut list, 1, revision, change, WorkerView::default(), 3).unwrap();
        assert_eq!(list.tasks[0].verdict(), Some("checked"));
    }

    #[test]
    fn only_the_owners_own_plan_is_backlog() {
        let mut list = TaskList::new();
        create(&mut list, "Asked for", "", 1).unwrap();
        person_create(&mut list, "Someday", "", 1).unwrap();
        assert!(list.tasks[0].accepted() && !list.tasks[0].backlog());
        assert!(!list.tasks[1].accepted() && list.tasks[1].backlog());
        let back = Change {
            status: Some(Status::Planned),
            note: Some("Not now".into()),
            ..Default::default()
        };
        person_update(&mut list, 1, 1, back, 2).unwrap();
        assert!(!list.tasks[0].accepted(), "the owner put it aside");
    }

    #[test]
    fn the_task_of_an_untracked_request_waits_for_nothing_outside() {
        let mut list = TaskList::new();
        let text = format!("Verify it\n{}", "details ".repeat(9));
        crate::modules::workspace_state::worker_host::record_request(&mut list, &text, 1, 5, None)
            .unwrap();
        assert!(list.tasks[0].status == Status::Waiting && !list.tasks[0].note.is_empty());
        assert!(!list.tasks[0].waits_outside() && list.tasks[0].accepted());
        let wait = Change {
            note: Some("The shop confirms".into()),
            ..Default::default()
        };
        agent_update(&mut list, 1, 2, wait, WorkerView::default(), 9).unwrap();
        assert!(list.tasks[0].waits_outside());
    }
}

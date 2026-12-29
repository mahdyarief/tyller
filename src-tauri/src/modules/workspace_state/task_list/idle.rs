//! The one question the host asks about an open task that nobody moves any more,
//! and what its choices do by themselves.

use super::*;

const GO_ON: &str = "Continue it now";
const KEEP: &str = "Keep it for later";
const CANCEL: &str = "Cancel it";

impl Task {
    /// Only the host asks this, so a new worker or the Coordinator may answer it.
    pub(super) fn asks_idle(&self) -> bool {
        self.pending() && self.decision.as_ref().is_some_and(ours)
    }

    /// Any question of the host, about idle work or work lost in a restart.
    pub(super) fn asks_host(&self) -> bool {
        self.asks_idle() || self.asks_lost()
    }

    /// A worker failed or ended and no Coordinator runs: the reason in the note
    /// alone would leave the owner with nothing to decide.
    pub(super) fn offer_choices(&mut self) {
        if self.status == Status::NeedsYou && !self.pending() {
            self.decision = Some(question(self.revision, "How should this task go on?"));
        }
    }

    /// Put aside on purpose: by the owner's own hand or answer. A task that an
    /// agent planned was accepted, so somebody has to start it.
    pub fn backlog(&self) -> bool {
        let kept = answered(self.decision.as_ref()) == Status::Planned;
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

impl Change {
    /// A wait of the Coordinator says for what, or its check has nothing to look for.
    pub fn names_wait(&self, old: &Task) -> Result<(), String> {
        let note = self.note.as_deref().unwrap_or(&old.note);
        if self.status == Some(Status::Waiting) && note.trim().is_empty() {
            return Err("wait_unnamed: Nothing was saved. Say in note what outside Tyller this task waits for, and send remindIn with remindWhy for the next check. If nothing outside is needed, go on with the work instead".into());
        }
        Ok(())
    }
}

fn question(revision: u64, text: &str) -> Decision {
    Decision {
        revision,
        question: text.into(),
        choices: [GO_ON, KEEP, CANCEL].map(String::from).into(),
        recommended: Some(GO_ON.into()),
        confirm: false,
        answer: None,
        closed: false,
        next: None,
    }
}

pub fn ask_idle(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    text: &str,
    now: u64,
) -> Result<(), String> {
    let old = list.task(id).ok_or("not_found")?;
    if old.status.is_closed() || old.pending() {
        return Err("stale_context".into());
    }
    let note = old
        .note
        .trim()
        .is_empty()
        .then(|| "Nobody works on it.".to_owned());
    let change = Change {
        status: Some(Status::NeedsYou),
        note,
        ask: Some(question(revision.saturating_add(1), text)),
        ..Default::default()
    };
    agent_update(list, id, revision, change, WorkerView::default(), now)
        .map(|_| ())
        .map_err(|e| e.code.to_owned())
}

/// An agent may offer a choice with the same words and mean its own question.
fn ours(d: &Decision) -> bool {
    d.choices == [GO_ON, KEEP, CANCEL]
}

/// Where an answer puts the task. The host does it, whatever the turn says.
pub(super) fn answered(decision: Option<&Decision>) -> Status {
    let ours = decision.filter(|d| ours(d));
    match ours.and_then(|d| d.answer.as_deref()) {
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
    fn a_wait_of_the_coordinator_names_what_it_waits_for() {
        let mut list = TaskList::new();
        create(&mut list, "Export", "", 1).unwrap();
        let wait = |note: Option<&str>| Change {
            status: Some(Status::Waiting),
            note: note.map(String::from),
            ..Default::default()
        };
        let old = &mut list.tasks[0];
        for note in [None, Some(" ")] {
            let refused = wait(note).names_wait(old).unwrap_err();
            assert!(refused.starts_with("wait_unnamed:"));
        }
        assert!(wait(Some("The shop confirms")).names_wait(old).is_ok());
        old.note = "The shop confirms".into();
        assert!(wait(None).names_wait(old).is_ok());
        assert!(Change::default().names_wait(old).is_ok());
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
    fn the_same_words_in_a_question_of_an_agent_cancel_nothing() {
        let (mut list, revision) = asked();
        let choices = &mut list.tasks[0].decision.as_mut().unwrap().choices;
        *choices = [CANCEL, "Ship it"].map(String::from).into();
        let task = answer(&mut list, 1, revision, CANCEL, false, 3).unwrap();
        assert_eq!(task.status, Status::InProgress);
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
    fn a_late_report_of_a_quiet_worker_ends_the_question() {
        let (mut list, _) = asked();
        let run = || "r".to_owned();
        list.tasks[0].runs.push(run());
        let mut going = list.clone();
        worker_event(&mut going, 1, WorkerEvent::Progress { run: run() }, true, 3).unwrap();
        assert_eq!(going.tasks[0].status, Status::InProgress);
        worker_event(
            &mut list,
            1,
            WorkerEvent::ReportedDone { run: run() },
            true,
            3,
        )
        .unwrap();
        assert_eq!(list.tasks[0].note, REVIEW_NOTE);
        assert!(going.tasks[0].decision.is_none() && list.tasks[0].decision.is_none());
    }

    #[test]
    fn a_worker_that_failed_ended_or_never_started_leaves_choices() {
        let event = |kind: usize, list: &mut TaskList, live| {
            let run = "r".to_owned();
            let reason = Some("Freebuff closed".to_owned());
            match kind {
                0 => worker_event(list, 1, WorkerEvent::Failed { run, reason }, live, 3),
                1 => worker_event(list, 1, WorkerEvent::Ended { run, reason }, live, 3),
                _ => link_failed(list, 1, &run, "Freebuff closed", false, live, 3),
            }
            .unwrap()
        };
        for kind in 0..3 {
            for live in [false, true] {
                let mut list = TaskList::new();
                create(&mut list, "Export", "", 1).unwrap();
                let run = "r".to_owned();
                if kind < 2 {
                    worker_event(&mut list, 1, WorkerEvent::Started { run }, live, 2).unwrap();
                }
                event(kind, &mut list, live);
                let task = list.tasks[0].clone();
                assert_eq!((task.pending(), task.asks_idle()), (!live, !live));
                assert_eq!(task.note, "Freebuff closed");
                event(kind, &mut list, live);
                assert_eq!(list.tasks[0], task, "asked once");
            }
        }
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

use super::*;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub revision: u64,
    pub question: String,
    pub choices: Vec<String>,
    pub recommended: Option<String>,
    pub confirm: bool,
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// The finished task this follows. The last choice stops, the others are the go
    /// for that work on this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u32>,
}

/// New work that a finished result offers the owner.
#[derive(Clone, Debug, PartialEq)]
pub struct NextSteps {
    pub choices: Vec<String>,
    pub why: String,
}

/// Always the last choice of a next-step question, and never the recommended one.
pub const NO_FOLLOW_UP: &str = "Close without follow-up";

impl Task {
    pub fn pending(&self) -> bool {
        self.status == Status::NeedsYou
            && self.decision.as_ref().is_some_and(|d| d.answer.is_none())
    }

    /// The last judgment of the result, never the worker's own claim.
    pub fn verdict(&self) -> Option<&'static str> {
        if self.checked {
            return Some("checked");
        }
        let asked = self.decision.as_ref().filter(|d| d.confirm)?;
        Some(match asked {
            d if d.closed => "accepted",
            d if d.answer.is_some() => "changes_requested",
            _ => "met_not_confirmed",
        })
    }
}

impl Change {
    pub fn coordinator(&mut self, old: &Task, args: &Value) -> Result<(), String> {
        let ask = args["question"].as_str();
        if ask.is_none() && old.pending() && !old.asks_host() {
            return Err("owner_answer_pending".into());
        }
        if self.status == Some(Status::NeedsYou) && ask.is_none() {
            return Err("question_missing: Nothing was saved. The owner can only answer a question. Send question with choices for one decision that only the owner can make. If you can go on yourself, do that, or set waiting when something outside Tyller has to happen first".into());
        }
        if self.status == Some(Status::Done) {
            let note = self.note.as_deref().unwrap_or_default().trim();
            if note.is_empty() {
                // It closes with a summary, which is then the note.
                if let Some(flow) = self.flow.as_ref().or(old.flow.as_ref()) {
                    flow::check(old, flow).map_err(|e| format!("{}: {}", e.code, e.message))?;
                }
                return Err("note_required: describe result, checks and gaps".into());
            }
            let summary = self
                .flow
                .as_ref()
                .or(old.flow.as_ref())
                .and_then(|flow| flow.summary.as_ref());
            self.checked = summary
                .is_none_or(|s| !matches!(s.test_outcome, Some(flow::TestOutcome::Untested)));
            let mut choices: Vec<String> =
                serde_json::from_value(args["nextSteps"].clone()).unwrap_or_default();
            for choice in &mut choices {
                *choice = choice.trim().into();
            }
            choices.retain(|c| !c.eq_ignore_ascii_case(NO_FOLLOW_UP));
            if !choices.is_empty() {
                if old.status.is_closed() {
                    return Err("task_closed: use ask_owner for a new choice".into());
                }
                choices.push(NO_FOLLOW_UP.into());
                self.next = Some(NextSteps {
                    choices,
                    why: args["why"].as_str().unwrap_or(note).into(),
                });
            }
        } else if let Some(question) = ask {
            self.status = Some(Status::NeedsYou);
            self.ask = Some(Decision {
                revision: old.revision.saturating_add(1),
                question: question.into(),
                choices: serde_json::from_value(args["choices"].clone()).unwrap_or_default(),
                recommended: args["recommended"].as_str().map(String::from),
                confirm: false,
                answer: None,
                closed: false,
                next: None,
            });
        }
        Ok(())
    }
}

/// The task that holds the next-step decision of a finished one.
pub fn next_after(tasks: &[Task], id: u32) -> Option<u32> {
    let from = |t: &&Task| t.decision.as_ref().and_then(|d| d.next) == Some(id);
    tasks.iter().find(from).map(|t| t.id)
}

/// One linked decision for the new work that a finished task offers.
pub(super) fn offer_next(
    list: &mut TaskList,
    from: &Task,
    next: NextSteps,
    now: u64,
) -> Result<(), TaskError> {
    link_next(list, from, "What should happen next?", next, now).map(|_| ())
}

/// A task with one question about what follows a closed one. That one stays closed.
pub(super) fn link_next(
    list: &mut TaskList,
    from: &Task,
    question: &str,
    next: NextSteps,
    now: u64,
) -> Result<Task, TaskError> {
    let id = from.id;
    let title = text::one_line(&format!("Next after #{id}: {}", from.title), MAX_TITLE);
    let criteria = format!("Follow-up to #{id}: the owner picks what happens next");
    let task = create_with_criteria(list, &title, &next.why, &criteria, now)?;
    let ask = Decision {
        revision: task.revision.saturating_add(1),
        question: question.into(),
        recommended: next.choices.first().filter(|c| *c != NO_FOLLOW_UP).cloned(),
        choices: next.choices,
        confirm: false,
        answer: None,
        closed: false,
        next: Some(id),
    };
    let change = Change {
        status: Some(Status::NeedsYou),
        ask: Some(ask),
        ..Default::default()
    };
    agent_update(
        list,
        task.id,
        task.revision,
        change,
        WorkerView::default(),
        now,
    )
    .map(|u| u.task)
}

/// The caller holds the task lock and validated the private tool arguments.
/// Stage a new root until the question also fits the persisted list.
pub fn ask_owner(
    list: &mut TaskList,
    args: &Value,
    worker: WorkerView,
    now: u64,
) -> Result<Task, String> {
    let note = args["context"].as_str().ok_or("invalid_params")?;
    let question = args["question"].as_str().ok_or("invalid_params")?;
    if let Some(id) = args.get("task") {
        let id = id
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("invalid_params")?;
        return ask_existing(list, id, args, note, worker, now);
    }
    let mut staged = list.clone();
    let title =
        text::clean_title(args["title"].as_str().unwrap_or(note)).ok_or("invalid_params")?;
    let criteria = args["doneMeans"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Apply the owner's answer to: {question}"));
    let root = create_with_criteria(&mut staged, &title, note, &criteria, now)
        .map_err(|e| e.code.to_owned())?;
    let task = ask_existing(&mut staged, root.id, args, note, worker, now)?;
    *list = staged;
    Ok(task)
}

fn ask_existing(
    list: &mut TaskList,
    id: u32,
    args: &Value,
    note: &str,
    worker: WorkerView,
    now: u64,
) -> Result<Task, String> {
    let old = list.task(id).ok_or("not_found")?;
    if old.closed_by_person() {
        return ask_after(list, id, args, note, worker, now);
    }
    let mut change = Change {
        status: Some(Status::NeedsYou),
        note: Some(note.into()),
        ..Default::default()
    };
    change.coordinator(old, args)?;
    agent_update(list, id, old.revision, change, worker, now)
        .map(|u| u.task)
        .map_err(|e| e.code.to_owned())
}

/// The owner closed it, so the question stands next to it and reopens nothing.
fn ask_after(
    list: &mut TaskList,
    id: u32,
    args: &Value,
    note: &str,
    worker: WorkerView,
    now: u64,
) -> Result<Task, String> {
    if let Some(open) = request::follow_up(&list.tasks, id) {
        if list.task(open).is_some_and(Task::pending) {
            return Err("owner_answer_pending".into());
        }
        return ask_existing(list, open, args, note, worker, now);
    }
    let from = list.task(id).cloned().ok_or("not_found")?;
    let mut next = NextSteps {
        choices: serde_json::from_value(args["choices"].clone()).unwrap_or_default(),
        why: note.into(),
    };
    next.choices
        .retain(|c| !c.eq_ignore_ascii_case(NO_FOLLOW_UP));
    next.choices.push(NO_FOLLOW_UP.into());
    let question = args["question"].as_str().ok_or("invalid_params")?;
    link_next(list, &from, question, next, now).map_err(|e| e.code.to_owned())
}

pub fn answer(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    text: &str,
    close: bool,
    now: u64,
) -> Result<Task, String> {
    let stale =
        "This question has changed or was already answered. Check Tasks for the latest question.";
    let index = lookup(list, id).map_err(|_| stale)?;
    let mut task = list.tasks[index].clone();
    if !task.pending() || task.revision != revision {
        return Err(stale.into());
    }
    let d = task.decision.as_mut().ok_or(stale)?;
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
    flow::answered(&mut task);
    task.status = if close {
        Status::Done
    } else {
        idle::answered(task.decision.as_ref())
    };
    task.set_by = SetBy::Person;
    task.revision = task.revision.checked_add(1).ok_or(stale)?;
    task.person_revision = task.person_revision.saturating_add(1);
    task.updated_at = now;
    store::replace(list, index, task)
        .map(|u| u.task)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_call_creates_or_replaces_and_only_an_explicit_done_requests_confirmation() {
        let mut list = TaskList::new();
        let mut args = serde_json::json!({"context":"Export monthly reports","question":"Format?","choices":["PDF","CSV"],"recommended":"CSV"});
        let first = ask_owner(&mut list, &args, Default::default(), 1).unwrap();
        assert!(first.pending() && first.parent_task.is_none());
        assert_eq!(first.title, "Export monthly reports");
        assert!(first.done_means.unwrap().contains("Format?"));
        assert_eq!(first.decision.unwrap().recommended.as_deref(), Some("CSV"));
        args["task"] = first.id.into();
        args["question"] = "Which file format?".into();
        let next = ask_owner(&mut list, &args, Default::default(), 2).unwrap();
        assert_eq!(list.tasks.len(), 1);
        assert!(answer(&mut list, first.id, first.revision, "PDF", false, 3).is_err());
        let active = answer(&mut list, next.id, next.revision, "CSV", false, 3).unwrap();
        assert_eq!(active.status, Status::InProgress);
        assert!(!active.pending());
        ask(&mut list, true);
        assert!(list.tasks[0].checked && list.tasks[0].status == Status::Done);
    }

    #[test]
    fn a_context_that_is_too_long_leaves_one_card_after_one_retry() {
        use tyller_control_protocol::bot::validate_task;
        let mut list = TaskList::new();
        let mut args = serde_json::json!({"context":"x".repeat(245),"question":"Test today?","choices":["Today","Monday"],"recommended":"Today"});
        assert!(validate_task("ask_owner", args.clone()).is_err());
        args["context"] = "The phone check is the last one open".into();
        let valid = validate_task("ask_owner", args).unwrap();
        let task = ask_owner(&mut list, &valid, Default::default(), 1).unwrap();
        assert!(task.pending() && list.tasks.len() == 1);
        let asked = task.decision.unwrap();
        assert_eq!(asked.choices, ["Today", "Monday"]);
        assert_eq!(asked.recommended.as_deref(), Some("Today"));
    }

    #[test]
    fn one_call_keeps_explicit_criteria_and_rejects_missing_targets() {
        let mut list = TaskList::new();
        let mut args = serde_json::json!({"title":"Export","doneMeans":"Files open","context":"Choose","question":"Which?"});
        let task = ask_owner(&mut list, &args, Default::default(), 1).unwrap();
        assert_eq!(task.title, "Export");
        assert_eq!(task.done_means.as_deref(), Some("Files open"));
        args["task"] = 42.into();
        assert!(ask_owner(&mut list, &args, Default::default(), 2).is_err());
        assert_eq!(list.tasks.len(), 1);
    }

    fn ask(list: &mut TaskList, done: bool) {
        let old = &list.tasks[0];
        let mut change = Change {
            status: Some(if done { Status::Done } else { Status::NeedsYou }),
            note: Some("Verified build, device untested".into()),
            ..Default::default()
        };
        let args = if done {
            Value::Null
        } else {
            serde_json::json!({"question":"Ship?","choices":["Now","Later"],"recommended":"Later"})
        };
        change.coordinator(old, &args).unwrap();
        agent_update(list, old.id, old.revision, change, WorkerView::default(), 2).unwrap();
    }
    #[test]
    fn replace_restart_and_answer_once() {
        let mut list = TaskList::new();
        let t = create(&mut list, "Release", "", 1).unwrap();
        let mut old = serde_json::to_value(&t).unwrap();
        old.as_object_mut().unwrap().remove("decision");
        assert_eq!(serde_json::from_value::<Task>(old).unwrap(), t);
        ask(&mut list, false);
        ask(&mut list, false);
        list = serde_json::from_slice(&encode_list(&list).unwrap()).unwrap();
        after_restart(&mut list, &[], false, 3);
        assert!(answer(&mut list, t.id, 2, "Now", false, 4).is_err());
        assert!(answer(&mut list, t.id, 3, "", true, 4).is_err());
        let task = answer(&mut list, t.id, 3, "Later", false, 4).unwrap();
        assert_eq!(task.status, Status::InProgress);
        assert!(answer(&mut list, t.id, 3, "Now", false, 4).is_err());
        // Saved by an older version, which asked for acceptance.
        let old = &mut list.tasks[0];
        old.status = Status::NeedsYou;
        let d = old.decision.as_mut().unwrap();
        (d.confirm, d.answer) = (true, None);
        assert_eq!(
            answer(&mut list, t.id, 4, "", true, 5).unwrap().status,
            Status::Done
        );
    }
    fn finish(list: &mut TaskList, args: Value) -> Result<Task, String> {
        let old = list.tasks[0].clone();
        let mut change = Change {
            status: Some(Status::Done),
            note: Some("3 P1 and 5 P2 found, phone unchecked".into()),
            ..Default::default()
        };
        change.coordinator(&old, &args)?;
        agent_update(list, old.id, old.revision, change, WorkerView::default(), 2)
            .map(|u| u.task)
            .map_err(|e| e.to_string())
    }
    fn audit() -> TaskList {
        let mut list = TaskList::new();
        create(&mut list, "UX audit", "", 1).unwrap();
        list
    }

    #[test]
    fn a_study_or_leftovers_close_and_offer_the_next_step_once() {
        for steps in [
            serde_json::json!(["Start with the P1 fixes", "Redesign the flow"]),
            serde_json::json!(["Add the missing phone layout "]),
        ] {
            let mut list = audit();
            let args = serde_json::json!({"nextSteps":steps,"why":"Totals differ"});
            let study = finish(&mut list, args.clone()).unwrap();
            assert!(study.status == Status::Done && study.checked && study.decision.is_none());
            assert!(finish(&mut list, args).is_err());
            assert_eq!(list.tasks.len(), 2);
            let ask = list.tasks[1].clone();
            let d = ask.decision.clone().unwrap();
            assert!(ask.pending() && d.next == Some(1) && !d.confirm);
            assert_eq!(ask.title, "Next after #1: UX audit");
            assert_eq!(ask.note, "Totals differ");
            assert_eq!(d.recommended.as_ref(), d.choices.first());
            assert_eq!(d.choices.last().unwrap(), NO_FOLLOW_UP);

            let mut picked = list.clone();
            let reply = |list: &mut TaskList, text: &str, close| {
                answer(list, 2, ask.revision, text, close, 3)
            };
            let task = reply(&mut picked, &d.choices[0], false).unwrap();
            assert_eq!(task.status, Status::InProgress);
            assert_eq!(task.title, d.choices[0]);
            assert!(task.done_means.unwrap().starts_with("Follow-up to #1: "));
            assert!(reply(&mut picked, &d.choices[0], false).is_err());
            assert_eq!(picked.tasks.len(), 2);

            let mut stopped = list.clone();
            let task = reply(&mut stopped, "", true).unwrap();
            assert_eq!(task.status, Status::Done);
            assert_eq!(task.decision.unwrap().answer.unwrap(), NO_FOLLOW_UP);

            let task = reply(&mut list, "Test phones first", false).unwrap();
            assert_eq!(task.status, Status::InProgress);
            assert_eq!(task.title, ask.title);
        }
    }

    #[test]
    fn a_verified_result_without_new_work_closes_without_a_question() {
        for steps in [
            Value::Null,
            serde_json::json!([]),
            serde_json::json!([NO_FOLLOW_UP]),
        ] {
            let mut list = audit();
            let task = finish(&mut list, serde_json::json!({"nextSteps":steps})).unwrap();
            assert!(task.status == Status::Done && task.decision.is_none());
            assert_eq!(list.tasks.len(), 1);
        }
    }

    #[test]
    fn unfinished_work_offers_nothing_and_an_open_question_blocks_closing() {
        let mut list = audit();
        let mut change = Change {
            status: Some(Status::InProgress),
            note: Some("Phone check missing".into()),
            ..Default::default()
        };
        let args = serde_json::json!({"nextSteps":["Fix"]});
        change.coordinator(&list.tasks[0], &args).unwrap();
        assert!(change.ask.is_none() && change.next.is_none() && !change.checked);
        ask(&mut list, false);
        assert_eq!(finish(&mut list, args).unwrap_err(), "owner_answer_pending");
        assert!(list.tasks[0].pending());
    }

    #[test]
    fn closing_a_task_leaves_room_for_its_decision() {
        let mut list = audit();
        while list.open_count() < MAX_OPEN {
            create(&mut list, "Other", "", 1).unwrap();
        }
        // Closing frees one place, so the decision always fits.
        finish(&mut list, serde_json::json!({"nextSteps":["Fix"]})).unwrap();
        assert_eq!(list.open_count(), MAX_OPEN);
    }

    #[test]
    fn checked_step_closes_without_confirmation() {
        let mut list = TaskList::new();
        create(&mut list, "Step", "", 1).unwrap();
        list.tasks[0].parent_task = Some(9);
        ask(&mut list, true);
        assert!(list.tasks[0].checked && list.tasks[0].status == Status::Done);
    }
}

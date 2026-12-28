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
}

impl Task {
    pub fn pending(&self) -> bool {
        self.status == Status::NeedsYou
            && self.decision.as_ref().is_some_and(|d| d.answer.is_none())
    }
}

impl Change {
    pub fn coordinator(&mut self, old: &Task, args: &Value) -> Result<(), String> {
        let done = self.status == Some(Status::Done);
        if done && self.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Err("note_required: describe result, checks and gaps".into());
        }
        self.checked = done && old.parent_task.is_some();
        let confirm = done && !self.checked;
        if confirm || args["question"].is_string() {
            self.status = Some(Status::NeedsYou);
            self.ask = Some(Decision {
                revision: old.revision.saturating_add(1),
                confirm,
                question: if confirm {
                    "Does this meet your expectations?".into()
                } else {
                    args["question"].as_str().unwrap().into()
                },
                choices: if confirm {
                    vec!["Yes, close it".into(), "Needs changes".into()]
                } else {
                    serde_json::from_value(args["choices"].clone()).unwrap_or_default()
                },
                recommended: args["recommended"].as_str().map(String::from),
                answer: None,
                closed: false,
            });
        } else if old.pending() {
            return Err("owner_answer_pending".into());
        }
        Ok(())
    }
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
    if close && !d.confirm || !close && (text.trim().is_empty() || text.len() > 2048) {
        return Err("Enter an answer of up to 2048 bytes.".into());
    }
    d.closed = close;
    d.answer = Some(if close {
        "Yes, close it".into()
    } else {
        text.trim().into()
    });
    task.status = if close {
        Status::Done
    } else {
        Status::InProgress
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
        assert!(list.tasks[0].decision.as_ref().unwrap().confirm);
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
        ask(&mut list, true);
        assert_eq!(
            answer(&mut list, t.id, 5, "", true, 5).unwrap().status,
            Status::Done
        );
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

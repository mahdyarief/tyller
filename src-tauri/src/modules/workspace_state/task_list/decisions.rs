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

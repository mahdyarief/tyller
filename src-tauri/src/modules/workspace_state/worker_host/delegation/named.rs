//! A message that names a task belongs to that task. The host holds every call
//! of its turn to it that would make another one.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]

use super::*;

pub(super) struct Bound {
    pub args: Value,
    /// The new task belongs under this closed one.
    pub after: Option<u32>,
}

pub(super) fn bind(
    lists: &mut tasks::TaskLists,
    space: &str,
    op: &str,
    args: &Value,
    about: Option<u32>,
) -> Result<Bound, String> {
    let mut bound = Bound {
        args: args.clone(),
        after: None,
    };
    let makes = matches!(
        op,
        "task_create" | "agent_spawn" | "agent_assign" | "ask_owner"
    );
    let Some(id) = about.filter(|_| makes && args.get("task").is_none()) else {
        return Ok(bound);
    };
    lists.recall(space, id)?;
    let Some(task) = lists.task(space, id) else {
        return Ok(bound);
    };
    if op == "ask_owner" {
        bound.args["task"] = json!(id);
        return Ok(bound);
    }
    let parent = args["parentTask"].as_u64();
    if op == "task_create" && parent.is_some() {
        if parent == Some(id.into()) && task.status.is_closed() {
            bound.args.as_object_mut().map(|a| a.remove("parentTask"));
            bound.after = Some(id);
        }
        return Ok(bound);
    }
    let how = if task.closed_by_person() {
        "The owner closed it, so do not reopen it: if its result needs more work, ask once with ask_owner and that number."
    } else if task.status.is_closed() {
        "It is closed: give its worker that number, or set it in_progress with task_update, and it goes on with its history."
    } else {
        "Send this again with that number as task, or change the task with task_update."
    };
    Err(format!(
        "request_names_task:The owner's message is about task #{id}, so nothing new was made. {how} \
         Only for a separate result that the message also asks for, use task_create with parentTask {id} first."
    ))
}

#[cfg(test)]
mod tests {
    use super::super::super::super::task_list::{Change, SetBy, Status};
    use super::*;

    fn lists(status: Status, person: bool) -> tasks::TaskLists {
        let mut lists = tasks::TaskLists::default();
        lists.create("s", "Export", "", 1).unwrap();
        let change = Change {
            status: Some(status),
            note: Some("The file opens".into()),
            ..Default::default()
        };
        if person {
            lists.update_person("s", 1, 1, change, 2).unwrap();
        } else {
            let worker = Default::default();
            lists
                .agent_update_detail("s", None, 1, 1, change, worker, 2)
                .unwrap();
        }
        lists
    }

    #[test]
    fn a_turn_about_a_task_makes_no_second_one() {
        for (status, person, says) in [
            (Status::InProgress, false, "with that number as task"),
            (Status::Done, false, "goes on with its history"),
            (Status::Done, true, "ask once with ask_owner"),
        ] {
            let mut lists = lists(status, person);
            for op in ["task_create", "agent_spawn", "agent_assign"] {
                let error = bind(&mut lists, "s", op, &json!({"title":"Verify"}), Some(1));
                let error = error.err().unwrap();
                assert!(error.starts_with("request_names_task:") && error.contains(says));
                // Its own number, another task and a turn about nothing go through.
                for (args, about) in [
                    (json!({"task":1}), Some(1)),
                    (json!({"task":2}), Some(1)),
                    (json!({"title":"New"}), None),
                    (json!({"title":"New"}), Some(9)),
                ] {
                    let bound = bind(&mut lists, "s", op, &args, about).unwrap();
                    assert_eq!((bound.args, bound.after), (args, None));
                }
            }
            assert_eq!(lists.tasks("s").len(), 1);
        }
    }

    #[test]
    fn distinct_new_work_is_linked_to_the_task_it_came_from() {
        for (status, after) in [(Status::InProgress, None), (Status::Done, Some(1))] {
            let mut lists = lists(status, true);
            let args = json!({"title":"Import","parentTask":1});
            let bound = bind(&mut lists, "s", "task_create", &args, Some(1)).unwrap();
            assert_eq!(bound.after, after);
            assert_eq!(bound.args.get("parentTask").is_none(), after.is_some());
            lists.create("s", "Import", "", 3).unwrap();
            lists.set_parent("s", 2, 1).unwrap();
            assert_eq!(lists.task("s", 1).unwrap().status, status);
        }
    }

    #[test]
    fn a_question_about_what_the_owner_closed_reopens_nothing() {
        let mut lists = lists(Status::Done, true);
        let ask = json!({"context":"The file is gone","question":"Export it again?","choices":["Again","Leave it"],"recommended":"Again"});
        let bound = bind(&mut lists, "s", "ask_owner", &ask, Some(1)).unwrap();
        assert_eq!(bound.args["task"], 1);
        let asked = lists
            .ask_owner("s", &bound.args, Default::default(), 3)
            .unwrap();
        assert!(asked.id == 2 && asked.pending());
        let decision = asked.decision.unwrap();
        assert_eq!(
            (decision.next, decision.question.as_str()),
            (Some(1), "Export it again?")
        );
        let again = lists.ask_owner("s", &bound.args, Default::default(), 4);
        assert_eq!(again.unwrap_err(), "owner_answer_pending", "one question");
        let closed = lists.task("s", 1).unwrap();
        assert!(closed.status == Status::Done && closed.set_by == SetBy::Person);
    }
}

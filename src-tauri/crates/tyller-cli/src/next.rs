//! The `next` field: what an agent has to do after an answer, so that it does
//! not end its turn while workers still run or wait for approval.

use serde_json::{json, Value};

use crate::WaitState;

/// How the agent reached Tyller, which decides the names a text uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Tools,
    Cli,
}

const KEEP_WAITING: &str = "Call agent_wait now and again with the latest cursor until every worker has reported; do not end your turn before.";
const STILL_OPEN: &str = "Workers still run.";
const APPROVE: &str = "Nothing has run yet. A person must approve the worker. Ask them once to review the proposal in Coordinator and choose Start worker if they agree.";
const PASTE: &str = "A worker waits until the person copies its task from the Agents panel and pastes it into that worker's tab: tell them once; you cannot do it for them.";
const DONE: &str = "A worker reported done: check its result, then call task_complete with its name and revision from agent_list. That worker is then free: give it the next task for its agent with agent_assign.";
const QUESTION: &str = "A worker asks something: answer with task_send to its runId with questionRevision when supplied, or set its task to needs_you with a note when the person must decide.";
const PART_APPROVE: &str = "Nothing has run yet. The person sees this proposal in Tyller and decides; you cannot ask them for it. Go on with your own part of the work meanwhile.";
const PART_PASTE: &str = "A worker waits until the person pastes its task. Tyller shows them that; you cannot do it for them.";
const PART_QUESTION: &str = "A worker of yours asks something: answer with task_send to its runId with questionRevision when supplied. If you cannot decide it, ask with task_report, state question, and pass the answer on.";
const PART_IDLE: &str = "A part of your task is open and nobody works on it: give it to a worker with its task number, or do it yourself and close it with task_update. You cannot report done before.";
const FAILED: &str = "A worker reported failed: read why, then call agent_assign with a new brief, or close its task with task_update.";
const STUCK: &str = "A worker that split its task stopped without a result and could not be woken: read what its parts reported, then give it its task again with agent_assign, its name and the task number. Its conversation continues.";
const IDLE: &str = "No worker runs or waits for approval, but a task is still open: if it is yours, go on with it, first with a free worker and agent_assign, or close it with task_update.";
const SENT: &str = "Call agent_wait with the latest cursor until the worker reports.";
const ASKED: &str =
    "The answer arrives only in task_inbox: read it again every 30 seconds until it is there.";

const REPORTED: &str = "Reported. End your turn now and stay at the prompt; do not exit or poll. More work arrives here as a new brief.";

/// Adds `next` to an answer when something is left to do.
pub(crate) fn add(way: Way, answer: &mut Value, next: Option<String>) {
    let (Some(object), Some(next)) = (answer.as_object_mut(), next) else {
        return;
    };
    let next = match way {
        Way::Tools => next,
        Way::Cli => next
            .replace("agent_", "agent ")
            .replace("task_", "task ")
            .replace("with questionRevision", "with --question-revision"),
    };
    object.insert("next".into(), json!(next));
}

/// What follows one call. `state` is read only after `task_complete`, whose
/// own answer does not say whether other work is left.
pub(crate) fn after_call(
    op: &str,
    answer: &Value,
    state: impl FnOnce() -> Option<WaitState>,
) -> Option<String> {
    let status = answer["status"].as_str()?;
    if answer.get("proposalId").is_some() {
        let part = answer["part"] == true;
        let first = match status {
            "pending_review" if part => PART_APPROVE,
            "waiting_paste" if part => PART_PASTE,
            "pending_review" => APPROVE,
            "claimed" => "The person has this proposal or already approved it.",
            "starting" => "The worker is starting.",
            "waiting_paste" => PASTE,
            _ => return None,
        };
        let fresh = match answer["conversationReason"].as_str() {
            Some(why) => format!(
                " It starts a new conversation ({why}), so its brief must say everything the \
                 worker needs to know."
            ),
            None => String::new(),
        };
        return Some(format!(
            "{first}{fresh} Propose your other workers, if any. {KEEP_WAITING}"
        ));
    }
    match (op, status) {
        ("task_send" | "task_artifact", "delivered") => Some(SENT.into()),
        ("task_report", "question") => Some(match answer["questionRevision"].as_u64() {
            Some(rev) => format!("{ASKED} Match questionRevision {rev} in the inbox."),
            None => ASKED.into(),
        }),
        ("task_report", _) if answer["final"] == true => Some(REPORTED.into()),
        ("task_complete", "complete") => after_wait(&state()?),
        _ => None,
    }
}

/// What follows a look at all current runs and tasks.
pub(crate) fn after_wait(state: &WaitState) -> Option<String> {
    let look = Look::at(state);
    let of = |own, other| if look.part { own } else { other };
    let mut parts = Vec::new();
    for (found, text) in [
        (look.done, DONE),
        (look.question, of(PART_QUESTION, QUESTION)),
        (look.failed, FAILED),
        (look.stuck, STUCK),
    ] {
        if found {
            parts.push(text);
        }
    }
    if look.approve {
        parts.push(of(PART_APPROVE, APPROVE));
    }
    if look.paste {
        parts.push(of(PART_PASTE, PASTE));
    } else if look.busy && !look.approve {
        parts.push(STILL_OPEN);
    }
    if look.busy || look.question {
        parts.push(KEEP_WAITING);
    }
    if parts.is_empty() && look.idle {
        parts.push(of(PART_IDLE, IDLE));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Whether a worker still runs or a proposal still waits for the person.
pub(crate) fn busy(state: &WaitState) -> bool {
    Look::at(state).busy
}

#[derive(Default)]
struct Look {
    done: bool,
    question: bool,
    failed: bool,
    stuck: bool,
    paste: bool,
    approve: bool,
    busy: bool,
    idle: bool,
    /// A worker looks at the parts of its own task.
    part: bool,
}

impl Look {
    fn at(state: &WaitState) -> Self {
        let mut look = Self::default();
        let tasks: Vec<&Value> = state.tasks.as_array().into_iter().flatten().collect();
        for run in state.agents.as_array().into_iter().flatten() {
            let task = tasks.iter().find(|task| {
                task["runs"]
                    .as_array()
                    .is_some_and(|runs| runs.contains(&run["runId"]))
            });
            look.part |= run["part"] == true;
            if run["complete"] == true || task.is_some_and(|task| !open(task)) {
                continue;
            }
            // A follow-up already waits for the person, so this report was read.
            let answered = task.is_some_and(|task| task["proposed"] == true);
            match run["status"].as_str() {
                // Another worker split this part off and settles it.
                Some("question" | "failed" | "reported") if run["reportsTo"].is_string() => {
                    look.busy = true;
                }
                // The coordinator already passed the question on to the person.
                Some("question")
                    if run["recipient"] == "person"
                        || task.is_some_and(|task| task["stored"] == "needs_you") =>
                {
                    look.busy = true;
                }
                Some("question") => look.question = true,
                Some("failed") => look.failed |= !answered,
                Some("idle") => look.stuck |= !answered,
                Some("reported") if run["reportState"] == "done" => look.done |= !answered,
                Some("complete" | "done" | "ended" | "stopped") => {}
                // While Tyller types the task itself, nobody has to paste it.
                Some("waiting_paste") if run["pasteState"] != "typing" => {
                    look.paste = true;
                    look.busy = true;
                }
                _ => look.busy = true,
            }
        }
        for task in tasks.into_iter().filter(|task| open(task)) {
            look.part |= task["part"] == true;
            look.approve |= task["proposed"] == true;
            look.busy |= task["proposed"] == true;
            // What the person planned or decided is not the agent's to go on with.
            look.idle |= task["stored"] != "needs_you" && task["setBy"] != "person";
        }
        look
    }
}

fn open(task: &Value) -> bool {
    !matches!(task["status"].as_str(), Some("done" | "canceled"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(status: &str, report_state: Value) -> Value {
        json!({"runId":"r","name":"w","revision":4,"report":"text","complete":status == "complete",
            "status":status,"reportState":report_state})
    }

    fn task(stored: &str) -> Value {
        json!({"id":3,"status":stored,"stored":stored,"setBy":"agent","runs":["r"]})
    }

    fn next(agents: Value, tasks: Value) -> Option<String> {
        after_wait(&WaitState { agents, tasks })
    }

    fn call(op: &str, answer: Value) -> Option<String> {
        after_call(op, &answer, || None)
    }

    #[test]
    fn a_proposal_says_nothing_has_run_and_to_keep_waiting() {
        for op in ["agent_spawn", "agent_assign", "task_create"] {
            let text = call(op, json!({"proposalId":"p","status":"pending_review"})).unwrap();
            assert!(text.starts_with("Nothing has run yet"), "{text}");
            assert!(text.contains("Start worker"), "{text}");
            assert!(!text.contains("bottom"), "{text}");
            assert!(text.contains("agent_wait now"), "{text}");
            assert!(text.contains("until every worker has reported"), "{text}");
            assert!(text.contains("do not end your turn"), "{text}");
        }
        for status in ["claimed", "starting"] {
            let text = call("agent_spawn", json!({"proposalId":"p","status":status})).unwrap();
            assert!(!text.contains("Nothing has run"), "{text}");
            assert!(text.contains("agent_wait now"), "{text}");
        }
    }

    #[test]
    fn answers_that_leave_nothing_to_do_have_no_next() {
        for (op, answer) in [
            ("agent_spawn", json!({"proposalId":"p","status":"declined"})),
            (
                "agent_spawn",
                json!({"status":"limit_reached","advice":"stop one"}),
            ),
            (
                "agent_spawn",
                json!({"status":"failed","reason":"start_failed"}),
            ),
            (
                "task_create",
                json!({"task":1,"revision":1,"status":"planned"}),
            ),
            ("task_report", json!({"status":"reported"})),
            ("agent_status", json!({"status":"question"})),
            ("agent_list", json!([])),
        ] {
            assert_eq!(call(op, answer.clone()), None, "{op} {answer}");
        }
        assert_eq!(next(json!([]), json!([])), None);
        assert_eq!(
            next(
                json!([run("complete", json!("done"))]),
                json!([task("done")])
            ),
            None
        );
        assert_eq!(
            next(
                json!([run("reported", json!("done"))]),
                json!([task("done")])
            ),
            None
        );
    }

    #[test]
    fn a_done_report_of_an_open_task_asks_for_the_check_and_task_complete() {
        let done = run("reported", json!("done"));
        let text = next(json!([done]), json!([task("waiting")])).unwrap();
        assert_eq!(text, DONE);
        let other = json!({"runId":"o","complete":false,"status":"running"});
        let text = next(json!([done, other]), json!([task("waiting")])).unwrap();
        assert!(
            text.starts_with(DONE) && text.ends_with(KEEP_WAITING),
            "{text}"
        );
    }

    #[test]
    fn running_work_and_open_proposals_ask_for_another_wait() {
        let waiting = Some(format!("{STILL_OPEN} {KEEP_WAITING}"));
        for state in ["running", "reported"] {
            assert_eq!(
                next(
                    json!([run(state, Value::Null)]),
                    json!([task("in_progress")])
                ),
                waiting
            );
        }
        let mut proposed = task("planned");
        proposed["proposed"] = json!(true);
        let waiting = Some(format!("{APPROVE} {KEEP_WAITING}"));
        assert_eq!(next(json!([]), json!([proposed])), waiting);
        // The old report was read: its follow-up is what waits now.
        for (status, state) in [("reported", "done"), ("failed", "failed")] {
            assert_eq!(
                next(json!([run(status, json!(state))]), json!([proposed])),
                waiting
            );
        }
    }

    #[test]
    fn a_task_the_person_must_paste_is_said_once_and_waited_for() {
        let paste = run("waiting_paste", Value::Null);
        let text = next(
            json!([paste, paste, run("running", Value::Null)]),
            json!([task("in_progress")]),
        );
        assert_eq!(text, Some(format!("{PASTE} {KEEP_WAITING}")));
        let idle = run("idle", Value::Null);
        let text = next(json!([idle]), json!([task("in_progress")]));
        assert_eq!(text, Some(STUCK.to_owned()));
        let mut typing = run("waiting_paste", Value::Null);
        typing["pasteState"] = json!("typing");
        let text = next(json!([typing]), json!([task("in_progress")]));
        assert_eq!(text, Some(format!("{STILL_OPEN} {KEEP_WAITING}")));
    }

    #[test]
    fn a_question_says_how_to_answer_until_it_is_with_the_person() {
        let asks = run("question", json!("question"));
        let text = next(json!([asks]), json!([task("in_progress")])).unwrap();
        assert!(
            text.starts_with(QUESTION) && text.ends_with(KEEP_WAITING),
            "{text}"
        );
        let text = next(json!([asks]), json!([task("needs_you")])).unwrap();
        assert_eq!(text, format!("{STILL_OPEN} {KEEP_WAITING}"));
    }

    #[test]
    fn a_failed_report_says_how_to_go_on() {
        let text = next(
            json!([run("failed", json!("failed"))]),
            json!([task("waiting")]),
        );
        assert_eq!(text.as_deref(), Some(FAILED));
    }

    #[test]
    fn an_open_task_without_a_worker_is_not_waited_for() {
        assert_eq!(
            next(json!([]), json!([task("planned")])).as_deref(),
            Some(IDLE)
        );
        assert_eq!(next(json!([]), json!([task("needs_you")])), None);
        let mut declined = task("planned");
        declined["setBy"] = json!("person");
        assert_eq!(next(json!([]), json!([declined])), None);
    }

    #[test]
    fn a_follow_up_that_starts_anew_says_why() {
        let answer = |extra: Value| {
            let mut answer = json!({"status":"pending_review","proposalId":"p"});
            answer
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            call("agent_assign", answer).unwrap()
        };
        let fresh = answer(
            json!({"conversation":"new","conversationReason":"the old worker is still busy"}),
        );
        assert!(
            fresh.contains("new conversation (the old worker is still busy)"),
            "{fresh}"
        );
        assert!(fresh.ends_with(KEEP_WAITING), "{fresh}");
        assert!(!answer(json!({"conversation":"continues"})).contains("new conversation"));
    }

    #[test]
    fn completing_one_task_names_the_work_that_is_left() {
        let complete = json!({"status":"complete"});
        let left = WaitState {
            agents: json!([{"runId":"o","complete":false,"status":"running"}]),
            tasks: json!([]),
        };
        let text = after_call("task_complete", &complete, || Some(left)).unwrap();
        assert!(text.contains("agent_wait"), "{text}");
        let none = WaitState {
            agents: json!([]),
            tasks: json!([]),
        };
        assert_eq!(after_call("task_complete", &complete, || Some(none)), None);
        assert_eq!(after_call("task_complete", &complete, || None), None);
    }

    #[test]
    fn messages_say_where_the_reply_arrives() {
        for op in ["task_send", "task_artifact"] {
            let text = call(op, json!({"status":"delivered","runId":"r"})).unwrap();
            assert!(text.contains("agent_wait"), "{text}");
        }
        let text = call("task_report", json!({"status":"reported","final":true})).unwrap();
        assert!(text.contains("stay at the prompt"), "{text}");
        let text = call("task_report", json!({"status":"question"})).unwrap();
        assert!(text.contains("task_inbox"), "{text}");
        let directed = call(
            "task_report",
            json!({"status":"question","questionRevision":7}),
        )
        .unwrap();
        assert!(directed.contains("questionRevision 7"));
    }

    #[test]
    fn the_cli_gets_command_names_and_only_objects_get_the_field() {
        for text in [
            KEEP_WAITING,
            PASTE,
            DONE,
            QUESTION,
            FAILED,
            IDLE,
            SENT,
            ASKED,
        ] {
            let mut tools = json!({"status":"x"});
            add(Way::Tools, &mut tools, Some(text.into()));
            assert_eq!(tools["next"], text);
            let mut cli = json!({"status":"x"});
            add(Way::Cli, &mut cli, Some(text.into()));
            let shown = cli["next"].as_str().unwrap();
            assert!(
                !shown.contains("agent_") && !shown.contains("task_"),
                "{shown}"
            );
        }
        let mut cli = json!({});
        add(Way::Cli, &mut cli, Some(DONE.into()));
        assert!(cli["next"]
            .as_str()
            .unwrap()
            .contains("call task complete with"));
        let mut list = json!([1]);
        add(Way::Tools, &mut list, Some(DONE.into()));
        assert_eq!(list, json!([1]));
        let mut nothing = json!({"status":"x"});
        add(Way::Tools, &mut nothing, None);
        assert_eq!(nothing, json!({"status":"x"}));
    }

    #[test]
    fn a_worker_reads_hints_for_its_parts_that_it_can_follow() {
        let part = |status: &str, state: Value| {
            let mut run = run(status, state);
            run["part"] = json!(true);
            run
        };
        let mut row = task("in_progress");
        row["part"] = json!(true);
        let hint = |agents: Value| next(agents, json!([row])).unwrap();
        assert!(hint(json!([part("question", json!("question"))])).starts_with(PART_QUESTION));
        assert!(hint(json!([part("waiting_paste", Value::Null)])).starts_with(PART_PASTE));
        assert_eq!(hint(json!([])), PART_IDLE);
        let proposal = json!({"proposalId":"p","status":"pending_review","part":true});
        assert!(call("agent_spawn", proposal)
            .unwrap()
            .starts_with(PART_APPROVE));
        for text in [PART_QUESTION, PART_PASTE, PART_APPROVE] {
            assert!(
                !text.contains("Ask them") && !text.contains("needs_you"),
                "{text}"
            );
        }
    }

    #[test]
    fn the_coordinator_leaves_the_parts_of_a_worker_to_it() {
        for (status, state) in [
            ("reported", "done"),
            ("failed", "failed"),
            ("question", "question"),
        ] {
            let mut led = run(status, json!(state));
            led["reportsTo"] = json!("export");
            let text = next(json!([led]), json!([task("in_progress")])).unwrap();
            assert_eq!(text, format!("{STILL_OPEN} {KEEP_WAITING}"), "{status}");
        }
    }
}

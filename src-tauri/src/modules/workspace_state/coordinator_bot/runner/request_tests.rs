//! "verify #1 and close it", whatever becomes of the turn: the work stays on
//! that task and no second one appears.
use super::*;
use crate::modules::workspace_state::task_list::{self as list, SetBy, Status, TaskList};
use engine::{EngineEvent, Outcome};
use std::collections::VecDeque;

const SAID: &str = "verify #1 and close it";

struct Script(VecDeque<EngineEvent>);
impl Stream for Script {
    fn next(&mut self, _: Duration) -> Result<Option<EngineEvent>, String> {
        Ok(self.0.pop_front())
    }
    fn cancel(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        Ok(())
    }
}

/// The `reply` file names how the turn goes.
pub(super) fn intercept(job: &Job, dir: &std::path::Path) -> Option<Box<dyn Stream>> {
    let how = fs::read_to_string(dir.join("reply")).ok()?;
    assert_eq!(job.about, Some(1));
    let mut events = VecDeque::from([EngineEvent::Started {
        thread: "thread".into(),
        turn: "turn".into(),
    }]);
    if how == "denied" {
        events.push_back(EngineEvent::Tool("task_update"));
    }
    if how == "failed" {
        let reason = String::from("engine_failed");
        events.push_back(EngineEvent::Ended(Outcome::Failed(reason)));
    } else {
        events.push_back(EngineEvent::FinalText {
            item: "a".into(),
            text: "Tyller refused access to the full report.".into(),
        });
        events.push_back(EngineEvent::Ended(match how.as_str() {
            "interrupted" => Outcome::Uncertain,
            _ => Outcome::Completed,
        }));
    }
    Some(Box::new(Script(events)))
}

fn saved(f: &Fixture) -> TaskList {
    let c = f.context(false);
    let path = list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    list::load(&path).unwrap()
}

fn seed(f: &Fixture, status: Status, by: SetBy, full: bool) {
    let c = f.context(false);
    let mut tasks = TaskList::new();
    list::create(&mut tasks, "Export", "The file opens", 1).unwrap();
    (tasks.tasks[0].status, tasks.tasks[0].set_by) = (status, by);
    for i in 0..list::MAX_OPEN {
        if full {
            list::create(&mut tasks, &format!("Other {i}"), "", 1).ok();
        }
    }
    let path = list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, list::encode_list(&tasks).unwrap()).unwrap();
}

#[test]
fn verify_a_task_and_close_it_stays_on_that_task_however_the_turn_ends() {
    for how in ["denied", "prose", "interrupted", "failed"] {
        for (status, by) in [
            (Status::NeedsYou, SetBy::Tyller),
            (Status::Done, SetBy::Agent),
        ] {
            for full in [false, true] {
                let f = Fixture::new();
                fs::write(f.dir.path().join("mcp"), "").unwrap();
                fs::write(f.dir.path().join("reply"), how).unwrap();
                seed(&f, status, by, full);
                let count = saved(&f).tasks.len();
                f.send(true, "one", SAID);
                f.idle();
                let after = saved(&f);
                let task = &after.tasks[0];
                assert_eq!(after.tasks.len(), count, "{how} {status:?} {full}");
                if full && status == Status::Done {
                    // No room to open it again: the chat says so and nothing changed.
                    let told = f.snapshot(false).page;
                    let told = serde_json::to_string(&told).unwrap();
                    assert!(told.contains("queue_full") && task.status == Status::Done);
                    continue;
                }
                assert_eq!(task.owner_said(), Some(SAID), "{how} {status:?} {full}");
                assert!(!task.status.is_closed());
                // The same message again, also from another device and after a restart.
                f.send(false, "one", SAID);
                *f.slot.lock().unwrap() = None;
                f.snapshot(false);
                f.idle();
                f.send(true, "one", SAID);
                f.idle();
                assert_eq!(saved(&f).tasks, after.tasks, "{how} {status:?} {full}");
                // Sent again as a new message it is the same task.
                f.send(true, "two", SAID);
                f.idle();
                assert_eq!(saved(&f).tasks.len(), count, "{how} {status:?} {full}");
            }
        }
    }
}

#[test]
fn a_request_about_a_task_the_owner_closed_ends_in_one_question() {
    for how in ["prose", "failed"] {
        let f = Fixture::new();
        fs::write(f.dir.path().join("mcp"), "").unwrap();
        fs::write(f.dir.path().join("reply"), how).unwrap();
        seed(&f, Status::Done, SetBy::Person, false);
        let closed = saved(&f).tasks[0].clone();
        for request in ["one", "two"] {
            f.send(true, request, SAID);
            f.idle();
            let after = saved(&f).tasks;
            assert_eq!((after.len(), &after[0]), (2, &closed), "{how}");
            let asked = after[1].decision.as_ref().unwrap();
            assert!(after[1].pending() && asked.next == Some(1));
        }
    }
}

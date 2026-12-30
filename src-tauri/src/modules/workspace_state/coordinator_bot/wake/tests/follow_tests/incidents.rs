//! The four reports of the owner, each with no further word from them: as it was,
//! after a restart, and with automatic work off. Every task ends in one of two
//! ways: closed with evidence, or with one question that the owner can answer.
use super::next_move::Kit;
use super::*;
use crate::modules::workspace_state::task_list::{self, SetBy, Status, WorkerEvent};

const MODES: [&str; 3] = ["now", "restart", "off"];
const LOST: &str = "Worker disconnected. Check the terminal before restarting the task.";

fn kit(mode: &str) -> Kit {
    let mut k = Kit::new(false);
    if mode == "off" {
        k.w.configure_follow(false).unwrap();
    }
    k
}

/// The next start of Tyller hands lost work to the chat, as the app does it.
fn enter(k: &mut Kit, mode: &str) {
    if mode == "restart" {
        let at = k.at * 1000;
        k.h.on_board(|b| {
            for task in b.list.tasks.iter_mut().filter(|t| t.lost(&[])) {
                task.hand_over(at);
            }
            task_list::after_restart(&mut b.list, &[], false, at);
        });
        k.restart();
    }
}

/// Lets time pass. The Coordinator closes the task, or its turn ends in prose.
fn play(mode: &str, closes: bool, setup: impl Fn(&mut Kit) -> u32) {
    let mut k = kit(mode);
    let id = setup(&mut k);
    let count = k.h.on_board(|b| b.list.tasks.len());
    enter(&mut k, mode);
    k.look(0);
    let said = format!("{mode} {closes}");
    // Until then it has a named time, not only a line that says so.
    assert!(
        k.asked(id).is_some() || k.w.wake.moves.due().is_some(),
        "{said}"
    );
    k.look(21);
    if mode == "off" {
        assert!(k.w.queue.is_empty(), "{said}");
    } else {
        assert_eq!(k.checks(), [id], "{said}");
        if closes {
            let at = k.at * 1000;
            let revision = k.h.on_board(|b| {
                let old = b.list.task(id).unwrap().clone();
                let change = task_list::Change {
                    status: Some(Status::Done),
                    note: Some("Opened the export, 12 rows".into()),
                    ..Default::default()
                };
                let worker = task_list::WorkerView::default();
                task_list::agent_update(&mut b.list, id, old.revision, change, worker, at)
                    .unwrap()
                    .task
                    .revision
            });
            let done = json!({"task":id,"revision":revision,"status":"done"});
            k.end_turn(Some(("task_update", done)), TurnState::Completed);
        } else {
            k.prose_twice(id);
        }
    }
    k.look(0);
    let end = k.get(id);
    if closes && mode != "off" {
        assert_eq!((end.status, end.set_by), (Status::Done, SetBy::Agent));
        assert!(!end.note.is_empty(), "{said}");
    } else {
        let asked = end.decision.as_ref().unwrap();
        assert!(end.pending() && asked.choices.len() >= 2, "{said}");
        assert!(asked.question.ends_with('?'), "{said}");
        assert!(!asked.question.contains("terminal"), "{said}");
    }
    // Days later, and after one more start, nothing was added or repeated.
    for _ in 0..3 {
        k.look(86400);
    }
    k.restart();
    k.settle();
    assert_eq!(k.get(id), end, "{said}");
    assert_eq!(k.h.on_board(|b| b.list.tasks.len()), count, "{said}");
    assert!(k.w.queue.is_empty(), "{said}");
    let words = notices(&k.w).join("\n");
    assert!(!words.contains("Continue with Coordinator"), "{words}");
}

fn every(setup: impl Fn(&mut Kit) -> u32) {
    for mode in MODES {
        for closes in [false, true] {
            play(mode, closes, &setup);
        }
    }
}

/// Task 14 as an earlier version left it: its last worker had reported.
fn disconnected(k: &mut Kit) -> u32 {
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.event(id, WorkerEvent::ReportedDone { run: "oak".into() });
    k.work("oak", ("ended", false, 0));
    k.h.on_board(|b| {
        let task = b.list.tasks.iter_mut().find(|t| t.id == id).unwrap();
        (task.status, task.note, task.decision) = (Status::NeedsYou, LOST.into(), None);
    });
    id
}

#[test]
fn a_disconnected_worker_that_had_reported() {
    every(disconnected);
}

#[test]
fn a_refused_request_to_verify_and_close_it() {
    every(|k| {
        let id = disconnected(k);
        let at = k.at * 1000;
        let same = k.h.on_board(|b| {
            let named = [u64::from(id)];
            let said = "verify #1 and close it";
            task_list::record_request(&mut b.list, said, (1, &format!("turn-{at}")), at, &named)
                .unwrap()
        });
        assert_eq!(same, id, "no task #17");
        id
    });
}

#[test]
fn a_waiting_task_that_nobody_works_on() {
    every(|k| {
        let at = k.at * 1000;
        let said = "Verify the export and close its task";
        k.h.on_board(|b| {
            task_list::record_request(&mut b.list, said, (1, &format!("turn-{at}")), at, &[])
                .unwrap()
        })
    });
}

#[test]
fn a_failed_start_tried_again_under_its_name() {
    every(|k| {
        let id = k.task(Status::Planned, "");
        let at = k.at * 1000;
        k.h.on_board(|b| {
            for (run, reason, taken) in [
                ("oak", "The agent is not installed", false),
                ("oak-2", "A worker named oak exists", true),
            ] {
                task_list::link_failed(&mut b.list, id, run, reason, taken, true, at).unwrap();
            }
        });
        k.work("oak-2", ("failed", false, 0));
        // The cause stays on the card, not the name.
        assert_eq!(k.get(id).note, "The agent is not installed");
        id
    });
}

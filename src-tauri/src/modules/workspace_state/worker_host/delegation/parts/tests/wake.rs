//! The wake of a worker whose turn ended before its parts did.

use super::super::wake::{Look, Seen};
use super::*;
use crate::modules::workspace_state::coordinator_bot::{ChatItem, SpaceKey};
use tyller_control_protocol::hook::HookKind;

const NOW: u64 = 10_000_000;

/// "lead" has the parts "rows" and "header", and its hooks report to Tyller.
fn split() -> Workers {
    let mut host = host();
    for name in ["rows", "header"] {
        let id = add(&mut host, name, Some(1));
        run(&mut host, id, name);
    }
    lead(&mut host).talk.seen("s-1");
    host
}

fn lead(host: &mut Workers) -> &mut Live {
    host.live.get_mut("lead").unwrap()
}

fn hook(host: &mut Workers, kind: HookKind) {
    lead(host).hands.event(kind, NOW - 60_000);
}

fn look_at(host: &mut Workers, seen: Seen, now: u64) -> Look {
    for run in host.live.values_mut() {
        run.updated_at = run.updated_at.min(NOW - 60_000);
    }
    host.wake_leaders(&HashSet::from([SPACE.to_owned()]), |_| seen, now)
}

fn look(host: &mut Workers) -> Look {
    look_at(host, Seen::default(), NOW)
}

/// The one message that is typed now.
fn typed(host: &mut Workers) -> String {
    let mut found = look(host).typing;
    assert_eq!(found.len(), 1);
    let typing = found.remove(0);
    assert_eq!((typing.run.as_str(), typing.pty), ("lead", 100));
    typing.text
}

fn sent(host: &mut Workers) {
    host.woken("lead", 100, TypeBrief::Sent);
}

fn quiet(host: &mut Workers) -> bool {
    look(host).typing.is_empty()
}

/// The chat's Coordinator leads the Space instead of the terminal.
fn chat(host: &mut Workers) {
    let key = SpaceKey {
        id: SPACE.into(),
        root: "/work".into(),
    };
    let owner = Owner::Bot(key, 5);
    host.coordinators.clear();
    host.bots.insert(SPACE.into(), Board::new(owner.clone(), 5));
    for run in host.live.values_mut() {
        run.coordinator = Some(owner.clone());
    }
}

/// What the Coordinator is told now.
fn told(host: &mut Workers) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let board = host.bots.get_mut(SPACE).unwrap();
    let owner = board.owner.clone();
    board
        .events
        .take(dir.path(), &owner)
        .map(|batch| {
            let items = batch.test_items().iter();
            items
                .filter_map(|item| match item {
                    ChatItem::Worker { summary, .. } => Some(summary.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn an_idle_parent_is_woken_once_for_each_report() {
    let mut host = split();
    hook(&mut host, HookKind::Stop);
    assert!(quiet(&mut host), "its parts still work");
    report(&mut host, "rows", "done", "Rows are ready");
    let text = typed(&mut host);
    assert!(text.contains("Part #2 by worker rows"), "{text}");
    assert!(text.contains("Rows are ready") && text.contains("Still open: #3"));
    assert!(quiet(&mut host), "it is being typed");
    sent(&mut host);
    assert!(quiet(&mut host));
    hook(&mut host, HookKind::Stop);
    assert!(quiet(&mut host), "the same report is not told twice");
    report(&mut host, "header", "question", "Which columns?");
    let text = typed(&mut host);
    assert!(text.contains("Which columns?") && !text.contains("Rows are ready"));
}

#[test]
fn reports_that_arrive_together_are_one_message_and_the_last_says_so() {
    let mut host = split();
    hook(&mut host, HookKind::Prompt);
    report(&mut host, "rows", "failed", "No access");
    assert!(quiet(&mut host), "not in the middle of a turn");
    // One leaves without a report.
    host.leave("header", None);
    assert!(quiet(&mut host));
    hook(&mut host, HookKind::Stop);
    let text = typed(&mut host);
    assert!(text.contains("No access") && text.contains("ended without a result"));
    assert!(text.contains("All parts are in."), "{text}");
}

#[test]
fn a_parent_that_read_its_reports_is_left_alone() {
    let mut host = split();
    report(&mut host, "rows", "done", "Ready");
    let revision = revision(&host.tasklists, 2);
    host.tasklists
        .update_person(SPACE, 2, revision, change(Status::Done), 9)
        .unwrap();
    hook(&mut host, HookKind::Stop);
    assert!(quiet(&mut host), "it has closed that part");
    report(&mut host, "header", "done", "Ready");
    let called = Seen {
        contact: NOW - 1_000,
        ..Default::default()
    };
    let found = look_at(&mut host, called, NOW);
    assert!(found.typing.is_empty(), "agent_wait tells it");
    assert_eq!(found.again, Some(NOW + 4_000));
}

#[test]
fn a_person_in_the_terminal_is_never_typed_over() {
    let mut host = split();
    chat(&mut host);
    hook(&mut host, HookKind::Stop);
    report(&mut host, "rows", "done", "Ready");
    lead(&mut host).hands.typed_at = NOW - 10_000;
    let found = look(&mut host);
    assert!(found.typing.is_empty());
    assert_eq!(found.again, Some(NOW + 110_000));
    // They sent it, and the turn that it began is over.
    lead(&mut host).hands.sent_at = NOW - 10_000;
    typed(&mut host);
    // A key at the last moment: nothing was written, so it is tried again.
    host.woken("lead", 100, TypeBrief::Typed);
    lead(&mut host).hands.typed_at = NOW - 1_000;
    assert!(quiet(&mut host));
    assert!(told(&mut host).is_empty());
    // The words stay there and nobody types: the Coordinator goes on.
    let later = look_at(&mut host, Seen::default(), NOW + 130_000);
    assert!(later.typing.is_empty());
    assert!(told(&mut host)[0].contains("lead · idle · "));
}

#[test]
fn without_a_way_to_wake_it_the_coordinator_hears_at_once() {
    let mut host = split();
    chat(&mut host);
    lead(&mut host).talk = Default::default();
    report(&mut host, "rows", "done", "Rows are ready");
    let prints = Seen {
        output: NOW - 1_000,
        ..Default::default()
    };
    assert_eq!(look_at(&mut host, prints, NOW).again, Some(NOW + 19_000));
    assert!(told(&mut host).is_empty(), "it works");
    assert!(quiet(&mut host));
    let heard = told(&mut host);
    assert!(heard[0].contains("Rows are ready"), "{heard:?}");
    assert!(quiet(&mut host) && told(&mut host).is_empty(), "once");

    let mut host = split();
    chat(&mut host);
    hook(&mut host, HookKind::Stop);
    report(&mut host, "rows", "done", "Rows are ready");
    typed(&mut host);
    host.woken("lead", 100, TypeBrief::Pasted);
    assert_eq!(told(&mut host).len(), 1, "typing failed");
}

#[test]
fn an_agent_that_a_person_drives_gets_it_as_its_next_prompt() {
    let mut host = split();
    lead(&mut host).provider = "test-agent".into();
    lead(&mut host).talk = Default::default();
    report(&mut host, "rows", "done", "Rows are ready");
    assert!(quiet(&mut host));
    let paste = lead(&mut host).paste.clone().unwrap();
    assert!(paste.contains("Rows are ready"));
    assert_eq!(run_status(&host.live["lead"]), "waiting_paste");
}

#[test]
fn a_parent_that_stops_again_goes_to_the_coordinator() {
    let mut host = split();
    chat(&mut host);
    hook(&mut host, HookKind::Stop);
    report(&mut host, "rows", "done", "Ready");
    report(&mut host, "header", "done", "Ready");
    typed(&mut host);
    sent(&mut host);
    hook(&mut host, HookKind::Stop);
    assert!(quiet(&mut host));
    assert!(told(&mut host)[0].contains("None of its parts is running"));
    let row = delegation::public_run("lead", &host.live["lead"], &Settings::default());
    assert_eq!(row["status"], "idle", "agent_wait ends on this");
    let past = continuation::Past::of("lead", &host.live["lead"]).unwrap();
    assert!(!past.busy, "a follow-up may go on in its conversation");
    assert!(quiet(&mut host) && told(&mut host).is_empty(), "once");
}

#[test]
fn a_silent_terminal_coordinator_leaves_one_question_for_the_split_task() {
    let mut host = split();
    let ptys = PtyState::default();
    let stuck = |host: &Workers, seen: u64| {
        let (found, again) = host.stuck_parents(&ptys, |_, _| seen, NOW);
        (found.iter().map(|s| s.task).collect::<Vec<_>>(), again)
    };
    // A part asks the owner, so that question moves the task.
    let part = host.live.get_mut("header").unwrap();
    part.ask(&json!({"message":"Which?","recipient":"person"}), true);
    part.report_state = Some("question".into());
    assert_eq!(stuck(&host, 0), (vec![], None));
    host.leave("header", None);
    // Its terminal still prints: it is the next mover until it is silent.
    assert_eq!(stuck(&host, NOW - 20_000), (vec![], Some(NOW + 100_000)));
    assert_eq!(stuck(&host, 0), (vec![1], None), "one for task and parts");
    let run = lead(&mut host);
    run.set_report_state("Ready", None, Some("done"));
    assert_eq!(stuck(&host, 0), (vec![], None), "a result to check");
    lead(&mut host).set_report_state("No", None, Some("failed"));
    assert_eq!(stuck(&host, 0).0, [1]);
    host.coordinators.get_mut(SPACE).unwrap().live = false;
    assert_eq!(
        stuck(&host, 0),
        (vec![], None),
        "the chat or a restart asks"
    );
}

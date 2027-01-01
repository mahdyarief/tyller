//! A wait that only a note explains gets one hint on day three, and no turn.
use super::*;
use crate::modules::github::{GithubCheckState as Checks, GithubState as State};

const DAY: u64 = 86400;
const AT: u64 = 2_000_000_000;

fn row(revision: u64, change: serde_json::Value) -> serde_json::Value {
    let mut row = json!({"id":5,"revision":revision,"personRevision":0,"title":"Order","status":"waiting",
        "setBy":"person","next":"coordinator","note":"The shop confirms the order","updatedAt":AT * 1000});
    let fields = change.as_object().unwrap().clone();
    row.as_object_mut().unwrap().extend(fields);
    row
}
fn set(h: &Fake, row: serde_json::Value) {
    *h.tasks.lock().unwrap() = vec![row];
}
fn waiting() -> (tempfile::TempDir, Context, Writer, Arc<Fake>) {
    let (dir, c, mut w, h) = setup(false);
    set(&h, row(3, json!({})));
    assert!(w.watch_waits(&*h, AT + 60).unwrap());
    (dir, c, w, h)
}
fn hints(w: &Writer) -> usize {
    let start = "Reminder · Task #5 · No change for 3 days";
    notices(w).iter().filter(|l| l.starts_with(start)).count()
}
fn read(w: &mut Writer, h: &Fake, c: &Context, head: &str, state: State, checks: Checks) {
    let link = "https://github.com/o/r/pull/12".into();
    let seen = pr::Seen {
        number: 12,
        state,
        head: head.into(),
        checks: Some(checks),
    };
    let ask = PullAsk { task: 5, link };
    w.note_pull(h, c, ask, seen, AT).unwrap();
}

#[test]
fn day_three_is_told_once_also_across_a_restart_and_costs_no_turn() {
    let (_dir, c, mut w, h) = waiting();
    assert_eq!(w.wake.reminders.due(), Some(AT + 3 * DAY));
    assert!(w.wake.holds().is_empty(), "a hint never blocks closing");
    assert!(w.wake.open_ends().is_empty());
    assert!(!w.watch_waits(&*h, AT + DAY).unwrap());
    assert!(!w.remind(&*h, AT + 3 * DAY - 1).unwrap());
    drop(w);
    let mut w = open(&c);
    // Tyller was closed for longer than a promise would last.
    assert!(w.remind(&*h, AT + 20 * DAY).unwrap());
    assert_eq!(hints(&w), 1);
    assert_eq!(w.wake.reminders.told().len(), 1);
    let ends = json!(w.wake.open_ends()).to_string();
    assert!(ends.contains("The shop confirms the order"), "{ends}");
    let end = Reminding {
        task: 5,
        revision: 3,
        due: 0,
        reason: String::new(),
    };
    w.set_reminder(&*h, &c, end, AT).unwrap();
    drop(w);
    let mut w = open(&c);
    for days in [21, 30, 60] {
        assert!(!w.watch_waits(&*h, AT + days * DAY).unwrap());
        assert!(!w.remind(&*h, AT + days * DAY).unwrap());
    }
    assert_eq!((hints(&w), w.queue.len(), w.wake.spent.len()), (1, 0, 0));
    assert_eq!(h.starts.load(SeqCst), 0);
}

#[test]
fn an_interrupted_wait_starts_over() {
    let (_dir, _c, mut w, h) = waiting();
    // Nobody looked before the due time, so the last check must see it.
    set(&h, row(4, json!({"status":"in_progress","next":"worker"})));
    w.remind(&*h, AT + 3 * DAY).unwrap();
    assert_eq!(hints(&w), 0);
    assert!(w.wake.reminders.status().is_empty());
    let again = (AT + 4 * DAY) * 1000;
    set(&h, row(5, json!({"updatedAt":again})));
    assert!(w.watch_waits(&*h, AT + 4 * DAY + 5).unwrap());
    assert_eq!(w.wake.reminders.due(), Some(AT + 7 * DAY));
    assert!(w.remind(&*h, AT + 7 * DAY).unwrap());
    assert_eq!(hints(&w), 1);
}

#[test]
fn a_wait_that_something_else_ends_gets_no_hint() {
    let (_dir, c, mut w, h) = setup(false);
    for other in [
        json!({"setBy":"tyller"}),
        json!({"next":"worker"}),
        json!({"next":"owner"}),
        json!({"status":"needs_you"}),
        json!({"status":"planned"}),
        // Who holds it is unknown, so nothing is claimed about it.
        json!({"setBy":null}),
    ] {
        set(&h, row(3, other.clone()));
        assert!(!w.watch_waits(&*h, AT).unwrap(), "{other}");
    }
    // A reminder that somebody asked for stands beside it, and holds again.
    set(&h, row(3, json!({})));
    assert!(w.watch_waits(&*h, AT).unwrap());
    let remind = Reminding {
        task: 5,
        revision: 3,
        due: AT + DAY,
        reason: "Call the shop".into(),
    };
    w.set_reminder(&*h, &c, remind, AT).unwrap();
    assert!(!w.watch_waits(&*h, AT).unwrap());
    let status = w.wake.reminders.status();
    assert_eq!(status.iter().filter(|r| r.check_back).count(), 1);
    assert_eq!((status.len(), w.wake.reminders.due()), (2, Some(AT + DAY)));
    assert_eq!(w.wake.holds().len(), 1);
}

#[test]
fn an_old_wait_counts_from_now_and_a_cut_row_keeps_its_hint() {
    let (_dir, _c, mut w, h) = setup(false);
    set(&h, row(3, json!({})));
    let late = AT + 40 * DAY;
    assert!(w.watch_waits(&*h, late).unwrap());
    assert_eq!(w.wake.reminders.due(), Some(late + 3 * DAY));
    let cut = json!({"id":5,"title":"Order","status":"waiting","revision":3,"personRevision":0,
        "next":"coordinator","cut":true});
    set(&h, cut);
    assert!(!w.watch_waits(&*h, late + 1).unwrap());
    assert_eq!(w.wake.reminders.due(), Some(late + 3 * DAY));
}

/// CI stalls and passes after somebody repaired it. Tyller watches nothing, so
/// the owner reads the pull request, and only an authorized repair starts work.
#[test]
fn a_stalled_check_gives_one_hint_and_one_close_without_a_repair() {
    let (_dir, c, mut w, h) = waiting();
    set(&h, row(4, json!({"note":"CI runs on the pull request"})));
    read(&mut w, &h, &c, "aaaaaaaa", State::Draft, Checks::Running);
    assert!(w.watch_waits(&*h, AT + 60).unwrap());
    assert!(w.remind(&*h, AT + 3 * DAY).unwrap());
    assert!(w.wake.reminders.status()[0]
        .reason
        .contains("Refresh pull request #12"));
    // Failed twice, then a new commit passed: a reading starts no worker or turn.
    read(&mut w, &h, &c, "aaaaaaaa", State::Open, Checks::Failed);
    assert!(w.wake.reminders.status().is_empty(), "the owner looked");
    read(&mut w, &h, &c, "bbbbbbbb", State::Open, Checks::Failed);
    read(&mut w, &h, &c, "cccccccc", State::Open, Checks::Passed);
    assert_eq!(w.wake.holds().len(), 1, "passed is not merged");
    read(&mut w, &h, &c, "cccccccc", State::Merged, Checks::Passed);
    assert!(w.wake.holds().is_empty());
    pass(&mut w, &h);
    assert!(w.queue.is_empty() && h.starts.load(SeqCst) == 0);
    // The task closes, and no hint is left to tell.
    h.tasks.lock().unwrap().clear();
    assert!(w.watch_waits(&*h, AT + 4 * DAY).unwrap());
    assert!(w.wake.reminders.status().is_empty());
    assert!(!w.remind(&*h, AT + 9 * DAY).unwrap());
    assert_eq!(hints(&w), 1);
}

#[test]
fn a_snoozed_wait_gives_no_hint_before_it_ends() {
    let (_dir, _c, mut w, h) = waiting();
    set(&h, row(3, json!({"snoozedHours":100})));
    assert!(w.watch_waits(&*h, AT + DAY).unwrap());
    assert_eq!(w.wake.reminders.due(), None);
    set(&h, row(3, json!({})));
    assert!(w.watch_waits(&*h, AT + 5 * DAY).unwrap());
    assert_eq!(w.wake.reminders.due(), Some(AT + 8 * DAY));
}

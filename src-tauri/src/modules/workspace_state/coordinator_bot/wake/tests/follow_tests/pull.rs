//! GitHub is asked only by a person, and the same answer is told once.
use super::*;
use crate::modules::github::{GithubCheckState as Checks, GithubState as State};
use pr::Seen;

const LINK: &str = "https://github.com/o/r/pull/12";

fn ask() -> PullAsk {
    PullAsk {
        task: 5,
        link: LINK.into(),
    }
}
fn seen(head: &str, state: State, checks: Option<Checks>) -> Seen {
    Seen {
        number: 12,
        state,
        head: head.into(),
        checks,
    }
}
fn lines(w: &Writer) -> Vec<String> {
    let records = w.since(0).unwrap().into_iter();
    records
        .filter_map(|r| match r.item {
            ChatItem::Worker { summary, .. } if summary.starts_with("Pull request") => {
                Some(summary)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_failure_is_told_once_per_commit_and_starts_no_turn() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let mut note = |head, state, checks| {
        w.note_pull(&*h, &c, ask(), seen(head, state, checks), 9)
            .unwrap();
        (lines(&w).len(), w.queue.len(), w.wake.spent.len())
    };
    assert_eq!(
        note("aaaaaaaa1", State::Open, Some(Checks::Failed)),
        (1, 0, 0)
    );
    assert_eq!(
        note("aaaaaaaa1", State::Open, Some(Checks::Failed)),
        (1, 0, 0)
    );
    // A new commit makes the old checks say nothing.
    assert_eq!(
        note("bbbbbbbb2", State::Open, Some(Checks::Running)),
        (2, 0, 0)
    );
    assert_eq!(
        note("bbbbbbbb2", State::Open, Some(Checks::Failed)),
        (3, 0, 0)
    );
    let status = w.wake.pulls.status();
    assert_eq!((status.len(), &status[0].head[..]), (1, "bbbbbbbb2"));
    assert!(lines(&w)[2].contains("checks failed at bbbbbbb · Task #5"));
}

#[test]
fn a_merge_ends_its_own_reminder_and_leaves_another_one() {
    for (reason, left) in [("Pull request #12", 0), ("Ask the designer", 1)] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        let at = now();
        let remind = Reminding {
            task: 5,
            revision: 1,
            due: at + 60,
            reason: reason.into(),
        };
        w.set_reminder(&*h, &c, remind, at).unwrap();
        w.note_pull(&*h, &c, ask(), seen("a", State::Merged, None), at)
            .unwrap();
        assert_eq!(w.wake.reminders.status().len(), left, "{reason}");
        assert_eq!(w.remind(&*h, at + 60).unwrap(), left == 1);
    }
}

#[test]
fn an_answer_that_comes_too_late_is_not_kept() {
    let (_dir, _c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let device = Principal::Device("phone".into(), 1).context(&w);
    h.revoked.store(true, SeqCst);
    let late = w.note_pull(&*h, &device, ask(), seen("a", State::Open, None), 9);
    assert_eq!(late, Err(STALE.into()));
    assert!(w.wake.pulls.status().is_empty() && lines(&w).is_empty());
    let view = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    assert!(!permitted(&view, &ChatAction::ReadPull(ask())));
}

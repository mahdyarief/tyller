//! Shared PR reads and admission by the Space writer.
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
fn a_merge_keeps_human_reminders_regardless_of_their_text() {
    for reason in ["Pull request #12", "Ask the designer"] {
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
        assert_eq!(w.wake.reminders.status().len(), 1, "{reason}");
        assert!(w.remind(&*h, at + 60).unwrap());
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

#[test]
fn two_required_pulls_survive_both_orders_and_restart() {
    for numbers in [[12, 13], [13, 12]] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        for number in numbers {
            let ask = PullAsk {
                task: 5,
                link: format!("#{number}"),
            };
            let state = if number == 12 {
                State::Open
            } else {
                State::Merged
            };
            let mut read = seen("a", state, Some(Checks::Passed));
            read.number = number;
            w.note_pull(&*h, &c, ask, read, 9).unwrap();
        }
        drop(w);
        let w = open(&c);
        assert!(
            w.wake
                .holds()
                .iter()
                .any(|h| h.kind == closing::HoldKind::Pull(12)),
            "{numbers:?}"
        );
        assert_eq!(w.wake.pulls.status().len(), 2);
    }
}

use crate::modules::github::checks::{self, Batch, Request};

struct Reader {
    // Only serialize the instantaneous checks. Two try_lock probes must not
    // mistake one another for a writer guarding the network request.
    probe: Mutex<()>,
    slot: Mutex<Writer>,
    host: Arc<Fake>,
    source: checks::tests::Fake,
    links: Mutex<Vec<String>>,
    revision: AtomicUsize,
}

impl pr::Fixture for Reader {
    fn task(&self, c: &Context, ask: &PullAsk) -> Result<(u64, Vec<String>), String> {
        if !self.host.current(c, &ChatAction::ReadPull(ask.clone())) {
            return Err(STALE.into());
        }
        Ok((
            self.revision.load(SeqCst) as u64,
            self.links.lock().unwrap().clone(),
        ))
    }
    fn read(&self, request: Request, link: &str) -> Result<Batch, String> {
        {
            let _probe = self.probe.lock().unwrap();
            assert!(
                self.slot.try_lock().is_ok(),
                "no writer lock during the read"
            );
        }
        checks::tests::read(&self.source, request, Some(link))
    }
    fn commit(&self, c: Context, reading: &pr::ResultRead) -> Result<ChatReply, String> {
        let mut w = self.slot.lock().unwrap();
        reading.accept(self, &mut w, &c, true)?;
        Ok(ChatReply::Changed {
            change: w.refresh()?,
        })
    }
}

fn reader(w: Writer, host: Arc<Fake>) -> Reader {
    Reader {
        probe: Mutex::new(()),
        slot: Mutex::new(w),
        host,
        source: Default::default(),
        links: Mutex::new(vec![LINK.into(), "#12".into()]),
        revision: AtomicUsize::new(1),
    }
}

#[test]
fn refresh_aliases_are_quiet_and_offline_retains_the_last_success_after_restart() {
    let (_d, c, w, h) = setup(false);
    let app = reader(w, h);
    let refresh = |ask| {
        let ctx = Principal::from(&c).context(&app.slot.lock().unwrap());
        pr::refresh(&app, ctx, ask)
    };
    refresh(ask()).unwrap();
    refresh(PullAsk {
        task: 5,
        link: "#12".into(),
    })
    .unwrap();
    let last = {
        let w = app.slot.lock().unwrap();
        assert_eq!(lines(&w).len(), 1);
        assert!(w.queue.is_empty() && w.wake.spent.is_empty());
        let status = w.wake.pulls.status();
        assert_eq!(status.len(), 1);
        status[0].at
    };
    app.source.states.lock().unwrap().clear();
    assert_eq!(refresh(ask()).err().as_deref(), Some("github_unavailable"));
    drop(app);
    let w = open(&c);
    let saved = w.wake.pulls.reads();
    assert!(saved[0].stale);
    assert_eq!(saved[0].last_success, Some(last));
    assert_eq!(w.wake.pulls.status()[0].head, "a".repeat(40));
    assert_eq!(lines(&w).len(), 1);
}

#[test]
fn timer_admission_rechecks_identity_revision_links_grant_and_generation() {
    let (_d, _c, w, h) = setup(false);
    let app = reader(w, h);
    let mut c = Principal::Device("phone".into(), 1).context(&app.slot.lock().unwrap());
    let a = pr::check(&app, &c, &ask(), 1).unwrap();
    *app.source.head.lock().unwrap() = "b".repeat(40);
    let b = pr::check(&app, &c, &ask(), 1).unwrap();
    let apply =
        |read: &pr::ResultRead, c: &Context| read.apply(&app, &mut app.slot.lock().unwrap(), c);
    apply(&b, &c).unwrap();
    assert!(apply(&a, &c).is_err());
    let old = pr::check(&app, &c, &ask(), 1).unwrap();
    app.revision.store(2, SeqCst);
    assert!(apply(&old, &c).is_err());
    app.revision.store(1, SeqCst);
    c.activation += 1;
    assert!(apply(&old, &c).is_err());
    c.activation -= 1;
    app.links.lock().unwrap().pop();
    assert!(apply(&old, &c).is_err());
    app.links.lock().unwrap().push("#12".into());
    app.host.revoked.store(true, SeqCst);
    assert!(apply(&old, &c).is_err());
    assert!(pr::check(&app, &c, &ask(), 1).is_err());
    let w = app.slot.lock().unwrap();
    assert_eq!(w.wake.pulls.status()[0].head, "b".repeat(40));
    assert!(lines(&w).is_empty() && w.queue.is_empty());
    assert_eq!(app.host.starts.load(SeqCst), 0);
}

#[test]
fn a_first_failure_has_no_fake_status_and_legacy_success_is_marked_stale() {
    let (_d, c, w, h) = setup(false);
    let app = reader(w, h);
    app.source.unknown.store(true, SeqCst);
    let read = pr::check(&app, &c, &ask(), 1).unwrap();
    assert!(!read.available());
    let mut w = app.slot.lock().unwrap();
    read.apply(&app, &mut w, &c).unwrap();
    assert!(w.wake.pulls.status().is_empty());
    assert!(w.wake.pulls.reads()[0].last_success.is_none());
    let old:pr::Pulls=serde_json::from_value(json!({"5":{"link":"#12","seen":{"number":12,"state":"open","head":"a","checks":null},"at":7}})).unwrap();
    assert_eq!(old.status()[0].at, 7);
    assert!(old.reads()[0].stale);
}

#[test]
fn a_passive_check_keeps_the_other_alias_until_the_last_link_is_gone() {
    let (_dir, c, w, h) = setup(false);
    let app = reader(w, h);
    let save = |ask| {
        let read = pr::check(&app, &c, &ask, 1).unwrap();
        read.apply(&app, &mut app.slot.lock().unwrap(), &c).unwrap();
    };
    save(ask());
    let other = || PullAsk {
        task: 5,
        link: "#13".into(),
    };
    *app.links.lock().unwrap() = vec!["#12".into(), "#13".into()];
    save(other());
    let before = app.slot.lock().unwrap().wake.pulls.status();
    assert_eq!(before.len(), 2);
    assert!(before
        .iter()
        .any(|r| r.link == "#12" && r.state == State::Open));
    *app.links.lock().unwrap() = vec!["#13".into()];
    save(other());
    let w = app.slot.lock().unwrap();
    assert_eq!(w.wake.pulls.status().len(), 1);
    assert_eq!(w.wake.pulls.status()[0].number, 13);
    assert!(lines(&w).is_empty() && w.queue.is_empty());
}

#[test]
fn an_unknown_repository_cannot_move_a_success_to_a_foreign_url() {
    let (_dir, c, w, h) = setup(false);
    let app = reader(w, h);
    let mut ask = ask();
    let first = pr::check(&app, &c, &ask, 1).unwrap();
    let mut w = app.slot.lock().unwrap();
    first.apply(&app, &mut w, &c).unwrap();
    drop(w);
    ask.link = "https://github.com/another/project/pull/12".into();
    app.links.lock().unwrap().push(ask.link.clone());
    app.source.unknown.store(true, SeqCst);
    let failure = pr::check(&app, &c, &ask, 1).unwrap();
    let mut w = app.slot.lock().unwrap();
    failure.apply(&app, &mut w, &c).unwrap();
    assert_eq!(w.wake.pulls.status().len(), 1);
    assert_eq!(w.wake.pulls.status()[0].link, LINK);
    assert!(w
        .wake
        .pulls
        .reads()
        .iter()
        .any(|r| r.link == ask.link && r.stale && r.last_success.is_none()));
}

#[test]
fn explicit_refresh_does_not_consume_a_matching_human_reminder() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    let at = now();
    w.set_reminder(
        &*h,
        &c,
        Reminding {
            task: 5,
            revision: 1,
            due: at + 60,
            reason: "Pull request #12".into(),
        },
        at,
    )
    .unwrap();
    let app = reader(w, h);
    app.source.states.lock().unwrap().insert(12, State::Merged);
    pr::refresh(&app, c, ask()).unwrap();
    let mut w = app.slot.lock().unwrap();
    assert_eq!(w.wake.reminders.status().len(), 1);
    assert!(w.remind(&*app.host, at + 60).unwrap());
}
mod integration;

#[test]
fn failed_verification_cannot_relabel_a_legacy_short_head_with_a_new_repository() {
    let (_dir, c, mut w, h) = setup(false);
    w.wake.pulls = serde_json::from_value(json!({
        "5":{"link":"#12","seen":{"number":12,"state":"merged","head":"old","checks":null},"at":12}
    }))
    .unwrap();
    let app = reader(w, h);
    app.source.states.lock().unwrap().clear();
    let ask = PullAsk {
        task: 5,
        link: "#12".into(),
    };
    let answer = pr::check(&app, &c, &ask, 1).unwrap();
    let mut w = app.slot.lock().unwrap();
    answer.apply(&app, &mut w, &c).unwrap();
    assert!(w.wake.pulls.status().is_empty());
    assert!(w.wake.pulls.reads()[0].last_success.is_none());
}

//! Every open task has something that moves it, also when nobody writes again.
use super::super::super::board::Board;
use super::super::super::budget::CLOCK;
use super::*;
use crate::modules::workspace_state::task_list::{
    self, person_create, Change, SetBy, Status, TaskList, WorkerEvent, WorkerView,
};

const MIN: u64 = 60;
const HOUR: u64 = 3600;
const DAY: u64 = 86400;

/// With one test thread the next test runs on this one, so it gets the real clock back.
struct Clock;
impl Drop for Clock {
    fn drop(&mut self) {
        CLOCK.set(None);
    }
}

/// One Space over time. Only `at` moves the clock.
pub(super) struct Kit {
    _dir: tempfile::TempDir,
    _clock: Clock,
    pub c: Context,
    pub w: Writer,
    pub h: Arc<Fake>,
    pub at: u64,
}

impl Kit {
    pub fn new(on: bool) -> Self {
        CLOCK.set(None);
        let (dir, c, mut w, h) = setup(on);
        let at = now();
        CLOCK.set(Some(at));
        let board = Board {
            list: TaskList::new(),
            workers: HashMap::new(),
            at,
            closed: false,
            cut: false,
        };
        *h.board.lock().unwrap() = Some(board);
        // The owner has written in this chat once.
        w.wake = serde_json::from_value({
            let mut saved = serde_json::to_value(&w.wake).unwrap();
            saved["moves"]["used"] = true.into();
            saved
        })
        .unwrap();
        w.wake.save(&w).unwrap();
        let _dir = dir;
        Self {
            _dir,
            _clock: Clock,
            c,
            w,
            h,
            at,
        }
    }
    /// A task as the Coordinator makes it.
    pub fn task(&self, status: Status, note: &str) -> u32 {
        let at = self.at * 1000;
        self.h.on_board(|b| {
            let id = task_list::create(&mut b.list, "Export", "", at).unwrap().id;
            let change = Change {
                status: Some(status),
                note: Some(note.into()),
                ..Default::default()
            };
            let worker = WorkerView::default();
            task_list::agent_update(&mut b.list, id, 1, change, worker, at + 1).unwrap();
            id
        })
    }
    pub fn event(&self, id: u32, event: WorkerEvent) {
        let at = self.at * 1000;
        self.h
            .on_board(|b| task_list::worker_event(&mut b.list, id, event, true, at).unwrap());
    }
    /// A live worker of the Coordinator.
    pub fn start(&self, id: u32, run: &str) {
        self.event(id, WorkerEvent::Started { run: run.into() });
        self.work(run, ("running", true, self.at));
        let owner = Owner::Bot(self.c.space.clone(), self.c.activation);
        delegation::approved(
            &self.c.workspace,
            Some(&owner),
            id,
            run,
            Some(&self.c.caller),
            false,
        );
    }
    pub fn work(&self, run: &str, worker: (&'static str, bool, u64)) {
        self.h.on_board(|b| b.workers.insert(run.into(), worker));
    }
    pub fn end(&self, id: u32, run: &str) {
        self.work(run, ("ended", false, 0));
        let (run, reason) = (run.into(), None);
        self.event(id, WorkerEvent::Ended { run, reason });
    }
    pub fn get(&self, id: u32) -> task_list::Task {
        self.h.on_board(|b| b.list.task(id).unwrap().clone())
    }
    /// One pass of the scheduler, `after` seconds later.
    pub fn look(&mut self, after: u64) {
        self.at += after;
        let at = self.at;
        CLOCK.set(Some(at));
        self.h.on_board(|b| b.at = at);
        self.w.hear_promises().unwrap();
        self.w.watch_waits(&*self.h, at).unwrap();
        self.w.remind(&*self.h, at).unwrap();
        self.w.look_again(&*self.h, false).unwrap();
    }
    /// A signal and the due time that follows it.
    pub fn settle(&mut self) {
        self.look(0);
        self.look(21);
    }
    pub fn checks(&self) -> Vec<u32> {
        let of = |job: &Job| job.review.as_ref().map(|(id, _)| *id);
        self.w.queue.iter().filter_map(of).collect()
    }
    pub fn end_turn(&mut self, tool: Option<(&str, serde_json::Value)>, end: TurnState) {
        turn(&mut self.w, &self.c, tool, end);
    }
    /// The turn that waits ends in prose, and so does the one more check after it.
    pub fn prose_twice(&mut self, id: u32) {
        self.end_turn(None, TurnState::Completed);
        self.settle();
        assert_eq!((self.checks(), self.asked(id)), (vec![id], None));
        assert!(self.w.queue[0]
            .input
            .contains("The last check settled nothing"));
        self.end_turn(None, TurnState::Completed);
    }
    pub fn asked(&self, id: u32) -> Option<String> {
        let task = self.get(id);
        let question = task.decision.as_ref().map(|d| d.question.clone());
        question.filter(|_| task.pending())
    }
    pub fn restart(&mut self) {
        // The journal has one writer, so the old one goes first.
        let (_dir, _, other, _) = setup(false);
        drop(std::mem::replace(&mut self.w, other));
        self.w = open(&self.c);
        self.w.restore_jobs(&*self.h).unwrap();
    }
    pub fn person(&self, id: u32, status: Status) {
        let at = self.at * 1000;
        let change = Change {
            status: Some(status),
            ..Default::default()
        };
        self.h.on_board(|b| {
            let revision = b.list.task(id).unwrap().revision;
            task_list::person_update(&mut b.list, id, revision, change, at).unwrap()
        });
    }
}

#[test]
fn every_open_status_without_an_actor_gets_two_checks_and_then_one_question() {
    for on in [false, true] {
        for (status, note) in [
            (Status::Planned, "Asked for in the chat"),
            (Status::InProgress, "Working on it"),
            (Status::Waiting, ""),
            (Status::NeedsYou, "Worker disconnected"),
        ] {
            let mut k = Kit::new(on);
            let id = k.task(status, note);
            k.look(0);
            assert!(k.w.queue.is_empty(), "a start may still be on its way");
            assert_eq!(k.w.wake.moves.due(), Some(k.at + 20));
            // Many signals and no further chat.
            for _ in 0..4 {
                k.look(7);
            }
            assert_eq!(k.checks(), [id], "{on} {status:?}");
            let job = &k.w.queue[0];
            assert!(job.automatic && job.input.contains("Prose settles nothing"));
            k.prose_twice(id);
            assert_eq!(k.w.wake.spent.len(), 2);
            for _ in 0..3 {
                k.look(MIN);
            }
            assert!(k.w.queue.is_empty());
            let task = k.get(id);
            let asked = task.decision.clone().unwrap();
            assert!(task.pending() && asked.choices.len() == 3);
            assert!(
                asked
                    .question
                    .contains("tried twice and could not go on: it ended its check"),
                "{}",
                asked.question
            );
            for _ in 0..3 {
                k.look(DAY);
            }
            assert_eq!(k.get(id).revision, task.revision, "asked once");
            assert_eq!((k.w.queue.len(), k.w.wake.spent.len()), (0, 2));
        }
    }
}

#[test]
fn what_moves_a_task_leaves_it_alone_until_its_own_time() {
    let mut k = Kit::new(false);
    let worked = k.task(Status::InProgress, "");
    k.start(worked, "oak");
    let parent = k.task(Status::InProgress, "Two steps");
    k.h.on_board(|b| b.list.tasks[0].parent_task = Some(parent));
    let shop = k.task(Status::Waiting, "The shop confirms the order");
    let later = k.task(Status::InProgress, "Look again");
    let at = k.at;
    // The Coordinator said when it looks again.
    let mut saved = serde_json::to_value(&k.w.wake).unwrap();
    saved["reminders"]["tasks"][later.to_string()] = json!({"revision":2,"reason":"The build is done",
        "due":at + 2 * HOUR,"expires":at + 9 * DAY,"by":null,"told":null});
    k.w.wake = serde_json::from_value(saved).unwrap();
    let own = k.h.on_board(|b| {
        person_create(&mut b.list, "Someday", "", at * 1000)
            .unwrap()
            .id
    });
    k.settle();
    assert!(k.w.queue.is_empty() && k.w.wake.moves.due() == Some(at + 30 * MIN));

    // Output keeps a worker alive. Without any it is checked at its own time.
    k.work("oak", ("running", true, at + 20 * MIN));
    k.look(30 * MIN);
    assert!(k.w.queue.is_empty());
    k.look(21 * MIN);
    k.look(21);
    assert_eq!(k.checks(), [worked]);
    assert!(k.w.queue[0].input.contains("silent"));
    k.h.on_board(|b| b.list.tasks[0].status = Status::Done);
    k.end_turn(None, TurnState::Completed);
    k.settle();
    assert_eq!(k.checks(), [parent], "its last step is closed");
    k.h.on_board(|b| b.list.tasks[1].status = Status::Done);
    k.end_turn(None, TurnState::Completed);

    // The named time comes before the three days of a wait without one.
    k.look(2 * HOUR);
    k.look(21);
    assert_eq!(k.checks(), [later]);
    k.h.on_board(|b| b.list.tasks[3].status = Status::Done);
    k.end_turn(None, TurnState::Completed);
    k.look(DAY);
    assert!(k.w.queue.is_empty());
    k.look(2 * DAY);
    k.look(21);
    assert_eq!(k.checks(), [shop]);
    let words = notices(&k.w).join("\n");
    assert!(
        !words.contains("No change for 3 days"),
        "no homework for the owner"
    );
    assert_eq!(k.get(own).revision, 1, "the owner's own plan");
}

#[test]
fn a_crash_before_launch_keeps_the_obligation_and_starts_one_check() {
    for on in [false, true] {
        let mut k = Kit::new(on);
        let id = k.task(Status::InProgress, "");
        k.look(0);
        k.restart();
        k.look(21);
        assert_eq!(k.checks(), [id], "it was saved before anything started");
        k.restart();
        assert!(k.w.queue.is_empty(), "nothing ran, so nothing continues");
        k.settle();
        assert_eq!(k.checks(), [id]);
        assert!(k.w.wake.spent.is_empty());
        k.prose_twice(id);
        k.restart();
        k.settle();
        assert!(k.w.queue.is_empty() && k.asked(id).is_some());
        assert_eq!(k.w.wake.spent.len(), 2);
    }
}

// Only Linux has the computer identity that a continued turn needs.
#[cfg(target_os = "linux")]
#[test]
fn a_restart_during_a_check_goes_on_with_the_same_narrow_tools() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.end(id, "oak");
    k.settle();
    assert_eq!(k.w.queue[0].review, Some((id, "oak".into())));
    let key = k.w.queue.pop_front().unwrap().key;
    k.w.state(&key.turn, TurnState::Running, None).unwrap();
    k.restart();
    assert_eq!(k.w.queue.len(), 1);
    let job = &k.w.queue[0];
    assert!(job.continuing && job.key.turn == key.turn);
    assert_eq!(job.review, Some((id, "oak".into())));
    let job = k.w.queue.pop_front().unwrap();
    k.w.resume_follow(&job);
    let going_on = Some("continuing".into());
    k.w.state(&key.turn, TurnState::Running, going_on).unwrap();
    assert!(
        job.input.contains("Nobody works on this task"),
        "its task again"
    );
    k.w.state(&key.turn, TurnState::Completed, None).unwrap();
    k.settle();
    assert_eq!(k.checks(), [id], "the cut was no try");
    k.end_turn(None, TurnState::Completed);
    k.settle();
    assert!(k.w.queue.is_empty() && k.asked(id).is_some());
}

#[test]
fn concurrent_reports_and_idle_tasks_take_turns() {
    let mut k = Kit::new(false);
    let (a, b) = (k.task(Status::InProgress, ""), k.task(Status::Waiting, ""));
    let c = k.task(Status::InProgress, "");
    k.start(c, "oak");
    k.settle();
    assert_eq!(k.checks(), [a]);
    // A worker reports while the check waits for its turn.
    k.work("oak", ("reported", true, k.at));
    k.event(c, WorkerEvent::ReportedDone { run: "oak".into() });
    let owner = Owner::Bot(k.c.space.clone(), k.c.activation);
    for _ in 0..2 {
        let mut inbox = events::Inbox::default();
        inbox.push("oak", Some(c), "Oak · done · exported".into());
        let batch = inbox.take(&k.c.workspace, &owner).unwrap();
        batch.append(&mut *k.w.journal).unwrap();
        k.look(1);
    }
    assert_eq!(k.checks(), [a]);
    let mut seen = vec![];
    for _ in 0..12 {
        if !k.w.queue.is_empty() {
            seen.push((
                k.checks()[0],
                k.w.queue[0].input.contains("Prose settles nothing"),
            ));
            k.end_turn(None, TurnState::Completed);
        }
        k.look(30);
    }
    // The review of the report was the first try of its task.
    assert_eq!(seen[..2], [(a, true), (c, false)]);
    for (id, checks) in [(a, 2), (b, 2), (c, 1)] {
        let own = seen.iter().filter(|turn| **turn == (id, true));
        assert_eq!(own.count(), checks, "#{id}");
    }
    for id in [a, b, c] {
        assert!(k.asked(id).is_some(), "#{id}");
    }
    assert_eq!(k.w.wake.spent.len(), 6);
}

#[test]
fn only_a_new_fact_allows_another_check() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.settle();
    k.prose_twice(id);
    // The check only wrote a note. That is no new fact.
    k.h.on_board(|b| {
        let note = Some("Still looking".into());
        let change = Change {
            note,
            ..Default::default()
        };
        task_list::agent_update(&mut b.list, id, 2, change, WorkerView::default(), 9).unwrap()
    });
    k.look(0);
    assert!(k.w.queue.is_empty() && k.asked(id).is_some());
    // A new worker ends the question. When it fails, that is one.
    k.start(id, "elm");
    assert!(k.asked(id).is_none());
    k.settle();
    assert!(k.w.queue.is_empty());
    k.end(id, "elm");
    k.settle();
    assert_eq!(k.checks(), [id]);
    k.prose_twice(id);
    k.look(0);
    assert!(k.asked(id).is_some());
    // So is a change by the owner.
    k.person(id, Status::InProgress);
    k.settle();
    assert_eq!(k.checks(), [id]);
}

#[test]
fn a_check_that_moves_the_task_asks_nobody() {
    let mut k = Kit::new(false);
    let id = k.task(Status::Planned, "Asked for in the chat");
    k.settle();
    k.start(id, "oak");
    let started = json!({"proposalId":"p","status":"starting","task":id});
    k.end_turn(Some(("agent_spawn", started)), TurnState::Completed);
    k.settle();
    assert!(k.w.queue.is_empty() && k.asked(id).is_none());
    assert_eq!(k.get(id).set_by, SetBy::Tyller);

    // One that nobody ever had may be left for later, by a receipt only.
    for (status, aside) in [(Status::Planned, true), (Status::InProgress, false)] {
        let id = k.task(status, "Idea");
        k.settle();
        assert_eq!(k.checks(), [id]);
        let planned = json!({"task":id,"revision":2,"status":"planned","question":null});
        k.end_turn(Some(("task_update", planned)), TurnState::Completed);
        if !aside {
            k.settle();
            k.end_turn(None, TurnState::Completed);
        }
        for _ in 0..3 {
            k.work("oak", ("running", true, k.at));
            k.look(HOUR / 4);
        }
        assert!(k.w.queue.is_empty());
        assert_eq!(k.asked(id).is_none(), aside, "{status:?}");
    }
}

/// A worker split a task into two parts, and nobody writes again.
#[test]
fn a_task_and_the_parts_its_worker_split_off_come_back_as_one() {
    // The worker works, is gone, or never reports; so do the ones of its parts.
    for (lead, parts) in [
        (("exited", false), ("reported", true)),
        (("exited", false), ("exited", false)),
        (("failed", true), ("failed", true)),
        (("running", true), ("running", true)),
    ] {
        let mut k = Kit::new(false);
        let task = k.task(Status::InProgress, "");
        k.start(task, "oak");
        for name in ["elm", "fir"] {
            let part = k.task(Status::InProgress, "");
            k.start(part, name);
            k.h.on_board(|b| {
                let part = b.list.tasks.iter_mut().find(|t| t.id == part).unwrap();
                (part.parent_task, part.by_worker) = (Some(task), true);
            });
            k.work(name, (parts.0, parts.1, k.at));
        }
        // While a part shows life, nobody asks about its task.
        k.work("oak", (lead.0, lead.1, k.at));
        k.settle();
        if parts.0 == "running" {
            assert!(k.w.queue.is_empty());
            k.look(31 * MIN);
            k.look(21);
        }
        k.look(21);
        assert_eq!(k.checks(), [task], "{lead:?} {parts:?}");
        k.prose_twice(task);
        for _ in 0..8 {
            k.look(DAY);
        }
        let asked =
            k.h.on_board(|b| b.list.tasks.iter().filter(|t| t.pending()).count());
        assert_eq!(asked, 1, "one decision: {lead:?} {parts:?}");
        assert!(k.get(task).pending());
    }
}

#[test]
fn only_a_report_that_nobody_else_settles_asks_for_a_review() {
    use super::super::super::follow::reviewable;
    assert!(reviewable("rows · done · Twelve rows"));
    for word in ["part done", "part failed", "part question", "part exited"] {
        assert!(!reviewable(&format!("rows · {word} · Twelve rows")));
    }
}

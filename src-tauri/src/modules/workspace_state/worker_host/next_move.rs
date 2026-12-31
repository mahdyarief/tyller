//! Who moves each open task next, read from the full records: the saved list,
//! the live terminals, the open proposals and the finished runs. A status or a
//! note alone names nobody.

use super::super::coordinator_bot::Context;
use super::super::task_list::{self, Reason, SetBy, Task as ListTask};
use super::tasks::Task;
use super::*;

/// A worker without any sign of life for this long no longer counts as working.
pub(crate) const SILENT: u64 = 1800;
/// Nothing in Tyller ends a wait or a terminal that the person uses, so
/// somebody looks at it again after this long.
pub(crate) const AFTER: u64 = 3 * 86400;

const ORPHAN: &str =
    "The chat history of this Space is gone, so nobody works on this task. How should it go on?";

const STUCK: &str = "Its worker stopped without a result and the Coordinator in its terminal does nothing about it, so nobody works on this task. How should it go on?";

/// What moves a task next. Times are Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Next {
    Nobody,
    /// An open question of the owner, or a step that reports its own end.
    Event,
    /// Counts only until then.
    Until(u64),
}

/// One open task as the wake machinery judges it.
pub(crate) struct Open {
    pub task: u32,
    pub revision: u64,
    pub person: u64,
    pub parent: Option<u32>,
    /// The worker of its parent split it off.
    pub part: bool,
    /// The Coordinator took it on.
    pub accepted: bool,
    /// The owner put it aside.
    pub backlog: bool,
    pub planned: bool,
    /// Its note names something outside Tyller, since then.
    pub outside: Option<u64>,
    /// The owner hid it until then.
    pub snoozed: Option<u64>,
    pub run: Option<String>,
    /// What became of the newest worker.
    pub state: String,
    pub next: Next,
    /// What the newest worker last reported.
    pub report: Option<String>,
    /// The task as the Coordinator reads it.
    pub text: Value,
}

impl Open {
    fn orphan(&self) -> bool {
        self.accepted && !self.planned && self.outside.is_none() && self.next == Next::Nobody
    }

    /// Whether the open task it was split from answers for it.
    pub fn belongs(&self, all: &[Open]) -> bool {
        self.part && all.iter().any(|o| Some(o.task) == self.parent)
    }
}

/// The newest worker of a task.
pub(crate) struct Worker {
    pub state: String,
    /// Its terminal still runs.
    pub live: bool,
    /// The person uses it, or somebody else than the chat's Coordinator started it.
    pub by_hand: bool,
    /// The last output, report or start in milliseconds.
    pub seen: u64,
}

impl Worker {
    fn next(&self, now: u64) -> Next {
        let until = |after: u64| {
            let end = self.seen / 1000 + after;
            if end > now {
                Next::Until(end)
            } else {
                Next::Nobody
            }
        };
        match self.state.as_str() {
            _ if !self.live => Next::Nobody,
            "complete" | "reported" | "failed" | "idle" => Next::Nobody,
            _ if self.by_hand => until(AFTER),
            "running" | "waiting_paste" => until(SILENT),
            _ => Next::Nobody,
        }
    }
}

/// `asks`: the person has something to decide about it, and until when.
pub(crate) fn describe(
    task: &ListTask,
    worker: Option<Worker>,
    asks: Option<Next>,
    now: u64,
) -> Open {
    let snoozed = task.snoozed(now * 1000).map(|at| at / 1000);
    let owner = task.pending().then_some(Next::Event);
    let moves = worker.as_ref().map_or(Next::Nobody, |w| w.next(now));
    let next = owner.or(asks).or(snoozed.map(Next::Until)).unwrap_or(moves);
    let state = match &worker {
        Some(w) if w.live && w.state == "running" && next == Next::Nobody => "silent".into(),
        Some(w) => w.state.clone(),
        None => "none".into(),
    };
    let mut text = json!({"id":task.id,"revision":task.revision,"title":task.title,"status":task.status.as_str(),
        "note":task.note,"doneMeans":task.done_means,"ownerSaid":task.owner_said(),"lastWorker":state});
    if let Some(flow) = &task.flow {
        tasks::add_flow(&mut text, task, flow, true);
    }
    Open {
        task: task.id,
        revision: task.revision,
        person: task.person_revision,
        parent: task.parent_task,
        part: task.split_from().is_some(),
        accepted: task.accepted(),
        backlog: task.backlog(),
        planned: task.status == task_list::Status::Planned,
        outside: task.waits_outside().then_some(task.updated_at / 1000),
        snoozed,
        run: task.current_run().cloned(),
        next,
        report: task.last_report().map(str::to_owned),
        text,
        state,
    }
}

impl Workers {
    fn worker(
        &self,
        task: &ListTask,
        owner: &Owner,
        past: &[Task],
        ptys: &PtyState,
    ) -> Option<Worker> {
        let id = task.current_run()?;
        let Some(run) = self.live.get(id) else {
            let past = past.iter().find(|t| t.task_id == *id);
            // Only the stop itself. What anybody did to the task since is newer.
            let by_owner = task.set_by == SetBy::Tyller && !self.tasks.stopped_by_coordinator(id);
            let state = match past.map(|t| t.state.as_str()) {
                Some("stopped") if !by_owner => "ended",
                Some(state) => state,
                None => "unknown",
            };
            return Some(Worker {
                state: state.into(),
                live: false,
                by_hand: false,
                seen: 0,
            });
        };
        let target = ptys.pane_target(run.pane, Some(run.pty));
        // A reused terminal still carries the output of its previous task.
        let output = target.as_ref().and_then(|t| t.link.last_output());
        let state = match run_status(run) {
            "running" | "waiting_paste" if target.is_none() => "exited",
            // It split its task and its turn is over, so its silence says all.
            "running" | "reported" if run.talk.news.passed() && !run.has_reported() => "idle",
            // A terminal Coordinator gets no review, so progress is still work.
            "reported" if matches!(owner, Owner::Terminal(_)) && run.report_state.is_none() => {
                "running"
            }
            state => state,
        };
        Some(Worker {
            state: state.into(),
            live: target.is_some(),
            by_hand: !bot::visible(run, owner) || run.hands.in_use(),
            seen: output
                .unwrap_or_default()
                .max(run.started_at)
                .max(run.updated_at),
        })
    }

    /// The person answers these on the card. A proposal ends by its own time.
    fn asks(
        &self,
        task: &ListTask,
        space: &str,
        board: Option<&delegation::Board>,
        terminal: Option<&delegation::Coordinator>,
        now: u64,
    ) -> Option<Next> {
        // It tells the Coordinator itself how it ends.
        if self.tasks.switches.active(space, task.id).is_some() {
            return Some(Next::Event);
        }
        let run = task.current_run().and_then(|id| self.live.get(id));
        // The review of its report answers a question for the Coordinator.
        let theirs =
            run.is_some_and(|r| r.to_coordinator(matches!(r.coordinator, Some(Owner::Bot(..)))));
        let mut reasons = tasks::reasons(task, space, &self.live, None, terminal, board, now);
        reasons.retain(|r| !theirs || *r != Reason::Question);
        let reason = *reasons.first()?;
        let until = |b: &delegation::Board| {
            let own = b.proposals.values().filter(|p| {
                p.until > now && p.member.as_ref().and_then(|m| m.task) == Some(task.id)
            });
            own.map(|p| p.until).max()
        };
        Some(match board.and_then(until) {
            Some(end) if reason == Reason::Approval => Next::Until(end / 1000 + 1),
            _ => Next::Event,
        })
    }
}

/// Every open task of the chat's Space.
pub(in super::super) fn open_work(app: &AppHandle, c: &Context) -> Result<Vec<Open>, String> {
    let ptys = app.state::<PtyState>();
    app.state::<WorkspaceService>().with_session(|s| {
        let (meta, root) = super::super::usage::local_root(&s.model, &c.space.id)?;
        let pref = meta.orchestration.unwrap_or_default();
        if s.path != c.workspace
            || !pref.enabled
            || root != c.space.root
            || u64::from(pref.activation_epoch) != c.activation
        {
            return Err("stale_context".into());
        }
        let registry = app.state::<Mutex<Workers>>();
        let mut host = registry.lock().map_err(|_| "unavailable")?;
        // A terminal Coordinator decides about the tasks while it runs.
        if host.coordinators.get(&meta.id).is_some_and(|c| c.live) {
            return Ok(vec![]);
        }
        host.tasks.ensure(
            &meta.id,
            super::super::team_store::tasks_path(&s.path, &meta.id, &root)?,
        );
        host.ensure_tasklist(
            &meta.id,
            task_list::tasklist_path(&s.path, &meta.id, &root)?,
        );
        let owner = Owner::Bot(c.space.clone(), c.activation);
        let (host, now) = (&*host, clock());
        let open = host.tasklists.tasks(&meta.id).iter();
        let open = open.filter(|t| !t.status.is_closed()).map(|task| {
            let worker = host.worker(task, &owner, host.tasks.finished(&meta.id), &ptys);
            let asks = host.asks(
                task,
                &meta.id,
                host.chat_board(&meta.id, c.activation),
                None,
                now,
            );
            describe(task, worker, asks, now / 1000)
        });
        Ok(open.collect())
    })
}

/// Asks the owner what happens with a task that nobody moves.
pub(in super::super) fn ask_next(
    app: &AppHandle,
    c: &Context,
    (task, revision): (u32, u64),
    question: &str,
) -> Result<(), String> {
    bot::change_list(app, c, false, "unavailable", |list, now| {
        task_list::ask_idle(list, task, revision, question, now)?;
        Ok((None, ()))
    })
}

/// Shows on the cards which tasks wait for the turn limit, and until when.
pub(in super::super) fn wait_for_turns(app: &AppHandle, c: &Context, turns: &[(u32, u64)]) {
    let registry = app.state::<Mutex<Workers>>();
    let changed = registry
        .lock()
        .is_ok_and(|mut host| host.tasklists.wait_for_turns(&c.space.id, turns));
    if changed {
        panel_topic::sync(app, None);
    }
}

/// A split task that nobody moves while a Coordinator in a terminal runs.
pub(super) struct Stuck {
    space: String,
    epoch: u64,
    pub(super) task: u32,
    revision: u64,
}

impl Workers {
    /// The guard of the chat, for a Coordinator that the host cannot wake: it
    /// counts as the next mover only while its terminal shows life. `seen` is the
    /// last output or call of a terminal, in milliseconds.
    pub(super) fn stuck_parents(
        &self,
        ptys: &PtyState,
        seen: impl Fn(u32, u32) -> u64,
        now: u64,
    ) -> (Vec<Stuck>, Option<u64>) {
        let (mut stuck, mut again) = (vec![], None::<u64>);
        for (space, c) in self.coordinators.iter().filter(|(_, c)| c.live) {
            let owner = Owner::Terminal(c.pty);
            let tasks = self.tasklists.tasks(space).iter();
            let open: Vec<Open> = tasks
                .filter(|t| !t.status.is_closed())
                .map(|task| {
                    let worker = self.worker(task, &owner, self.tasks.finished(space), ptys);
                    let asks = self.asks(task, space, None, Some(c), now);
                    describe(task, worker, asks, now / 1000)
                })
                .collect();
            for o in open.iter().filter(|o| !o.belongs(&open)) {
                let tasks = self.tasklists.tasks(space);
                let split = tasks.iter().any(|t| t.split_from() == Some(o.task));
                let Some(task) = tasks.iter().find(|t| t.id == o.task).filter(|_| split) else {
                    continue;
                };
                // A result that waits for its check is an end of its own.
                let result = matches!(o.state.as_str(), "reported" | "complete" | "done");
                let outside = o.outside.is_some_and(|since| since + AFTER > now / 1000);
                if o.backlog || outside || result || task.reported() || part_moves(o, &open) {
                    continue;
                }
                let due = seen(c.pane, c.pty)
                    .max(task.updated_at)
                    .saturating_add(delegation::parts::wake::QUIET_MS);
                if due > now {
                    again = Some(again.map_or(due, |at| at.min(due)));
                    continue;
                }
                stuck.push(Stuck {
                    space: space.clone(),
                    epoch: c.epoch.into(),
                    task: o.task,
                    revision: o.revision,
                });
            }
        }
        (stuck, again)
    }
}

/// Whether anything moves this task or a part below it.
fn part_moves(o: &Open, all: &[Open]) -> bool {
    let below = |p: &&Open| p.part && p.parent == Some(o.task) && p.task > o.task;
    o.next != Next::Nobody || all.iter().filter(below).any(|p| part_moves(p, all))
}

/// Asks the owner once about each: the open question then moves the task.
pub(super) fn ask_stuck(app: &AppHandle, stuck: Vec<Stuck>) {
    for s in stuck {
        let context = app.state::<WorkspaceService>().with_session(|w| {
            let (meta, root) = super::super::usage::local_root(&w.model, &s.space)?;
            Ok(Context {
                workspace: w.path.clone(),
                space: super::super::coordinator_bot::SpaceKey {
                    id: s.space.clone(),
                    root,
                },
                activation: s.epoch,
                caller: Caller::host(meta),
            })
        });
        let asked = context.and_then(|c| ask_next(app, &c, (s.task, s.revision), STUCK));
        if asked.is_err() {
            log::warn!("Could not ask the owner about a split task");
        }
    }
}

/// Without its history the chat cannot go on with what its Coordinator took on.
/// The owner gets one question for each such task that nothing else moves.
pub(in super::super) fn ask_orphans(app: &AppHandle, c: &Context) -> Result<(), String> {
    let open = open_work(app, c)?;
    for o in open.iter().filter(|o| o.orphan() && !o.belongs(&open)) {
        ask_next(app, c, (o.task, o.revision), ORPHAN)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 10_000_000;

    fn worker(state: &str, live: bool, by_hand: bool, ago: u64) -> Next {
        let seen = (NOW - ago) * 1000;
        let state = state.into();
        Worker {
            state,
            live,
            by_hand,
            seen,
        }
        .next(NOW)
    }

    #[test]
    fn a_worker_counts_only_while_it_shows_life() {
        assert_eq!(
            worker("running", true, false, 60),
            Next::Until(NOW - 60 + SILENT)
        );
        assert_eq!(
            worker("waiting_paste", true, true, SILENT),
            Next::Until(NOW - SILENT + AFTER)
        );
        for (state, live, by_hand, ago) in [
            ("running", true, false, SILENT),
            ("running", false, false, 0),
            ("exited", false, true, 0),
            ("complete", true, true, 0),
            ("reported", true, false, 0),
            ("failed", true, false, 0),
            ("question", true, false, 0),
        ] {
            assert_eq!(worker(state, live, by_hand, ago), Next::Nobody, "{state}");
        }
    }

    #[test]
    fn a_question_or_a_named_time_moves_a_task_without_a_worker() {
        let mut list = task_list::TaskList::new();
        task_list::create(&mut list, "Export", "", 1).unwrap();
        let open = |list: &task_list::TaskList, asks| describe(&list.tasks[0], None, asks, NOW);
        let idle = open(&list, None);
        assert_eq!((idle.next, idle.state.as_str()), (Next::Nobody, "none"));
        assert!(idle.accepted && idle.planned && idle.outside.is_none());
        // Without a journal only started work is asked about.
        assert!(!idle.orphan());
        let mut started = list.clone();
        started.tasks[0].status = task_list::Status::Waiting;
        assert!(open(&started, None).orphan());
        started.tasks[0].note = "The shop confirms".into();
        started.tasks[0].updated_at = 9;
        assert!(!open(&started, None).orphan());
        let proposal = Some(Next::Until(NOW + 5));
        assert_eq!(open(&list, proposal).next, Next::Until(NOW + 5));
        task_list::ask_idle(&mut list, 1, 1, "How should it go on?", 2).unwrap();
        assert_eq!(open(&list, proposal).next, Next::Event);
        assert!(!open(&list, None).orphan(), "asked once");
    }
}

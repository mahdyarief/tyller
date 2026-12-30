//! Every open task the Coordinator took on has something that moves it next: a
//! live worker, a turn, a wait with a due time or a question for the owner. For
//! any other task the host saves an obligation first. It then wakes the
//! Coordinator, once more when that settled nothing, and asks the owner when it
//! stops for the same reason again or may not start. Nothing here polls: a change, the end of a turn, a start or
//! the earliest due time looks again.
use super::*;
use crate::modules::workspace_state::worker_host::next_move::{Next, Open, AFTER, SILENT};
use std::collections::{BTreeMap, BTreeSet};

mod limited;
mod reopen;
pub(super) mod stops;
mod turn;

/// The start of a worker and its report cross several locks and files.
const SETTLE: u64 = 20;
const RETRY: u64 = 300;
/// How long a check may take, or wait for the chat or its agent.
const DEADLINE: u64 = 3600;
/// The chat shows this line. It also binds the turn to its task after a restart.
pub(super) const CHECK: &str = "Automatic turn · Check task #";
/// Only the model reads this.
const GUIDE: &str = "Nobody works on this task and nothing in Tyller will wake it. Take the smallest safe step now, on this task only, with a tool. When it has ownerSaid, that is the newest request of the owner for it: do that. First check what is already done and never repeat a write whose outcome is unknown. Then either submit done when the evidence meets its criteria, give the step to its worker or a new one, set waiting with remindIn when only something outside can finish it, or set needs_you with a question and choices for one decision the owner can really make, such as read access for a reviewer. Never ask the owner to look at a terminal. If no worker ever had it and the owner only wanted it noted for later, send status planned. When a tool refuses, its answer names the next step: do that in this turn. Prose settles nothing.";

/// What a new fact changes. A write of the Coordinator alone is none.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Cause {
    revision: u64,
    person: u64,
    run: Option<String>,
    state: String,
}

impl Cause {
    fn of(o: &Open) -> Self {
        Self {
            revision: o.revision,
            person: o.person,
            run: o.run.clone(),
            state: o.state.clone(),
        }
    }
    fn same(&self, new: &Self) -> bool {
        (self.person, &self.run, &self.state) == (new.person, &new.run, &new.state)
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Owed {
    cause: Cause,
    since: u64,
    due: u64,
    /// Its check runs.
    checked: bool,
    /// The Coordinator put it aside when it was asked, until the task changes.
    aside: bool,
    /// No worker ever had it, so it may be put aside.
    planned: bool,
    turn: Option<String>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(in super::super) struct Moves {
    #[serde(default)]
    tasks: BTreeMap<u32, Owed>,
    /// The owner has used this chat, so its Coordinator may act here.
    #[serde(default)]
    used: bool,
    /// Tasks that had a worker of the Coordinator, also before a new activation.
    #[serde(default)]
    staffed: BTreeSet<u32>,
    /// Tasks with words of the owner that no turn got before the Space was off,
    /// and the comments among them that still wait for a reply.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    unheard: BTreeMap<u32, Vec<String>>,
    /// What stopped the checks of a task so far.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    stops: BTreeMap<u32, stops::Stop>,
    #[serde(skip)]
    next: Option<u64>,
}

impl Moves {
    /// When the host has to look again if nothing changes before.
    pub(super) fn due(&self) -> Option<u64> {
        self.next
    }

    fn owe(&mut self, idle: &[&Open], at: u64, restart: bool) {
        self.tasks
            .retain(|id, _| idle.iter().any(|o| o.task == *id));
        self.stops
            .retain(|id, _| idle.iter().any(|o| o.task == *id));
        for o in idle {
            let cause = Cause::of(o);
            if let Some(old) = self.tasks.get_mut(&o.task) {
                if old.aside && old.cause.revision == cause.revision {
                    continue;
                }
                if !old.aside && old.cause.same(&cause) {
                    old.cause = cause;
                    if old.checked || old.turn.is_some() {
                        // Nothing runs or waits here, so a restart cut its check.
                        (old.checked, old.turn, old.due) = (false, None, at + SETTLE);
                    } else if restart {
                        old.due = old.due.max(at + SETTLE);
                    }
                    continue;
                }
                self.stops.remove(&o.task);
            }
            let owed = Owed {
                cause,
                since: at,
                due: at + SETTLE,
                checked: false,
                aside: false,
                planned: o.planned && o.run.is_none(),
                turn: None,
            };
            self.tasks.insert(o.task, owed);
        }
    }

    fn of_turn(&mut self, turn: &str) -> Option<(u32, &mut Owed)> {
        let mut tasks = self.tasks.iter_mut();
        let own = tasks.find(|(_, m)| m.turn.as_deref() == Some(turn));
        own.map(|(id, m)| (*id, m))
    }

    pub(super) fn owns(&self, turn: &str) -> bool {
        let mut all = self.tasks.values();
        all.any(|m| m.turn.as_deref() == Some(turn))
    }
}

fn alone(why: &str) -> String {
    format!("{why}, so nobody works on this task")
}

/// Why no check may start.
enum Hold {
    /// The owner switched it off. That is never overridden.
    Owner(String),
    /// A limit of the owner is used up and has room again then.
    Limit(u64),
    /// It can pass by itself within the deadline.
    Passing(&'static str),
}

impl State {
    /// Whether the Coordinator looks after this task: it took it on, got it from
    /// the owner or gave it to a worker, and the owner did not put it aside.
    pub(super) fn takes(&self, o: &Open) -> bool {
        let assigned = self.tasks.get(&o.task.into());
        let assigned = assigned.is_some_and(|t| t.last_assignment > 0);
        let ran = self.moves.staffed.contains(&o.task);
        self.moves.used && !o.backlog && (o.accepted || assigned || ran)
    }

    /// What moves this task next, with what only the chat knows.
    fn mover(&self, o: &Open, all: &[Open], at: u64) -> Next {
        match self.own_mover(o, all, at) {
            // Its parent answers for it, so the owner gets one question for both.
            Next::Nobody if o.belongs(all) => Next::Event,
            next => next,
        }
    }

    fn own_mover(&self, o: &Open, all: &[Open], at: u64) -> Next {
        let step = |c: &Open| {
            let aside = self.moves.tasks.get(&c.task).is_some_and(|m| m.aside);
            // A part that nobody moves cannot keep the task that it belongs to.
            let moves = || !c.part || c.task > o.task && self.own_mover(c, all, at) != Next::Nobody;
            c.parent == Some(o.task) && c.accepted && !aside && moves()
        };
        if self.moves.unheard.contains_key(&o.task) && o.next != Next::Event {
            return Next::Nobody;
        }
        if o.next != Next::Nobody {
            return o.next;
        }
        if self.answers.iter().any(|a| a.task() == o.task) || all.iter().any(step) {
            return Next::Event;
        }
        let follow = self.reviews();
        // No turn runs here, so a report without a review waits for nobody.
        let review = follow.pending.iter().find(|r| r.task == o.task);
        // Its named time, else the three days of a wait without one.
        let wait = o
            .outside
            .and_then(|since| match self.reminders.checks.get(&o.task) {
                Some(check) => check.told.is_none().then_some(check.due),
                None => review.is_none().then_some(since + AFTER),
            });
        let wait = self.reminders.promised(o.task).or(wait);
        let ask = follow.asked.iter().find(|a| {
            a.task == o.task && !a.late && matches!(a.state, AskState::Sent | AskState::Read)
        });
        let ask = ask.map(|a| a.active_at / 1000 + SILENT);
        match wait.max(ask).filter(|until| *until > at) {
            Some(until) => Next::Until(until),
            None => Next::Nobody,
        }
    }
}

impl Writer {
    /// Whose rights a check has, or why none may start.
    fn check_rights(&self, host: &dyn Host, at: u64) -> Result<Context, Hold> {
        let owner = |why: &str| Hold::Owner(why.into());
        if self.cut_for_owner().map_or(true, |cut| cut.is_some()) {
            return Err(Hold::Passing("Its last reply was interrupted"));
        }
        let c = match &self.wake.owner {
            Some(by) => by.context(self),
            None if self.wake.follow.off => return Err(owner("Automatic work is off")),
            None => Principal::Desktop(scheduler::window(&self.space)).context(self),
        };
        if let Some(why) = self
            .wake
            .paused
            .as_ref()
            .filter(|_| !self.wake.waits_for_room())
        {
            return Err(Hold::Owner(format!("Automatic work is paused: {why}")));
        }
        if !host.current(&c, &manage(true)) {
            return Err(owner("Automatic work has no permission here"));
        }
        if let Some(limit) = self.wake.limit(at) {
            let room = self.wake.room_at(limit, at);
            return Err(Hold::Limit(room.unwrap_or(at + RETRY)));
        }
        if !self.engine_ready(host, &c) {
            return Err(Hold::Passing("Its agent or task tools are unavailable"));
        }
        Ok(c)
    }

    pub(super) fn engine_ready(&self, host: &dyn Host, c: &Context) -> bool {
        let engine = self.selection.engine;
        host.installed(c, engine)
            && host.bridge_available()
            && host.policy(c, engine).is_ok_and(|p| p.mcp)
    }

    fn used(&self, book: &delegation::Book) -> Result<bool, String> {
        let words = |r: &ChatRecord| matches!(r.item, ChatItem::User { .. });
        Ok(self.wake.moves.used
            || !book.runs.is_empty()
            || self.journal.page(None)?.records.iter().any(words))
    }

    /// Finds the tasks that nobody moves and does the one next thing for each.
    /// A running or queued turn may still move them, and its end looks again.
    pub(super) fn next_move(
        &mut self,
        host: &dyn Host,
        at: u64,
        restart: bool,
    ) -> Result<(), String> {
        if self.active.is_some() || !self.queue.is_empty() {
            return Ok(());
        }
        let desktop = Principal::Desktop(scheduler::window(&self.space)).context(self);
        let Ok(open) = host.open_work(&desktop) else {
            // A closed Space keeps what it owes until it is opened again.
            let here = host.current(&desktop, &ChatAction::Snapshot {});
            self.wake.moves.next = here.then_some(at + RETRY);
            return Ok(());
        };
        let book = delegation::load(&self.workspace, &self.space, self.change.activation_epoch)?;
        if !self.used(&book)? {
            return Ok(());
        }
        let before = self.wake.moves.clone();
        self.wake.moves.used = true;
        let staffed = &mut self.wake.moves.staffed;
        staffed.extend(book.runs.values().map(|(task, _)| *task));
        staffed.retain(|id| open.iter().any(|o| o.task == *id));
        self.settle_unheard(host, &desktop, &open);
        let mut idle = vec![];
        let mut times = vec![];
        for o in &open {
            if !self.wake.takes(o) {
                continue;
            }
            match self.wake.mover(o, &open, at) {
                Next::Nobody => idle.push(o),
                Next::Until(end) => times.push(end),
                Next::Event => (),
            }
        }
        idle.sort_by_key(|o| self.wake.place(o.task));
        let mut silent = false;
        for o in &idle {
            silent |= self.wake.follow.silence(o.task);
        }
        self.wake.moves.owe(&idle, at, restart);
        // Saved before anything starts, so a crash in between forgets nothing.
        if silent || before != self.wake.moves {
            self.wake.save(self)?;
        }
        let check = self.settle_owed(host, &desktop, &idle, at)?;
        let owed = self.wake.moves.tasks.values().filter(|m| !m.aside);
        times.extend(owed.map(|m| if m.due > at { m.due } else { at + RETRY }));
        times.extend(self.wake.follow.again(at));
        if self.wake.waits_for_room() {
            let limit = self.wake.limit(at);
            times.extend(limit.and_then(|why| self.wake.room_at(why, at)));
        }
        self.wake.moves.next = times.into_iter().min();
        if let Some((o, c)) = check {
            if self.launch_check(host, c, o).is_err() {
                let owed = self.wake.moves.tasks.get_mut(&o.task).ok_or(STALE)?;
                owed.due = at + RETRY;
                // It could not even start for the whole time, so the owner decides.
                if at >= owed.since + DEADLINE {
                    let seq = self.wake.follow.seq(o.task);
                    self.wake.moves.halt(o.task, seq, false);
                }
                self.wake.save(self)?;
            }
        }
        Ok(())
    }

    /// Asks the owner where no check may help, and names the one check to start.
    fn settle_owed<'a>(
        &mut self,
        host: &dyn Host,
        desktop: &Context,
        idle: &[&'a Open],
        at: u64,
    ) -> Result<Option<(&'a Open, Context)>, String> {
        let mut check = None;
        let mut changed = false;
        for &o in idle {
            let Some(owed) = self.wake.moves.tasks.get(&o.task) else {
                continue;
            };
            if owed.aside || owed.due > at {
                continue;
            }
            let late = at >= owed.since + DEADLINE;
            let seq = self.wake.follow.seq(o.task);
            let spent = self.wake.moves.spent(o.task, seq);
            let spent = spent.or_else(|| self.wake.follow.sent_back(o.task));
            let why = match self.check_rights(host, at) {
                _ if o.state == "stopped" => Some(alone("You stopped its worker")),
                _ if self.wake.follow.stopped(o.task) => Some(alone("You stopped its review")),
                _ if spent.is_some() => spent,
                Err(Hold::Owner(why)) => Some(alone(&why)),
                Err(Hold::Limit(room)) => {
                    // The time for the check only starts then.
                    if let Some(owed) = self.wake.moves.tasks.get_mut(&o.task) {
                        (owed.since, owed.due) = (room, room);
                    }
                    changed = true;
                    continue;
                }
                Err(Hold::Passing(why)) => late.then(|| alone(why)),
                Ok(c) => {
                    check.get_or_insert((o, c));
                    continue;
                }
            };
            let asked = why.map(|why| {
                let text = format!("{why}. How should it go on?");
                host.ask_next(desktop, (o.task, o.revision), &text)
            });
            if matches!(asked, Some(Ok(()))) {
                self.wake.moves.tasks.remove(&o.task);
                self.wake.moves.unheard.remove(&o.task);
                self.wake.moves.stops.remove(&o.task);
                // The question is on the card now, so an old report asks nothing more.
                self.wake.follow.handed_over(o.task);
            } else if let Some(owed) = self.wake.moves.tasks.get_mut(&o.task) {
                owed.due = at + RETRY;
            }
            changed = true;
        }
        if changed {
            self.wake.save(self)?;
        }
        Ok(check)
    }

    fn launch_check(&mut self, host: &dyn Host, c: Context, o: &Open) -> Result<(), String> {
        let id = o.task;
        let input = self.check_input(o);
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
        let action = ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation: self.change.generation,
            request: format!("wake/{:032x}", u128::from_be_bytes(bytes)),
            text: format!("{CHECK}{id}"),
        };
        let (ChatReply::Accepted { turn, .. }, true) = self.for_task(id, host, c, action)? else {
            return Err(STALE.into());
        };
        let job = self.queue.back_mut().ok_or(STALE)?;
        // The same narrow tools as the review of a report.
        job.review = Some((id, o.run.clone().unwrap_or_default()));
        job.input = input;
        self.wake.moves.tasks.get_mut(&id).ok_or(STALE)?.turn = Some(turn.clone());
        if self.wake.watching() {
            self.wake.pending = Some(turn);
        }
        Ok(())
    }
}

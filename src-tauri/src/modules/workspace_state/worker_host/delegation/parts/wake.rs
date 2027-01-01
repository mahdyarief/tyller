//! Wakes the worker of a split task. What its parts report lies in its inbox,
//! but a worker whose turn is over reads none. The host then types the reports
//! into its terminal as the next message of the same conversation. When that is
//! not possible, the Coordinator gets them at once.

use super::*;
use crate::modules::agent_adapters::worker as entry;
use crate::modules::workspace_state::task_list::one_line;

/// A worker that called Tyller this recently is in a turn, or waits with
/// `agent_wait` and hears of the report that way.
const CALLED_MS: u64 = 5_000;
/// The start of a part, its report and the end of a turn can cross.
const SETTLE_MS: u64 = 20_000;
/// A terminal without output for this long works on nothing.
pub(in super::super::super) const QUIET_MS: u64 = 120_000;
/// Reports that are quoted in one message. The inbox has all of them.
const QUOTED: usize = 6;
const MAX_QUOTE: usize = 700;

/// What the leader of a part was told and may not have read yet.
#[derive(Clone)]
struct News {
    /// The part and its worker, to drop what is settled by then.
    about: String,
    request: String,
    text: String,
}

#[derive(Clone, Default)]
pub(in super::super::super) struct Wake {
    news: Vec<News>,
    /// The requests of the message that is being typed.
    typing: Vec<String>,
    /// The Coordinator knows that this worker stopped, until it works again.
    passed: bool,
}

impl Wake {
    /// A newer word about the same part replaces the older one.
    pub(super) fn add(&mut self, about: &str, request: &str, text: &str) {
        self.news.retain(|n| n.about != about);
        self.news.push(News {
            about: about.into(),
            request: request.into(),
            text: text.into(),
        });
    }
    /// It works again, whoever made it.
    pub(in super::super::super) fn works(&mut self) {
        self.passed = false;
    }
    pub(in super::super::super) fn passed(&self) -> bool {
        self.passed
    }
    pub(in super::super::super) fn waits(&self) -> bool {
        !self.news.is_empty()
    }
}

/// A message for one terminal.
#[derive(Debug, PartialEq)]
pub(in super::super::super) struct Typing {
    pub space: String,
    pub run: String,
    pub pty: u32,
    pub text: String,
}

/// What a look found: messages to type, and when to look again.
#[derive(Default)]
pub(in super::super::super) struct Look {
    pub typing: Vec<Typing>,
    pub again: Option<u64>,
}

/// What is known of a terminal besides its hooks.
#[derive(Clone, Copy, Default)]
pub(in super::super::super) struct Seen {
    pub output: u64,
    pub contact: u64,
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    At(u64),
    Type,
    /// Its entry says that a person hands it every message.
    ByHand,
    Pass,
}

/// `moves`: a part still works, so another report will come.
fn step(run: &Live, seen: Seen, moves: bool, now: u64) -> Step {
    let wake = &run.talk.news;
    if !wake.typing.is_empty() || run.paste.is_some() || run.has_reported() || run.complete {
        return Step::Nothing;
    }
    if !wake.waits() && (moves || wake.passed || run.inbox.pending.is_some()) {
        return Step::Nothing;
    }
    let called = seen.contact.saturating_add(CALLED_MS);
    if now < called {
        return Step::At(called);
    }
    let last = seen.output.max(run.started_at).max(run.updated_at);
    let quiet = last.max(run.hands.last_input()).saturating_add(QUIET_MS);
    let idle = run.hands.turn_over() && !run.hands.unsent(now);
    let due = match (wake.waits(), idle) {
        (true, true) => return Step::Type,
        (true, false) if entry(&run.provider).by_hand.is_some() => return Step::ByHand,
        // Without hooks nobody can tell when it could take a message, only
        // whether it prints as it works.
        (true, false) if !run.talk.heard() => seen.output.saturating_add(SETTLE_MS),
        (false, true) => run.hands.over_since().saturating_add(SETTLE_MS),
        // In a turn, or a person has words in its prompt. Silence ends both.
        (_, false) => quiet,
    };
    if now < due {
        Step::At(due)
    } else {
        Step::Pass
    }
}

/// The newest worker of a part goes on, or somebody else has to act on it first.
fn part_moves(live: &HashMap<String, Live>, part: &ListTask) -> bool {
    if part.status.is_closed() {
        return false;
    }
    let run = part.current_run().and_then(|id| live.get(id));
    part.proposed
        || part.pending()
        || run.is_some_and(|r| !r.complete && !r.has_reported() && !r.to_coordinator(true))
}

fn message(news: &[News], open: &[&ListTask], live: &HashMap<String, Live>) -> String {
    let quoted: Vec<String> = news
        .iter()
        .take(QUOTED)
        .map(|n| one_line(&n.text, MAX_QUOTE))
        .collect();
    let more = match news.len().saturating_sub(QUOTED) {
        0 => String::new(),
        n => format!(" {n} more are in task_inbox."),
    };
    let left: Vec<String> = open
        .iter()
        .filter(|p| part_moves(live, p))
        .map(|p| format!("#{}", p.id))
        .collect();
    let next = if left.is_empty() {
        "All parts are in. Check each result, close each part, then finish your task and report \
         it with task_report."
            .to_owned()
    } else {
        format!(
            "Still open: {}. Act on what is here, then wait for the rest with agent_wait before \
             you end your turn.",
            left.join(", ")
        )
    };
    format!(
        "Tyller: your turn was over when this came in. {}{more} {next}",
        quoted.join(" ")
    )
}

fn word(news: &[News]) -> String {
    let told: Vec<String> = news.iter().map(|n| one_line(&n.text, 300)).collect();
    let told = match told.is_empty() {
        true => "None of its parts is running.".to_owned(),
        false => told.join(" "),
    };
    format!(
        "It split its task, stopped without a result and could not be woken. {told} Look at its \
         parts. To go on, give it its task again with agent_assign, its name and the task number: \
         its conversation continues and it gets the open parts."
    )
}

fn earliest(a: Option<u64>, b: u64) -> Option<u64> {
    Some(a.map_or(b, |a| a.min(b)))
}

impl Workers {
    /// Looks at every worker that split its task, in the Spaces that are on.
    pub(in super::super::super) fn wake_leaders(
        &mut self,
        on: &HashSet<String>,
        seen: impl Fn(&Live) -> Seen,
        now: u64,
    ) -> Look {
        let mut look = Look::default();
        let ids: Vec<String> = self.live.keys().cloned().collect();
        for id in ids {
            let space = self.live[&id].space.clone();
            let tasks = self.tasklists.tasks(&space);
            let own = tasks.iter().find(|t| t.current_run() == Some(&id));
            let parts: Vec<&ListTask> = own
                .filter(|t| !t.status.is_closed() && !t.pending())
                .into_iter()
                .flat_map(|own| tasks.iter().filter(|t| t.split_from() == Some(own.id)))
                .collect();
            let own = own.map(|t| t.id);
            let open: Vec<&ListTask> = parts
                .iter()
                .filter(|p| !p.status.is_closed())
                .copied()
                .collect();
            let current = |n: &News| {
                open.iter().any(|p| {
                    n.about == p.id.to_string() || p.current_run().is_some_and(|r| *r == n.about)
                })
            };
            let Some(run) = self.live.get_mut(&id) else {
                continue;
            };
            run.talk.news.news.retain(current);
            if parts.is_empty() || run.manual || run.hidden || !on.contains(&space) {
                continue;
            }
            let run = &self.live[&id];
            let moves = parts.iter().any(|p| part_moves(&self.live, p));
            let step = step(run, seen(run), moves, now);
            let text = message(&run.talk.news.news, &open, &self.live);
            let Some(run) = self.live.get_mut(&id) else {
                continue;
            };
            let wake = &mut run.talk.news;
            match step {
                Step::Nothing => (),
                Step::At(at) => look.again = earliest(look.again, at),
                Step::Type => {
                    wake.typing = wake.news.iter().map(|n| n.request.clone()).collect();
                    look.typing.push(Typing {
                        space,
                        run: id,
                        pty: run.pty,
                        text,
                    });
                }
                Step::ByHand => {
                    wake.news.clear();
                    run.paste = Some(text);
                    run.paste_state = None;
                    run.updated_at = now;
                }
                Step::Pass => self.pass_up(&id, own),
            }
        }
        look
    }

    /// The Coordinator goes on. One in a terminal sees it in its list, and the
    /// owner is asked when it does nothing.
    fn pass_up(&mut self, id: &str, task: Option<u32>) {
        let Some(run) = self.live.get_mut(id) else {
            return;
        };
        let news = std::mem::take(&mut run.talk.news.news);
        run.talk.news.passed = true;
        let text = format!("{} · idle · {}", run.name, word(&news));
        let board = self.bots.get_mut(&run.space);
        if let Some(board) = board.filter(|b| Some(&b.owner) == run.coordinator.as_ref()) {
            board.events.push(id, task, text);
        }
    }

    /// Whether the end of this worker's turn can leave parts without a leader.
    pub(in super::super::super) fn has_parts(&self, run_id: &str) -> bool {
        let Some(space) = self.live.get(run_id).map(|r| r.space.as_str()) else {
            return false;
        };
        let own = self.tasklists.run_task(space, run_id);
        own.is_some() && {
            let mut tasks = self.tasklists.tasks(space).iter();
            tasks.any(|t| t.split_from() == own)
        }
    }

    /// The worker still waits at its prompt for the message that is typed now.
    pub(in super::super::super) fn still_waking(&self, id: &str, pty: u32) -> bool {
        self.live.get(id).is_some_and(|r| {
            r.pty == pty && works(r) && !r.talk.news.typing.is_empty() && r.hands.turn_over()
        })
    }

    pub(in super::super::super) fn woken(&mut self, id: &str, pty: u32, result: TypeBrief) {
        let Some(run) = self.live.get_mut(id).filter(|r| r.pty == pty) else {
            return;
        };
        let typed = std::mem::take(&mut run.talk.news.typing);
        // Its hook can report the new turn before the Enter is confirmed.
        let begun = !run.hands.turn_over();
        match result {
            TypeBrief::Sent => (),
            TypeBrief::Stopped | TypeBrief::Pasted if begun => (),
            // Nothing was written: it is tried again when it is idle.
            TypeBrief::Stopped | TypeBrief::Typed => return,
            _ => {
                let task = self.tasklists.run_task(&run.space.clone(), id);
                return self.pass_up(id, task);
            }
        }
        let wake = &mut run.talk.news;
        wake.news.retain(|n| !typed.contains(&n.request));
        wake.passed = false;
        run.hands.woken();
    }
}

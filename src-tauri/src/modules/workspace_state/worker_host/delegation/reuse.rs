//! Which idle worker the owner can continue a task with, for its card.

use super::*;
use continuation::{Past, Place};

/// Written by earlier versions and still in saved tasks.
const OLD_NOTE: &str = "Check the worker terminal and task history before trying again.";

impl Workers {
    /// A follow-up to a worker of the Coordinator chat stays with that chat.
    pub(super) fn chat_owner(
        &self,
        (space, root, epoch): (&str, &str, u64),
        mcp: bool,
        members: &[Member],
    ) -> Option<Owner> {
        let board = self.bots.get(space)?;
        let own = |member: &Member| {
            member
                .origin
                .as_deref()
                .and_then(|run| self.past(run))
                .is_some_and(|p| !p.taken_over && p.coordinator.as_ref() == Some(&board.owner))
        };
        (mcp && board.current(space, root, epoch) && !members.is_empty() && members.iter().all(own))
            .then(|| board.owner.clone())
    }

    /// Adds to each open task the worker that a follow-up would get now. `at`
    /// names the coordinator in a terminal, if there is one.
    pub(in super::super) fn show_reuse(&self, at: &Place, mcp: bool, response: &mut Value) {
        for row in response["tasks"].as_array_mut().into_iter().flatten() {
            let task = row["id"].as_u64().and_then(|id| {
                let tasks = self.tasklists.tasks(at.space);
                tasks.iter().find(|task| u64::from(task.id) == id)
            });
            let Some((task, past)) = task
                .filter(|t| !t.status.is_closed())
                .and_then(|t| Some((t, self.reusable(at, mcp, t)?)))
            else {
                continue;
            };
            // As in follow_up: work done in the shared folder goes on there.
            let shared = past
                .talk
                .checkout
                .as_ref()
                .is_some_and(|c| c.branch.is_none() && c.task == Some(task.id));
            row["reuse"] = json!({"runId":past.run,"name":past.name,"provider":past.provider,
                "model":past.model,"role":past.role,"placement":shared.then_some("shared")});
            if matches!(row["note"].as_str(), Some(OLD_NOTE | task_list::ENDED)) {
                row["note"] = json!("");
            }
        }
    }

    /// The task's own worker, else a free one as agent_spawn finds it: first of
    /// the same agent, then of any other.
    fn reusable(&self, at: &Place, mcp: bool, task: &task_list::Task) -> Option<Past> {
        let now = clock();
        let last = task.runs.last().map(String::as_str);
        let own = last.and_then(|run| self.past(run));
        if let Some(past) = own
            .as_ref()
            .filter(|p| self.live.get(&p.run).is_none_or(Live::is_free))
            .and_then(|p| self.seat_of(at, mcp, task, p, now))
        {
            return Some(past);
        }
        let ended = self.tasks.finished(at.space).iter();
        let agent = own.map(|p| (p.provider, p.model)).or_else(|| {
            ended
                .filter(|t| Some(t.task_id.as_str()) == last)
                .map(|t| (t.provider.clone(), t.model.clone()))
                .next()
        });
        let mut free: Vec<_> = self.live.values().filter(|r| r.is_free()).collect();
        free.sort_by_key(|r| {
            let same = agent.as_ref().is_some_and(|(p, _)| *p == r.provider);
            std::cmp::Reverse((same, r.updated_at, r.started_at))
        });
        let others = free.iter().map(|r| (r.provider.clone(), r.model.clone()));
        let terminal = self.coordinators.get(at.space).map(|c| &c.board);
        let boards = [self.bots.get(at.space), terminal];
        agent
            .iter()
            .cloned()
            .chain(others)
            .find_map(|(provider, model)| {
                let agent = (provider.as_str(), model.as_deref());
                boards.iter().flatten().find_map(|board| {
                    let run =
                        free_worker(&self.live, board, at.space, at.epoch, at.root, agent, None)?;
                    // Freebuff stays in the folder where its person works.
                    let (id, _) = self
                        .live
                        .iter()
                        .find(|(_, r)| std::ptr::eq(*r, run) && !r.is_freebuff())?;
                    self.seat_of(at, mcp, task, &self.past(id)?, now)
                })
            })
    }

    /// The seat a review of this follow-up would give, when no other next task
    /// waits for the worker.
    fn seat_of(
        &self,
        at: &Place,
        mcp: bool,
        task: &task_list::Task,
        past: &Past,
        now: u64,
    ) -> Option<Past> {
        let waits = |board: Option<&Board>| board.is_some_and(|b| b.follows(&past.run, now));
        if waits(self.bots.get(at.space))
            || waits(self.coordinators.get(at.space).map(|c| &c.board))
        {
            return None;
        }
        let member = [Member {
            provider: past.provider.clone(),
            origin: Some(past.run.clone()),
            task: Some(task.id),
            ..Member::default()
        }];
        let at = Place {
            coordinator: self
                .chat_owner((at.space, at.root, at.epoch), mcp, &member)
                .or_else(|| at.coordinator.clone()),
            ..*at
        };
        self.seats(&at, &member).pop().flatten()
    }
}

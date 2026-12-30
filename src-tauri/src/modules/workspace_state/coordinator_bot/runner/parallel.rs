//! Only admission and record writes share a lock. Each driver owns its stream,
//! output and job. Select its tool/activity context again on every lock entry.
use super::*;
use std::mem::swap;

#[derive(Default)]
pub(super) struct Session {
    active: Option<Active>,
    memory: knowledge::Session,
    chat: String,
    floor: u64,
    #[cfg(unix)]
    history: history::Window,
    #[cfg(target_os = "linux")]
    reviews: Vec<String>,
    change: ChatChanged,
    model: Option<String>,
    effort: Option<String>,
}
impl Session {
    fn exchange(&mut self, w: &mut Writer) {
        swap(&mut self.active, &mut w.active);
        swap(&mut self.chat, &mut w.context_chat);
        swap(&mut self.floor, &mut w.context_floor);
        w.memory.exchange(&mut self.memory);
        #[cfg(unix)]
        swap(&mut self.history, &mut w.selection.history);
        #[cfg(target_os = "linux")]
        swap(&mut self.reviews, &mut w.reviews);
        swap(&mut self.model, &mut w.selection.model);
        swap(&mut self.effort, &mut w.selection.effort);
        swap(&mut self.change.context, &mut w.change.context);
        swap(&mut self.change.turn, &mut w.change.turn);
        swap(&mut self.change.activity, &mut w.change.activity);
        swap(&mut self.change.activity_at, &mut w.change.activity_at);
    }
}

impl Writer {
    pub(super) fn turns(&self) -> Vec<TurnKey> {
        self.active
            .iter()
            .chain(self.parallel.iter().filter_map(|s| s.active.as_ref()))
            .map(|a| a.key.clone())
            .collect()
    }
    pub(super) fn focus(&mut self, turn: &str) -> bool {
        if self.active.as_ref().is_some_and(|a| a.key.turn == turn) {
            return true;
        }
        let Some(mut other) = self.parallel.take() else {
            return false;
        };
        if other.active.as_ref().is_none_or(|a| a.key.turn != turn) {
            self.parallel = Some(other);
            return false;
        }
        other.exchange(self);
        self.parallel = Some(other);
        true
    }
    pub(super) fn park(&mut self) {
        if self.active.is_some() {
            debug_assert!(self.parallel.is_none());
            let mut other = Box::<Session>::default();
            other.exchange(self);
            self.parallel = Some(other);
        }
    }
    pub(super) fn retire(&mut self) {
        self.active = None;
        if let Some(mut other) = self.parallel.take() {
            other.exchange(self);
        } else if let Some(model) = self.selection.remembered.get(&self.selection.engine) {
            self.selection.model = model.clone();
            self.selection.effort = self.selection.next_effort.clone();
        }
    }
    pub(super) fn stop_all(&mut self, host: &dyn Host) -> Result<(), String> {
        let mut result = Ok(());
        for key in self.turns() {
            self.focus(&key.turn);
            result = result.and(self.stop(host));
        }
        result
    }
    // FIFO among runnable chats. A move can merge two already running turns.
    // Their followers wait for both, and each retains its original key.
    fn eligible(&self) -> Result<Vec<usize>, String> {
        let mut jobs = vec![];
        let turns = self.turns();
        if turns.len() >= journal::chats::CAPACITY
            || self.queue.is_empty()
            || self.blocked
            || self.draining
        {
            return Ok(jobs);
        }
        let routes = self.journal.routes()?;
        let mut rooms: Vec<_> = turns.iter().map(|t| routes.turn(&t.turn)).collect();
        let cuts = self.journal.interruptions()?;
        let mut held = vec![];
        for cut in &cuts {
            if !self.selection.before_clear(&cut.turn)
                && self
                    .journal
                    .saved(&cut.turn)?
                    .is_none_or(|s| s.record.source != "automatic")
            {
                held.push(routes.turn(&cut.turn));
            }
        }
        for (i, job) in self.queue.iter().enumerate() {
            let room = routes.turn(&job.key.turn);
            if rooms.contains(&room) {
                continue;
            }
            if !job.continuing && held.contains(&room) {
                continue;
            }
            jobs.push(i);
            rooms.push(room);
            if rooms.len() >= journal::chats::CAPACITY {
                break;
            }
        }
        Ok(jobs)
    }
    pub(super) fn next_job(&mut self) -> Result<Option<Job>, String> {
        Ok(self.eligible()?.first().and_then(|i| self.queue.remove(*i)))
    }
    pub(super) fn reserve_drivers(&mut self) -> usize {
        let Ok(eligible) = self.eligible() else {
            self.blocked = true;
            return 0;
        };
        let needed = self.turns().len() + eligible.len();
        let add = needed.saturating_sub(self.scheduled);
        self.scheduled += add;
        add
    }
    pub(super) fn release(&mut self) {
        self.scheduled = self.scheduled.saturating_sub(1);
    }
}

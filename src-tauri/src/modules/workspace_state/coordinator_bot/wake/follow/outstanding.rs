//! The request a worker still owes an answer. A delivered message is not an
//! answer, so this stays until a report, a successor or the end of the worker.
//! It only tells. Nothing here sends a request again.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Ask {
    run: String,
    /// The report this request is about, and the receipt that proves delivery.
    report: u64,
    receipt: u64,
    /// Workers started for the task until then. One more took the request over.
    runs: usize,
    state: AskState,
    /// Milliseconds, as the journal counts them.
    sent: u64,
    active: u64,
    /// The time for an answer passed and nobody works on the task.
    #[serde(default)]
    late: bool,
}

impl Ask {
    /// Nobody answered it and no other worker took it over.
    fn owed(&self) -> bool {
        !matches!(self.state, AskState::Answered | AskState::Superseded)
    }

    fn open(&self) -> bool {
        matches!(self.state, AskState::Sent | AskState::Read)
    }

    /// Progress only shows life. A result, a question or a failure answers.
    fn hear(&mut self, run: &str, summary: &str, seq: u64, at: u64) -> bool {
        let answered = self.state == AskState::Answered;
        if self.run != run || seq <= self.receipt || answered || summary.starts_with(OWNER) {
            return false;
        }
        self.active = self.active.max(at);
        self.late = false;
        match summary.split(" · ").nth(1) {
            Some("exited") if self.open() => self.state = AskState::Exited,
            Some("done" | "failed" | "question") => self.state = AskState::Answered,
            _ => (),
        }
        true
    }
}

impl Follow {
    /// A repeated receipt keeps the time of the first one.
    pub(in super::super) fn ask(&mut self, id: u32, runs: usize, record: &ChatRecord) {
        let Some(r) = self.tasks.get(&id) else { return };
        let same = |a: &Ask| a.open() && a.run == r.run && a.report == r.seq;
        if self.asks.get(&id).is_some_and(same) {
            return;
        }
        self.asks.insert(
            id,
            Ask {
                run: r.run.clone(),
                report: r.seq,
                receipt: record.seq,
                runs,
                state: AskState::Sent,
                sent: record.timestamp_ms,
                active: record.timestamp_ms,
                late: false,
            },
        );
    }

    /// A delivered message is no answer, so its silence ends the wait. The check
    /// of the task goes on from there. True when that is new.
    pub(in super::super) fn silence(&mut self, id: u32) -> bool {
        let ask = self.asks.get_mut(&id).filter(|a| a.open() && !a.late);
        ask.map(|a| a.late = true).is_some()
    }

    pub(super) fn hear(&mut self, id: u32, run: &str, summary: &str, seq: u64, at: u64) -> bool {
        self.asks
            .get_mut(&id)
            .is_some_and(|ask| ask.hear(run, summary, seq, at))
    }

    /// What the host itself knows: a read inbox, a stop or a newer worker.
    pub(super) fn check_asks(&mut self, book: &delegation::Book) -> bool {
        let mut changed = false;
        for (&id, ask) in self.asks.iter_mut().filter(|(_, a)| a.owed()) {
            let before = ask.state;
            let read = book.read.get(&ask.run).filter(|at| **at >= ask.sent);
            if let Some(&at) = read.filter(|_| ask.open()) {
                ask.state = AskState::Read;
                ask.active = ask.active.max(at);
            }
            if book.stopped.contains(&id) {
                ask.state = AskState::Stopped;
            }
            if reports::runs(book, id) > ask.runs {
                ask.state = AskState::Superseded;
            }
            changed |= before != ask.state;
        }
        changed
    }

    /// What the task cards show. An answered request says nothing more.
    pub(super) fn asked(&self) -> Vec<WorkerAsk> {
        self.asks
            .iter()
            .filter(|(_, a)| a.owed())
            .map(|(&task, a)| WorkerAsk {
                task,
                run: a.run.clone(),
                state: a.state,
                sent_at: a.sent,
                active_at: a.active,
                late: a.late && a.open(),
            })
            .collect()
    }
}

//! A real task list with made-up workers behind the fake host.
use super::*;
use crate::modules::workspace_state::task_list::{self, TaskList};
use crate::modules::workspace_state::worker_host::next_move::{describe, Open, Worker};

pub(super) struct Board {
    pub list: TaskList,
    /// State, whether its terminal runs, and its last sign of life in seconds.
    pub workers: HashMap<String, (&'static str, bool, u64)>,
    /// The time of the test, in seconds.
    pub at: u64,
    pub closed: bool,
    /// The list is long, so its rows lost what does not fit.
    pub cut: bool,
}

impl Board {
    fn open(&self) -> Result<Vec<Open>, String> {
        if self.closed {
            return Err(STALE.into());
        }
        let open = self.list.tasks.iter().filter(|t| !t.status.is_closed());
        let open = open.map(|t| {
            let worker = t.runs.last().map(|run| {
                let (state, live, seen) = self.workers.get(run).copied().unwrap_or_default();
                Worker {
                    state: if state.is_empty() { "unknown" } else { state }.into(),
                    live,
                    by_hand: false,
                    seen: seen * 1000,
                }
            });
            describe(t, worker, None, self.at)
        });
        Ok(open.collect())
    }
    /// The short rows that the reminders and the prompt read.
    fn rows(&self) -> Vec<serde_json::Value> {
        let open = self.list.tasks.iter().filter(|t| !t.status.is_closed());
        let row = |t: &task_list::Task| {
            if self.cut {
                return json!({"id":t.id,"revision":t.revision,"title":t.title,"cut":true,
                    "status":t.status.as_str(),"next":"coordinator"});
            }
            json!({"id":t.id,"revision":t.revision,"personRevision":t.person_revision,"title":t.title,
                "status":t.status.as_str(),"note":t.note,"setBy":t.set_by,"next":"coordinator",
                "updatedAt":t.updated_at})
        };
        open.map(row).collect()
    }
}

impl Fake {
    pub(super) fn board_open(&self) -> Result<Vec<Open>, String> {
        self.board.lock().unwrap().as_ref().ok_or(STALE)?.open()
    }
    pub(super) fn board_ask(&self, (id, revision): (u32, u64), text: &str) -> Result<(), String> {
        let mut board = self.board.lock().unwrap();
        let board = board.as_mut().ok_or(STALE)?;
        task_list::ask_idle(&mut board.list, id, revision, text, board.at * 1000)
    }
    pub(super) fn board_closed(&self) -> bool {
        self.board
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|b| b.closed)
    }
    pub(super) fn on_board<T>(&self, change: impl FnOnce(&mut Board) -> T) -> T {
        let mut board = self.board.lock().unwrap();
        let board = board.as_mut().unwrap();
        let result = change(board);
        *self.tasks.lock().unwrap() = board.rows();
        result
    }
}

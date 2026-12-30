//! A passive receipt belongs to this task in this Space. Only the existing
//! next_move rules may decide to start a turn for outstanding work.
use super::*;
use crate::modules::workspace_state::task_list;
use WaitState::*;

mod pulls;
pub(super) use pulls::{repository, timer};
#[cfg(unix)]
mod bridge;
#[cfg(unix)]
pub(in super::super::super) use bridge::dispatch;

const MAX: usize = 50;
const AHEAD: u64 = 90 * 86400;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(in super::super) struct Origin {
    pub(super) via_mcp: bool,
    pub(super) repository: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    by: Principal,
    created: u64,
    activity: u32,
    origin: Origin,
    status: WaitStatus,
    /// Journal cursor before the outcome was committed. Replay an interrupted delivery.
    pending: Option<u64>,
    #[serde(skip)]
    reading: bool,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Waits(Vec<Entry>);

impl Waits {
    pub(super) fn status(&self) -> Vec<WaitStatus> {
        self.0.iter().map(|e| e.status.clone()).collect()
    }

    pub(super) fn due(&self) -> Option<u64> {
        self.0.iter().filter_map(|e| e.status.next).min()
    }

    fn set(&mut self, c: &Context, ask: WaitTask, at: u64, origin: Origin) -> Result<bool, String> {
        if !ask.valid() {
            return Err("invalid_request".into());
        }
        let by = Principal::from(c);
        if let Some(old) = self.0.iter().find(|e| e.status.ask.request == ask.request) {
            if old.status.ask == ask && old.by == by && old.origin == origin {
                return Ok(false);
            }
            return Err("request_conflict".into());
        }
        if ask.due <= at || ask.due - at > AHEAD {
            return Err("invalid_request".into());
        }
        let tasks = tasks(c)?;
        let task = tasks.tasks.iter().find(|t| t.id == ask.task).ok_or(STALE)?;
        if !matches_task(task, &ask) {
            return Err(STALE.into());
        }
        if self.0.iter().filter(|e| e.status.next.is_some()).count() >= MAX {
            return Err("too_many_waits".into());
        }
        // Keep cancellation receipts until the original request can no longer be armed.
        if self.0.len() >= 2 * MAX {
            let expired = self.0.iter().position(|e| {
                e.status.next.is_none() && e.pending.is_none() && e.status.ask.due <= at
            });
            self.0.remove(expired.ok_or("too_many_waits")?);
        }
        let status = WaitStatus {
            next: Some(ask.due),
            ask,
            state: Waiting,
            attempts: 0,
            at: None,
        };
        self.0.push(Entry {
            by,
            created: task.created_at,
            activity: task.activity(),
            origin,
            status,
            pending: None,
            reading: false,
        });
        Ok(true)
    }

    fn cancel(&mut self, cancel: CancelWait, at: u64) -> Result<bool, String> {
        if !cancel.valid() {
            return Err("invalid_request".into());
        }
        let entry = self
            .0
            .iter_mut()
            .find(|e| e.status.ask.request == cancel.request && e.status.ask.task == cancel.task)
            .ok_or(STALE)?;
        if entry.status.state == Cancelled {
            return Ok(false);
        }
        entry.status.next.ok_or(STALE)?;
        entry.end(Cancelled, at, 0);
        Ok(true)
    }
}

fn tasks(c: &Context) -> Result<task_list::TaskList, String> {
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root)?;
    task_list::peek(&path).map_err(|_| "tasks_unavailable".into())
}

fn matches_task(task: &ListTask, ask: &WaitTask) -> bool {
    !task.status.is_closed()
        && task.revision == ask.revision
        && ask
            .link
            .as_ref()
            .is_none_or(|link| task.links.contains(link))
}

pub(super) fn allowed(host: &dyn Host, c: &Context, engine: ChatEngine) -> bool {
    let action = ChatAction::CancelWait(CancelWait {
        task: 1,
        request: "check".into(),
    });
    host.current(c, &action) && host.wait_access(c, engine, &action)
}

impl Entry {
    fn allowed(&self, host: &dyn Host, c: &Context, engine: ChatEngine) -> bool {
        allowed(host, c, engine)
            && (!self.origin.via_mcp || host.policy(c, engine).is_ok_and(|p| p.mcp))
    }

    fn end(&mut self, state: WaitState, at: u64, cursor: u64) {
        self.status.state = state;
        self.status.next = None;
        self.status.at = Some(at);
        self.reading = false;
        self.pending = matches!(state, Event | Elapsed | Failed).then_some(cursor);
    }

    fn line(&self) -> String {
        let text = match self.status.state {
            Event => "Task changed",
            Elapsed => "Time reached without a task change",
            Failed => "Pull request could not be checked. Retry from the task",
            _ => unreachable!(),
        };
        format!("{text} · Task #{}", self.status.ask.task)
    }

    fn outcome(&self, task: Option<&ListTask>, at: u64) -> Option<WaitState> {
        let ask = &self.status.ask;
        let Some(t) = task else {
            return Some(Cancelled);
        };
        if t.created_at != self.created {
            return Some(Cancelled);
        }
        if ask.trigger == WaitTrigger::Pull {
            return (!matches_task(t, ask)).then_some(Cancelled);
        }
        if t.revision < ask.revision {
            return Some(Cancelled);
        }
        // A second edit after the deadline must not hide an earlier event on restart.
        let deadline = ask.due.saturating_mul(1000);
        let changed = t.updated_at <= deadline
            || t.history
                .iter()
                .any(|e| e.id > self.activity && e.at <= deadline);
        if t.revision > ask.revision && changed {
            return Some(Event);
        }
        (at >= ask.due).then_some(Elapsed)
    }
}

impl Writer {
    pub(in super::super) fn edit_wait(
        &mut self,
        host: &dyn Host,
        c: &Context,
        action: ChatAction,
        at: u64,
        origin: Origin,
        commit: impl FnOnce(&State, &Writer) -> Result<(), String>,
    ) -> Result<bool, String> {
        if self.blocked
            || self.draining
            || self.space != c.space
            || self.workspace != c.workspace
            || self.change.activation_epoch != c.activation
            || !allowed(host, c, self.selection.engine)
        {
            return Err(STALE.into());
        }
        let mut next = self.wake.clone();
        let changed = match action {
            ChatAction::WaitTask(ask) => next.waits.set(c, ask, at, origin)?,
            ChatAction::CancelWait(cancel) => next.waits.cancel(cancel, at)?,
            _ => return Err(STALE.into()),
        };
        if changed {
            commit(&next, self)?;
            self.wake = next;
        }
        Ok(changed)
    }

    pub(in super::super) fn wait_reply(
        &mut self,
        changed: bool,
    ) -> Result<(ChatReply, bool), String> {
        self.refresh()?;
        self.change.asks = Some(drive::activity_time());
        Ok((
            ChatReply::Changed {
                change: self.change.clone(),
            },
            changed,
        ))
    }

    /// A durable task edit and the timer use the same decision under the Space writer.
    pub(super) fn collect_waits(&mut self, host: &dyn Host, at: u64) -> Result<bool, String> {
        let mut changed = self.deliver_waits(host)?;
        if self.wake.waits.due().is_none() {
            return Ok(changed);
        }
        let mut next = self.wake.clone();
        let mut list = None;
        let mut ended = false;
        for entry in next.waits.0.iter_mut().filter(|e| e.status.next.is_some()) {
            let c = entry.by.context(self);
            let mut result = Some(Cancelled);
            if entry.allowed(host, &c, self.selection.engine) {
                if list.is_none() {
                    list = Some(tasks(&c)?);
                }
                let row = list
                    .as_ref()
                    .and_then(|l| l.tasks.iter().find(|t| t.id == entry.status.ask.task));
                result = entry.outcome(row, at);
            }
            if let Some(state) = result {
                entry.end(state, at, self.change.revision);
                ended = true;
            }
        }
        if ended {
            next.save(self)?;
            self.wake = next;
            self.deliver_waits(host)?;
            changed = true;
        }
        Ok(changed)
    }

    fn deliver_waits(&mut self, host: &dyn Host) -> Result<bool, String> {
        let Some(cursor) = self.wake.waits.0.iter().filter_map(|e| e.pending).min() else {
            return Ok(false);
        };
        let records = self.since(cursor)?;
        let mut next = self.wake.clone();
        for entry in &mut next.waits.0 {
            let Some(after) = entry.pending.take() else {
                continue;
            };
            let run = format!("wait/{}", entry.status.ask.request);
            let sent = records.iter().any(|r| {
                r.seq > after
                    && r.source == "bot"
                    && matches!(&r.item, ChatItem::Worker {run: id, ..} if id == &run)
            });
            if !sent && entry.allowed(host, &entry.by.context(self), self.selection.engine) {
                self.append(
                    None,
                    ChatItem::Worker {
                        run,
                        task: Some(entry.status.ask.task.to_string()),
                        summary: entry.line(),
                    },
                    Durability::Sync,
                )?;
            }
        }
        next.save(self)?;
        self.wake = next;
        Ok(true)
    }
}

pub(super) fn validate_pull(
    app: &AppHandle,
    folder: &str,
    ask: &WaitTask,
) -> Result<String, String> {
    let before = repository(app, folder)?;
    let link = ask.link.as_deref().ok_or(STALE)?;
    let (repo, ready) = super::capability(app, folder);
    let repo = repo.filter(|_| ready).ok_or("github_unavailable")?;
    let number = crate::modules::github::checks::number(link).ok_or(STALE)?;
    if (link.starts_with('#')
        || link.eq_ignore_ascii_case(&format!("https://{repo}/pull/{number}")))
        && repository(app, folder)? == before
    {
        return Ok(before);
    }
    Err(STALE.into())
}

pub(super) fn reads(pulls: &pr::Pulls) -> Vec<PullRead> {
    pulls
        .reads()
        .into_iter()
        .map(|read| PullRead {
            task: read.task,
            link: read.link,
            repo: read.repo,
            number: read.number,
            attempted_at: read.attempted_at,
            stale: read.stale,
            last_success: read.last_success,
        })
        .collect()
}

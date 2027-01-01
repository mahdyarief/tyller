use super::*;

/// Only the ticket crosses the unlocked I/O boundary.
pub(in super::super) struct Ticket {
    pub c: Context,
    pub ask: PullAsk,
    repository: Option<String>,
    wait: WaitTask,
    attempt: u8,
}

impl Writer {
    pub(in super::super) fn claim_wait(
        &mut self,
        host: &dyn Host,
        at: u64,
    ) -> Result<Option<Ticket>, String> {
        let mut next = self.wake.clone();
        let due = next.waits.0.iter_mut().find(|e| {
            e.status.ask.trigger == WaitTrigger::Pull
                && !e.reading
                && e.status.next.is_some_and(|t| t <= at)
        });
        let Some(entry) = due else { return Ok(None) };
        let c = entry.by.context(self);
        let wait = entry.status.ask.clone();
        let ask = PullAsk {
            task: wait.task,
            link: wait.link.clone().ok_or(STALE)?,
        };
        let mut ticket = None;
        if !entry.allowed(host, &c, self.selection.engine)
            || !host.current(&c, &ChatAction::ReadPull(ask.clone()))
            || !tasks(&c)?.tasks.iter().any(|t| {
                t.id == ask.task && t.created_at == entry.created && matches_task(t, &wait)
            })
        {
            entry.end(Cancelled, at, 0);
        } else if entry.status.attempts >= 3 {
            entry.end(Failed, at, self.change.revision);
        } else {
            entry.status.attempts += 1;
            entry.reading = true;
            ticket = Some(Ticket {
                c,
                ask,
                wait,
                repository: entry.origin.repository.clone(),
                attempt: entry.status.attempts,
            });
        }
        // Charge before the read. Reopening releases the in-memory claim only.
        next.save(self)?;
        self.wake = next;
        self.deliver_waits(host)?;
        Ok(ticket)
    }

    pub(in super::super) fn accept_wait(
        &mut self,
        host: &dyn Host,
        ticket: Ticket,
        at: u64,
        receive: impl FnOnce(&mut Writer, &Context) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let Ticket {
            c,
            ask,
            wait,
            attempt,
            repository,
        } = ticket;
        if self.blocked
            || self.draining
            || self.workspace != c.workspace
            || self.space != c.space
            || self.change.activation_epoch != c.activation
        {
            return Ok(false);
        }
        let found = self.wake.waits.0.iter_mut().position(|e| {
            e.reading
                && e.origin.repository == repository
                && e.status.ask == wait
                && e.status.attempts == attempt
                && e.by == Principal::from(&c)
        });
        let Some(index) = found else { return Ok(false) };
        self.wake.waits.0[index].reading = false;
        let entry = &self.wake.waits.0[index];
        let current = entry.allowed(host, &c, self.selection.engine)
            && host.current(&c, &ChatAction::ReadPull(ask))
            && tasks(&c)?.tasks.iter().any(|t| {
                t.id == wait.task && t.created_at == entry.created && matches_task(t, &wait)
            });
        let result = if current {
            receive(self, &c)
        } else {
            Err(STALE.into())
        };
        let mut next = self.wake.clone();
        let entry = &mut next.waits.0[index];
        match result {
            Ok(true) => entry.end(Checked, at, 0),
            Err(e) if e == STALE || e == "not granted" => entry.end(Cancelled, at, 0),
            Err(e) if e == BLOCKED => return Err(e),
            _ if attempt >= 3 => entry.end(Failed, at, self.change.revision),
            _ => {
                entry.status.state = Retrying;
                entry.status.next = Some(at + if attempt == 1 { 60 } else { 300 });
            }
        }
        next.save(self)?;
        self.wake = next;
        self.deliver_waits(host)?;
        Ok(true)
    }
}

/// A short reference like #12 must not follow a change of remote.
/// Keep only a digest, never the remote URL or local Git configuration.
pub(in super::super) fn repository(app: &AppHandle, root: &str) -> Result<String, String> {
    use crate::modules::{
        git::{open_worktree, remote_config},
        workspace::{WorkspaceEnv, WorkspaceRegistry},
        workspace_state::worker_request::fingerprint,
    };
    let registry = app.state::<WorkspaceRegistry>();
    let repo =
        open_worktree(&registry, root, &WorkspaceEnv::Local).map_err(|_| "github_unavailable")?;
    let config = remote_config(&repo).map_err(|_| "github_unavailable")?;
    if config.is_empty() {
        return Err(STALE.into());
    }
    fingerprint((repo.local_path, config))
}

impl Ticket {
    pub(in super::super) fn read(
        &self,
        app: &impl pr::Reader,
        remote: impl Fn() -> Result<String, String>,
    ) -> Result<pr::Reading, String> {
        self.verify(&remote()?)?;
        let result = pr::check(app, &self.c, &self.ask, self.wait.revision);
        self.verify(&remote()?)?;
        result
    }

    pub(in super::super) fn receive(
        self,
        app: &impl pr::Reader,
        host: &dyn Host,
        w: &mut Writer,
        reading: Result<pr::Reading, String>,
        at: u64,
    ) -> Result<bool, String> {
        w.accept_wait(host, self, at, |w, c| {
            let reading = reading?;
            reading.apply(app, w, c)?;
            Ok(reading.available())
        })
    }

    pub(in super::super) fn verify(&self, current: &str) -> Result<(), String> {
        if self.repository.as_deref() == Some(current) {
            Ok(())
        } else {
            Err(STALE.into())
        }
    }
}

fn tick(id: &str) -> Result<bool, String> {
    let Some((slot, host)) = scheduler::watched(id)? else {
        return Ok(false);
    };
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let Some(w) = guard.as_mut().filter(|w| !w.blocked && !w.draining) else {
        return Ok(false);
    };
    if crate::modules::workspace_state::session_ending() {
        return Ok(false);
    }
    let at = now();
    let mut changed = w.collect_waits(&*host, at)?;
    if let Some(app) = scheduler::app() {
        let due = w.wake.waits.due();
        let ticket = w.claim_wait(&*host, at)?;
        changed |= due != w.wake.waits.due();
        if let Some(ticket) = ticket {
            drop(guard);
            let reading = ticket.read(app, || repository(app, &ticket.c.space.root));
            guard = slot.lock().map_err(|_| BLOCKED)?;
            let Some(w) = guard.as_mut() else {
                return Ok(false);
            };
            changed |= ticket.receive(app, &*host, w, reading, now())?;
        }
    }
    let w = guard.as_mut().ok_or(STALE)?;
    scheduler::register(&slot, w, &host, false);
    let again = w.wake.waits.due().is_some_and(|t| t <= now());
    if changed {
        let space = w.space.clone();
        w.wait_reply(true)?;
        let change = w.change.clone();
        drop(guard);
        host.notify(&space, &change);
    }
    Ok(again)
}

pub(in super::super) fn timer(id: String, due: u64) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        loop {
            let time = now();
            if time < due {
                tokio::time::sleep(Duration::from_secs((due - time).min(300))).await;
                continue;
            }
            let id = id.clone();
            match tauri::async_runtime::spawn_blocking(move || tick(&id)).await {
                Ok(Ok(false)) => return,
                Ok(Ok(true)) => tokio::time::sleep(Duration::from_secs(1)).await,
                _ => tokio::time::sleep(Duration::from_secs(60)).await,
            }
        }
    })
}

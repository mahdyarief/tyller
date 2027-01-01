use super::*;
use crate::modules::workspace::WorkspaceRegistry;

pub(in super::super) struct Reading {
    pub(super) request: PullAsk,
    pub(super) by: Principal,
    pub(super) batch: Batch,
    pub(super) at: u64,
}

pub(in super::super) trait Reader {
    fn task(&self, c: &Context, ask: &PullAsk) -> Result<(u64, Vec<String>), String>;
    fn read(&self, request: Request, link: &str) -> Result<Batch, String>;
    fn commit(&self, c: Context, reading: &Reading) -> Result<ChatReply, String>;
}

impl Reader for AppHandle {
    fn task(&self, c: &Context, ask: &PullAsk) -> Result<(u64, Vec<String>), String> {
        let action = ChatAction::ReadPull(ask.clone());
        if !self.current(c, &action) {
            return Err(STALE.into());
        }
        access::check(self, c, &action)?;
        Workers::pull_task(&self.state::<Mutex<Workers>>(), &scope(c), ask.task)
    }
    fn read(&self, request: Request, link: &str) -> Result<Batch, String> {
        request.check(&self.state::<WorkspaceRegistry>(), Some(link))
    }
    fn commit(&self, c: Context, reading: &Reading) -> Result<ChatReply, String> {
        let id = c.space.id.clone();
        super::super::super::execute(self, c, ChatAction::Snapshot {}, None)?;
        let slot = SPACES
            .lock()
            .map_err(|_| BLOCKED)?
            .get(&id)
            .cloned()
            .ok_or(STALE)?;
        let mut guard = slot.lock().map_err(|_| BLOCKED)?;
        let w = guard.as_mut().ok_or(STALE)?;
        let c = reading.by.context(w);
        reading.accept(self, w, &c, true)?;
        let host: Arc<dyn Host> = Arc::new(self.clone());
        scheduler::register(&slot, w, &host, false);
        let (space, mut change) = (w.space.clone(), w.refresh()?);
        change.asks = Some(drive::activity_time());
        drop(guard);
        host.notify(&space, &change);
        Ok(ChatReply::Changed { change })
    }
}

fn scope(c: &Context) -> Scope {
    Scope {
        workspace: c.workspace.clone(),
        space: c.space.id.clone(),
        root: c.space.root.clone(),
        activation: c.activation,
    }
}

pub(super) fn snapshot(app: &impl Reader, c: &Context, ask: &PullAsk) -> Result<Request, String> {
    let (revision, links) = app.task(c, ask)?;
    if !links.contains(&ask.link) {
        return Err(STALE.into());
    }
    Ok(Request {
        scope: scope(c),
        task: ask.task,
        revision,
        links,
    })
}

impl Reading {
    pub(in super::super) fn available(&self) -> bool {
        self.status().is_some()
    }
    pub(in super::super) fn status(&self) -> Option<PullStatus> {
        let row = self.batch.rows.first()?;
        Some(
            row.seen
                .as_ref()?
                .status(self.request.task, row.link.clone(), self.at),
        )
    }
    pub(in super::super) fn accept(
        &self,
        app: &impl Reader,
        w: &mut Writer,
        c: &Context,
        manual: bool,
    ) -> Result<(), String> {
        if self.by != Principal::from(c) || self.batch.request != snapshot(app, c, &self.request)? {
            return Err(STALE.into());
        }
        self.batch.save(w, self.at, manual)
    }

    pub(in super::super) fn apply(
        &self,
        app: &impl Reader,
        w: &mut Writer,
        c: &Context,
    ) -> Result<(), String> {
        self.accept(app, w, c, false)
    }
}
impl Batch {
    fn matches_writer(&self, w: &Writer) -> bool {
        let s = &self.request.scope;
        w.space.id == s.space
            && w.space.root == s.root
            && w.workspace == s.workspace
            && w.change.activation_epoch == s.activation
            && !w.blocked
            && !w.draining
            && self.current()
    }

    fn save(&self, w: &mut Writer, at: u64, manual: bool) -> Result<(), String> {
        if !self.matches_writer(w) {
            return Err(STALE.into());
        }
        let mut next = w.wake.clone();
        let lines = self.record(&mut next, at, manual);
        next.save(w)?;
        w.wake = next;
        for line in lines {
            w.task_notice(self.request.task, line)?;
        }
        Ok(())
    }

    fn record(&self, next: &mut super::super::State, at: u64, manual: bool) -> Vec<String> {
        next.pulls.retain_current(self);
        let task = self.request.task;
        let mut lines = vec![];
        for row in &self.rows {
            let line = next.pulls.note(
                task,
                row.link.clone(),
                self.repo.clone(),
                row.number,
                row.seen.clone(),
                at,
            );
            if manual && row.seen.is_some() {
                next.reminders.looked(task);
                lines.extend(line);
            }
        }
        lines
    }

    /// The gate has already admitted the caller twice. A terminal may do
    /// this before chat opens. Serialize with the first opener without
    /// restoring jobs, creating a turn or acquiring the workers lock.
    pub(crate) fn publish(&self, app: &AppHandle) {
        if self.publish_to(app).is_err() {
            log::warn!("Could not save the task pull request check");
        }
    }

    pub(in super::super) fn publish_to(&self, host: &dyn Host) -> Result<(), String> {
        let key = &self.request.scope;
        let space = SpaceKey {
            id: key.space.clone(),
            root: key.root.clone(),
        };
        let c = Context {
            caller: Caller::Desktop(scheduler::window(&space)),
            workspace: key.workspace.clone(),
            activation: key.activation,
            space,
        };
        let slot = SPACES
            .lock()
            .map_err(|_| BLOCKED)?
            .entry(key.space.clone())
            .or_default()
            .clone();
        let mut guard = slot.lock().map_err(|_| BLOCKED)?;
        if !host.current(&c, &ChatAction::Snapshot {}) || !self.current() {
            return Err(STALE.into());
        }
        let Some(w) = guard.as_mut() else {
            let mut next = super::super::State::load(&c)?;
            self.record(&mut next, now(), false);
            std::fs::create_dir_all(journal::directory(&c.workspace, &c.space)?)
                .map_err(|_| BLOCKED)?;
            return next.save_at(&c.workspace, &c.space);
        };
        self.save(w, now(), false)?;
        let mut change = w.refresh()?;
        change.asks = Some(drive::activity_time());
        drop(guard);
        host.notify(&c.space, &change);
        Ok(())
    }
}

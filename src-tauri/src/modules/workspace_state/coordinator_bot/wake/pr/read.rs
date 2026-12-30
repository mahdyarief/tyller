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
        super::super::super::execute(self, c, ChatAction::Snapshot {})?;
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
        let (space, change) = (w.space.clone(), w.refresh()?);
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

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "The wait scheduler connects this adapter at integration"
        )
    )]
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
                if row.seen.as_ref().is_some_and(Seen::over) {
                    next.reminders
                        .finish(task, &format!("Pull request #{}", row.number));
                }
                lines.extend(line);
            }
        }
        next.save(w)?;
        w.wake = next;
        for line in lines {
            w.notice(line)?;
        }
        Ok(())
    }

    /// Only after the ordinary caller has been admitted a second time.
    /// Never acquire a writer from inside a workspace or worker lock.
    pub(crate) fn publish(&self, app: &AppHandle) {
        let key = &self.request.scope;
        let Some(slot) = SPACES
            .lock()
            .ok()
            .and_then(|all| all.get(&key.space).cloned())
        else {
            return;
        };
        let Ok(mut guard) = slot.lock() else { return };
        let Some(w) = guard.as_mut() else { return };
        if self.save(w, now(), false).is_err() {
            return;
        }
        let Ok(change) = w.refresh() else { return };
        let space = w.space.clone();
        drop(guard);
        app.notify(&space, &change);
    }
}

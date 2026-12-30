//! `workers:<spaceId>`: tells an open panel that its list has changed.
//!
//! The value is only `{ activationEpoch, revision, waiting }`. The revision
//! comes from comparing what the panel would list, so no call site has to
//! announce it. `waiting` counts the open decisions of the Space; a closed
//! panel asks how many of them are its own.
use super::*;

mod leaders;

/// Orders publications; the workers lock is never held while publishing.
static PUBLISH: Mutex<()> = Mutex::new(());

/// How soon a failed write of a task list is tried again.
const SAVE_RETRY_MS: u64 = 30_000;

pub(super) struct Panel {
    epoch: u64,
    revision: u64,
    listed: String,
    /// What only the board shows: the Coordinator and an unsaved list.
    around: Value,
    waiting: usize,
}

impl Panel {
    /// Nothing is published until there was something to list.
    fn value(&self) -> Option<Value> {
        (self.revision > 0)
            .then(|| json!({"activationEpoch":self.epoch,"revision":self.revision,"waiting":self.waiting}))
    }
}

impl Workers {
    /// Everything the panel lists for one Space, as one comparable value.
    fn listed(
        &self,
        space: &str,
        last_provider: Option<&str>,
        approval: &str,
        can_start: bool,
        can_set_approval: bool,
    ) -> Result<String, String> {
        let now = clock();
        let coordinator_owner = self
            .coordinators
            .get(space)
            .filter(|c| c.live)
            .map(|c| Owner::Terminal(c.pty));
        let mut runs: Vec<_> = self
            .live
            .iter()
            .filter(|(_, r)| r.space == space && !r.hidden)
            .map(|(id, r)| {
                let mail = r.inbox.list(id).map_or(0, |m| m.len());
                let file = r.artifact.as_ref().and_then(|a| a.path.as_ref());
                let child = r.coordinator.is_some() && coordinator_owner == r.coordinator;
                (
                    id,
                    &r.name,
                    r.revision,
                    r.task_revision,
                    run_status(r),
                    (&r.report, file, &r.talk.checkout),
                    mail,
                    child,
                    (r.paste_state, r.is_free(), r.quiet_since()),
                    r.reach(&self.contacts, now),
                )
            })
            .collect();
        runs.sort_by_key(|row| row.0);
        let can_allow = self
            .coordinators
            .get(space)
            .is_some_and(|c| c.live && c.allow.is_some());
        let finished: Vec<_> = self
            .tasks
            .finished(space)
            .iter()
            .map(|t| {
                (
                    t.task_id.as_str(),
                    t.state.as_str(),
                    t.ended_at,
                    &t.checkout,
                    self.finished_reach.get(&t.task_id).copied(),
                )
            })
            .collect();
        let mut bot: Vec<_> = self
            .bots
            .get(space)
            .into_iter()
            .flat_map(|b| b.proposals.iter())
            .filter(|(_, p)| p.member.is_some() && p.until > now)
            .map(|(id, _)| id)
            .collect();
        bot.sort();
        let tasks = (self.tasklists.listed(space, now), bot);
        fingerprint((
            runs,
            finished,
            tasks,
            self.coordinators
                .get(space)
                .map(|c| (c.listed(), c.reach(&self.contacts, now, true))),
            last_provider,
            approval,
            can_start,
            can_set_approval,
            can_allow,
        ))
    }

    fn note(
        &mut self,
        space: &str,
        epoch: u64,
        last_provider: Option<&str>,
        approval: &str,
        can_start: bool,
        can_set_approval: bool,
    ) -> Result<(), String> {
        let listed = self.listed(space, last_provider, approval, can_start, can_set_approval)?;
        // Not something to list, so it starts no topic by itself.
        let around = self.board_state(space, epoch);
        let empty = Workers::default().listed(
            space,
            last_provider,
            approval,
            can_start,
            can_set_approval,
        )?;
        let waiting = self.waiting(space, None) + coordinator_bot::pending_actions(space, epoch);
        let panel = self.panels.entry(space.to_owned()).or_insert(Panel {
            epoch,
            revision: 0,
            listed: empty,
            around: around.clone(),
            waiting: 0,
        });
        if panel.listed != listed || panel.waiting != waiting || panel.around != around {
            panel.listed = listed;
            panel.around = around;
            panel.revision += 1;
        }
        panel.epoch = epoch;
        panel.waiting = waiting;
        Ok(())
    }

    /// The expiry to sleep until, unless an earlier or equal one is planned.
    fn plan_wake(&mut self) -> Option<u64> {
        let now = clock();
        let earliest = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let next = self
            .panels
            .keys()
            .filter_map(|space| {
                let coord = self.coordinators.get(space).and_then(|c| {
                    earliest(
                        earliest(c.next_expiry(), c.wake_at(now)),
                        c.reach_wake(&self.contacts, now),
                    )
                });
                let runs = self
                    .live
                    .values()
                    .filter(|r| r.space == *space && !r.hidden)
                    .filter_map(|r| earliest(r.reach_wake(&self.contacts, now), r.output_wake()))
                    .min();
                let bot = self.bots.get(space).and_then(|b| {
                    b.proposals
                        .values()
                        .filter(|p| p.until > now && p.member.is_some())
                        .map(|p| p.until)
                        .min()
                });
                let retry = self
                    .tasklists
                    .is_unsaved(space)
                    .then_some(now + SAVE_RETRY_MS);
                let snooze = self.tasklists.snooze_end(space, now);
                earliest(
                    snooze,
                    earliest(retry, earliest(bot, earliest(coord, runs))),
                )
            })
            .min()?;
        if self.wake.is_some_and(|planned| planned <= next) {
            return None;
        }
        self.wake = Some(next);
        self.wake
    }

    /// Bring every known Space up to date. A Space that is off or gone loses
    /// its entry, so its topic loses its value.
    fn sync_panels(
        &mut self,
        model: &Workspace,
        boot: &str,
        opened: Option<&str>,
        workspace_path: Option<&std::path::Path>,
        mut refresh: impl FnMut(&mut Self, &HostView<'_>),
    ) -> Vec<(String, Option<Value>)> {
        let mut ids: Vec<String> = self.panels.keys().cloned().collect();
        ids.extend(
            self.bots
                .keys()
                .filter(|id| !self.panels.contains_key(*id) && opened != Some(id.as_str()))
                .cloned(),
        );
        ids.extend(
            opened
                .filter(|id| !self.panels.contains_key(*id))
                .map(Into::into),
        );
        ids.into_iter()
            .map(|id| {
                let space = model.spaces().iter().find(|s| s.meta.id == id);
                let pref = space
                    .and_then(|s| s.meta.orchestration)
                    .filter(|pref| pref.enabled);
                let scope = SpaceScope::new(boot, &id, "host");
                if let (Some(pref), Ok(scope)) = (pref, scope) {
                    let epoch = u64::from(pref.activation_epoch);
                    let view = HostView {
                        scope: &scope,
                        enabled: true,
                        activation_epoch: epoch,
                        permissions: Permissions::none(),
                        now_ms: clock(),
                    };
                    refresh(self, &view);
                    let team = workspace_path.and_then(|path| {
                        let root = space.and_then(|s| s.meta.root.clone()).unwrap_or_default();
                        let path = super::super::team_store::path(path, &id, &root).ok()?;
                        super::super::team_store::load(&path).ok()
                    });
                    let last_provider = team
                        .as_ref()
                        .and_then(|t| t.coordinator.as_ref())
                        .and_then(|c| c.provider.clone());
                    let approval = team
                        .as_ref()
                        .map(|t| {
                            let (mode, levels) = (t.approval_mode().as_str(), t.sub_levels());
                            format!("{mode}:{}:{levels}:{}", t.full_access(), t.plan_first)
                        })
                        .unwrap_or_default();
                    let can_start = view.permissions.allows(Permission::Approve);
                    let can_set_approval = view.permissions.allows(Permission::Assign)
                        && view.permissions.allows(Permission::Approve);
                    let _ = self.note(
                        &id,
                        epoch,
                        last_provider.as_deref(),
                        &approval,
                        can_start,
                        can_set_approval,
                    );
                } else {
                    self.panels.remove(&id);
                    self.coordinators.remove(&id);
                    self.bots.remove(&id);
                    self.exited.retain(|p| p.space != id);
                    if space.is_some() {
                        self.coordinator_ended(&id, clock());
                    } else {
                        self.tasks.forget(&id);
                        self.tasklists.forget(&id);
                    }
                }
                let value = self.panels.get(&id).and_then(Panel::value);
                (topic(&id), value)
            })
            .collect()
    }
}

fn topic(space: &str) -> String {
    format!("workers:{space}")
}

/// Publish what changed. `opened` is a Space that somebody just asked about.
pub(super) fn sync(app: &AppHandle, opened: Option<&str>) {
    publish(app, opened, false);
}

/// The state part of one publication: tasks, live runs, panels and revisions.
pub(super) struct Synced {
    pub updates: Vec<(String, Option<Value>)>,
    pub active: bool,
    pub wake: Option<u64>,
}

/// Updates every known Space from the current state; used by `publish` and by
/// tests that run the real list and revision path without an app.
pub(super) fn sync_host(
    host: &mut Workers,
    model: &Workspace,
    boot: &str,
    opened: Option<&str>,
    workspace_path: Option<&std::path::Path>,
    mut refresh: impl FnMut(&mut Workers, &HostView<'_>),
) -> Synced {
    if let Some(path) = workspace_path {
        for space in model.spaces() {
            let id = space.meta.id.as_str();
            if host.panels.contains_key(id) || opened == Some(id) {
                if let Ok(tasks_path) = super::super::team_store::tasks_path(
                    path,
                    id,
                    space.meta.root.as_deref().unwrap_or_default(),
                ) {
                    host.tasks.ensure(id, tasks_path);
                }
                if let Ok(list_path) = super::super::task_list::tasklist_path(
                    path,
                    id,
                    space.meta.root.as_deref().unwrap_or_default(),
                ) {
                    host.ensure_tasklist(id, list_path);
                }
            }
        }
    }
    let updates = host.sync_panels(model, boot, opened, workspace_path, |host, view| {
        refresh(host, view);
    });
    let active = !host.panels.is_empty();
    let wake = host.plan_wake();
    Synced {
        updates,
        active,
        wake,
    }
}

/// Closes the tabs of workers that were stopped after their report. A tab that
/// is the last of its Space stays.
fn close_ended(app: &AppHandle, s: &mut Session, tabs: Vec<u32>) -> Result<(), String> {
    if tabs.is_empty() {
        return Ok(());
    }
    let before = view_bytes(&s.model);
    let spaces = close_tabs(&mut s.model, tabs);
    if s.commit_publish(&app.state::<StateStream>(), &spaces, &before)? {
        app.state::<WorkspaceService>().changed(s);
    }
    Ok(())
}

fn close_tabs(model: &mut Workspace, tabs: Vec<u32>) -> Vec<String> {
    // The processes are gone already: nothing is left to confirm.
    let policy = ClosePolicy {
        confirm_running_terminal: false,
    };
    let mut spaces = Vec::new();
    for tab_id in tabs {
        let closed = model
            .close_plan(CloseTarget::Tab { tab_id }, policy, |_| false)
            .and_then(|plan| model.apply_close(plan, policy, |_| false));
        if let Ok(closed) = closed {
            spaces.extend(closed.affected_space_ids);
        }
    }
    spaces
}

/// Returns whether any Space still needs watching. Only the watcher itself
/// may clear `watching`, so there is never a second one.
fn publish(app: &AppHandle, opened: Option<&str>, watcher: bool) -> bool {
    let _order = PUBLISH.lock().unwrap_or_else(|e| e.into_inner());
    let state = app.state::<Mutex<Workers>>();
    let synced = app.state::<WorkspaceService>().with_session(|s| {
        let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
        let synced = sync_host(
            &mut host,
            &s.model,
            s.stamp.boot_id.as_str(),
            opened,
            Some(&s.path),
            |host, view| host.refresh(app, view, &s.model),
        );
        let active = synced.active;
        let start = active && !host.watching;
        if active || watcher {
            host.watching = active;
        }
        let found = leaders::look(app, &mut host, clock());
        let events = host.bot_events(s);
        let closing = host.tasks.sweep_ended(&s.model);
        drop(host);
        close_ended(app, s, closing)?;
        Ok((synced.updates, active, start, synced.wake, events, found))
    });
    if tasks::flush_tasks(state.inner()) {
        // The value below was made before this write.
        expire_at(app.clone(), clock());
    }
    links::look(app);
    let Ok((updates, active, start, wake, events, found)) = synced else {
        return false;
    };
    for batch in events {
        batch.deliver(app);
    }
    found.act(app);
    let stream = app.state::<StateStream>();
    if !updates.is_empty() {
        cleanup::schedule(app);
    }
    for (topic, value) in updates {
        if stream.replace_topics([(topic.clone(), value)]) {
            stream.touch_remote_topic(&topic);
        }
    }
    if start {
        watch(app.clone());
    }
    if let Some(at) = wake {
        expire_at(app.clone(), at);
    }
    active
}

/// Sleeps once until a waiting decision expires, so it is not counted for ever.
fn expire_at(app: AppHandle, at: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(at.saturating_sub(clock()))).await;
        let _ = fs::blocking(move || {
            if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
                host.wake = host.wake.filter(|planned| *planned != at);
            }
            sync(&app, None);
            Ok(())
        })
        .await;
    });
}

/// Worker exits, tab changes and the off switch happen without a worker
/// request. This sleeps on the existing change signals and ends with the last
/// Space that has orchestration on.
fn watch(app: AppHandle) {
    let mut workspace = app.state::<WorkspaceService>().subscribe_invalidation();
    let mut pty = app.state::<PtyState>().subscribe_invalidation();
    tauri::async_runtime::spawn(async move {
        loop {
            let changed = tokio::select! {
                changed = workspace.changed() => changed,
                changed = pty.changed() => changed,
            };
            let app = app.clone();
            let active = fs::blocking(move || Ok(publish(&app, None, true))).await;
            if changed.is_err() || active != Ok(true) {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests;

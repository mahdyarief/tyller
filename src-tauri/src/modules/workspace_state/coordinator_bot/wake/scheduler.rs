//! No timers while idle, except one per Space with scheduled looks on. The worker lock can post a hint, never acquire a writer.
use super::*;
use crate::modules::workspace_state::worker_host;

struct Watch {
    slot: std::sync::Weak<Mutex<Option<Writer>>>,
    host: Arc<dyn Host>,
    space: SpaceKey,
    activation: u64,
    reports: HashMap<String, u32>,
    quiet_until: Option<Instant>,
    posted: bool,
    restart: bool,
    timer: Option<Timer>,
    reminder: Option<Timer>,
    wait: Option<Timer>,
}
static WATCH: LazyLock<Mutex<HashMap<String, Watch>>> = LazyLock::new(Default::default);
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

struct Timer {
    key: (u64, u64),
    task: tauri::async_runtime::JoinHandle<()>,
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) fn remember(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// The desktop window that shows the Space now. `Host::current` still checks it.
/// The app is handed over at boot, so this is the main window only in tests.
pub(super) fn window(space: &SpaceKey) -> String {
    APP.get()
        .and_then(|app| {
            app.state::<WorkspaceService>()
                .with_session(|s| Ok(local_root(&s.model, &space.id)?.0.window().to_owned()))
                .ok()
        })
        .unwrap_or_else(|| "main".into())
}

fn timer(id: String, key: (u64, u64)) -> Timer {
    let (due, slot) = key;
    let task = tauri::async_runtime::spawn(async move {
        while let look::Phase::Wait(time) = look::phase(now(), due, slot) {
            tokio::time::sleep(time).await;
        }
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if look_due(&id, due).is_err() {
                log::warn!("Scheduled look deferred")
            }
        })
        .await;
    });
    Timer { key, task }
}

#[cfg(test)]
pub(super) fn armed(id: &str) -> bool {
    WATCH
        .lock()
        .is_ok_and(|all| all.get(id).is_some_and(|w| w.timer.is_some()))
}

/// The activation a Space is watched for and when it looks again by itself.
#[cfg(test)]
pub(super) fn waits(id: &str) -> Option<(u64, Option<u64>)> {
    let all = WATCH.lock().unwrap();
    let watch = all.get(id)?;
    Some((watch.activation, watch.reminder.as_ref().map(|t| t.key.0)))
}

type Watched = (Slot, Arc<dyn Host>);

pub(super) fn app() -> Option<&'static AppHandle> {
    APP.get()
}

pub(super) fn watched(id: &str) -> Result<Option<Watched>, String> {
    let all = WATCH.lock().map_err(|_| BLOCKED)?;
    let Some(watch) = all.get(id) else {
        return Ok(None);
    };
    Ok(Some((
        watch.slot.upgrade().ok_or(STALE)?,
        watch.host.clone(),
    )))
}

/// Tells the owner the reminders that are due now.
pub(super) fn tell(id: &str) -> Result<(), String> {
    let Some((slot, host)) = watched(id)? else {
        return Ok(());
    };
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let Some(w) = guard.as_mut().filter(|w| !w.blocked) else {
        return Ok(());
    };
    if crate::modules::workspace_state::session_ending() {
        return Ok(());
    }
    let owed = w.wake.moves.due().is_some_and(|due| due <= now());
    let told = w.remind(&*host, now())?;
    if owed || told {
        signal(id);
    }
    if !told {
        return Ok(());
    }
    register(&slot, w, &host, false);
    let (space, change) = (w.space.clone(), w.refresh()?);
    drop(guard);
    host.notify(&space, &change);
    Ok(())
}

/// One change by a person, with the rights checked again under the lock.
fn change(
    app: &AppHandle,
    c: Context,
    apply: impl FnOnce(&mut Writer, &dyn Host, &Context) -> Result<(), String>,
) -> Result<ChatReply, String> {
    let id = c.space.id.clone();
    // The usual entry opens the journal and replaces a writer of an older Space.
    super::super::execute(app, c.clone(), ChatAction::Snapshot {})?;
    remember(app);
    let slot = SPACES.lock().map_err(|_| BLOCKED)?.get(&id).cloned();
    let slot = slot.ok_or(STALE)?;
    let host: Arc<dyn Host> = Arc::new(app.clone());
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let w = guard.as_mut().ok_or(STALE)?;
    if w.workspace != c.workspace || w.space != c.space || w.change.activation_epoch != c.activation
    {
        return Err(STALE.into());
    }
    let before = w.change.revision;
    apply(w, &*host, &c)?;
    register(&slot, w, &host, false);
    let (space, mut change) = (w.space.clone(), w.refresh()?);
    if before == change.revision {
        change.asks = Some(drive::activity_time());
    }
    drop(guard);
    host.notify(&space, &change);
    Ok(ChatReply::Changed { change })
}

/// Sets or ends the reminder of one task for a person.
pub(in super::super::super) fn remind(
    app: &AppHandle,
    c: Context,
    ask: Reminding,
) -> Result<ChatReply, String> {
    change(app, c, |w, host, c| w.set_reminder(host, c, ask, now()))
}

pub(in super::super::super) fn wait_pull(
    app: &AppHandle,
    c: Context,
    ask: WaitTask,
) -> Result<ChatReply, String> {
    let origin = waits::Origin {
        via_mcp: false,
        repository: Some(waits::repository(app, &c.space.root)?),
    };
    change(app, c, |w, host, c| {
        w.edit_wait(
            host,
            c,
            ChatAction::WaitTask(ask),
            now(),
            origin,
            |state, w| state.save(w),
        )
        .map(|_| ())
    })
}

/// Asks GitHub once, for a person and without holding the chat.
pub(in super::super::super) fn read_pull(
    app: &AppHandle,
    c: Context,
    ask: PullAsk,
) -> Result<ChatReply, String> {
    if !app.current(&c, &ChatAction::ReadPull(ask.clone()))
        || !worker_host::has_link(app, &c.space.id, ask.task, &ask.link)
    {
        return Err(STALE.into());
    }
    let seen = read_link(app, &c, &ask)?;
    change(app, c, |w, host, c| w.note_pull(host, c, ask, seen, now()))
}

pub(super) fn read_link(app: &AppHandle, c: &Context, ask: &PullAsk) -> Result<pr::Seen, String> {
    let action = ChatAction::ReadPull(ask.clone());
    if !app.current(c, &action) {
        return Err(STALE.into());
    }
    let (number, item) = crate::modules::github::commands::read_pull(app, &c.space.root, &ask.link)
        .map_err(|_| "github_unavailable")?;
    let pull = item.pull.ok_or("github_unavailable")?;
    Ok(pr::Seen {
        number,
        state: item.state,
        head: pull.head_sha,
        checks: pull.checks.map(|checks| checks.state),
    })
}

fn look_due(id: &str, due: u64) -> Result<(), String> {
    let Some((slot, host)) = watched(id)? else {
        return Ok(());
    };
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let Some(w) = guard.as_mut().filter(|w| !w.blocked) else {
        return Ok(());
    };
    if crate::modules::workspace_state::session_ending() {
        return Ok(());
    }
    let ticket = w.look_due(&*host, due, now())?;
    register(&slot, w, &host, false);
    let (space, change) = (w.space.clone(), w.change.clone());
    drop(guard);
    host.notify(&space, &change);
    if let (Some(ticket), Some(app)) = (ticket, APP.get()) {
        look::launch(app.clone(), slot, host, ticket);
    }
    Ok(())
}

pub(super) fn register(slot: &Slot, w: &Writer, host: &Arc<dyn Host>, restart: bool) {
    let Ok(mut all) = WATCH.lock() else { return };
    if w.blocked {
        all.remove(&w.space.id);
    } else {
        if all.get(&w.space.id).is_some_and(|watch| {
            watch.space != w.space || watch.activation != w.change.activation_epoch
        }) {
            all.remove(&w.space.id);
        }
        let watch = all
            .entry(w.space.id.clone())
            .and_modify(|entry| entry.restart |= restart)
            .or_insert_with(|| Watch {
                space: w.space.clone(),
                activation: w.change.activation_epoch,
                reports: HashMap::new(),
                quiet_until: None,
                slot: Arc::downgrade(slot),
                host: host.clone(),
                posted: false,
                restart,
                timer: None,
                reminder: None,
                wait: None,
            });
        let wait = w.wake.waits.due().map(|t| (t, 0));
        if watch.wait.as_ref().map(|t| t.key) != wait {
            watch.wait = wait.map(|key| Timer {
                key,
                task: waits::timer(w.space.id.clone(), key.0),
            });
        }
        let key = w.wake.look.timer();
        if watch.timer.as_ref().map(|t| t.key) != key {
            watch.timer = key.map(|key| timer(w.space.id.clone(), key));
        }
        let due = w.wake.reminders.due().into_iter().chain(w.wake.moves.due());
        let key = due.min().map(|due| (due, 0));
        if watch.reminder.as_ref().map(|t| t.key) != key {
            watch.reminder = key.map(|key| Timer {
                key,
                task: reminder::timer(w.space.id.clone(), key.0),
            });
        }
    }
}

// Called under the worker lock. Only adjust batching here. A durable
// journal publish is what makes a report eligible for delivery.
pub(in super::super::super::super) fn report(
    space: &SpaceKey,
    activation: u64,
    run: &str,
    revision: u32,
    progress: bool,
) {
    let Ok(mut all) = WATCH.lock() else { return };
    let Some(w) = all.get_mut(&space.id) else {
        return;
    };
    if w.space != *space || activation != w.activation {
        return;
    }
    let last = w.reports.entry(run.to_owned()).or_default();
    if revision <= *last {
        return;
    }
    *last = revision;
    w.quiet_until = progress.then(|| Instant::now() + Duration::from_secs(2));
}
pub(in super::super::super::super) fn signal(id: &str) {
    let Ok(mut all) = WATCH.lock() else { return };
    let Some(watch) = all.get_mut(id) else { return };
    if watch.posted {
        return;
    }
    watch.posted = true;
    let id = id.to_string();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(350)).await;
        let deadline = WATCH.lock().ok().and_then(|all| all.get(&id)?.quiet_until);
        if let Some(deadline) = deadline {
            tokio::time::sleep_until(deadline.into()).await;
        }
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if process(&id).is_err() {
                log::warn!("Automatic coordinator turn deferred")
            }
        })
        .await;
    });
}

impl Writer {
    /// One pass over the worker events. Tells whether an open page has something new to read.
    pub(super) fn look_again(
        &mut self,
        host: &dyn Host,
        restart: bool,
    ) -> Result<(ChatChanged, bool), String> {
        let before = self.change.revision;
        let asked = self.wake.follow.status().asked;
        if self.wake.reopen(now()) {
            self.wake.save(self)?;
        }
        self.first_in_line(host)?;
        if self.wake.watching() {
            self.reconcile(host, restart)?;
        } else {
            self.delegated(host)?;
        }
        self.next_move(host, now(), restart)?;
        self.line_up(host)?;
        let mut change = self.refresh()?;
        if self.wake.follow.status().asked != asked {
            change.asks = Some(drive::activity_time());
        }
        let changed = change.revision > before || change.asks.is_some();
        Ok((change, changed))
    }
}

pub(super) fn process(id: &str) -> Result<(), String> {
    let (slot, host, restart) = {
        let mut all = WATCH.lock().map_err(|_| BLOCKED)?;
        let Some(watch) = all.get_mut(id) else {
            return Ok(());
        };
        watch.posted = false;
        watch.quiet_until = None;
        watch.reports.clear();
        (
            watch.slot.upgrade().ok_or(STALE)?,
            watch.host.clone(),
            std::mem::take(&mut watch.restart),
        )
    };
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let Some(w) = guard.as_mut() else {
        return Ok(());
    };
    if w.blocked || crate::modules::workspace_state::session_ending() {
        return Ok(());
    }
    if !w.draining
        && w.collect_waits(&*host, now()).unwrap_or_else(|_| {
            log::warn!("Task wait delivery deferred");
            false
        })
    {
        register(&slot, w, &host, restart);
        w.wait_reply(true)?;
        let (space, change) = (w.space.clone(), w.change.clone());
        drop(guard);
        host.notify(&space, &change);
        signal(id);
        return Ok(());
    }
    // An unfinished reply holds back turns, never a promise.
    let promised = w.hear_promises()? | w.watch_waits(&*host, now())?;
    if promised {
        register(&slot, w, &host, false);
    }
    if w.draining {
        return Ok(());
    }
    if w.cut_for_owner()?.is_some() {
        // No turn can start, but what stays open gets its question in time.
        w.next_move(&*host, now(), restart)?;
        register(&slot, w, &host, false);
        return Ok(());
    }
    if w.scheduled {
        // Completion publishes another hint. Cover the short gap before drive releases the slot.
        if w.active.is_none() && w.queue.is_empty() {
            signal(id);
        }
        return Ok(());
    }
    let (change, changed) = w.look_again(&*host, restart)?;
    if let Some(app) = APP.get() {
        let desktop = Principal::Desktop(window(&w.space)).context(w);
        for task in w.unattended(&*host) {
            if worker_host::ask_lost(app, &desktop, task).is_err() {
                log::warn!("Could not ask the owner about lost work");
            }
        }
    }
    let changed = changed || promised;
    let space = w.space.clone();
    let tidy = w.tidy_due(&*host, now()).unwrap_or_else(|_| {
        log::warn!("Old notes could not be checked");
        None
    });
    finish(slot.clone(), guard, host.clone(), space, change, changed);
    if let (Some(ticket), Some(app)) = (tidy, APP.get()) {
        look::launch(app.clone(), slot, host, ticket);
    }
    Ok(())
}

pub(in super::super::super) fn recover(app: &AppHandle, c: Context) -> Result<(), String> {
    remember(app);
    enter(Arc::new(app.clone()), c)
}

/// Opens the chat of a Space that was started or switched on, without a page.
pub(super) fn enter(host: Arc<dyn Host>, c: Context) -> Result<(), String> {
    if !host.current(&c, &ChatAction::Snapshot {}) {
        return Ok(());
    }
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .entry(c.space.id.clone())
        .or_default()
        .clone();
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    if guard.is_none() {
        let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space)?)?;
        w.restore_jobs(&*host)?;
        *guard = Some(w);
    }
    let w = guard.as_mut().unwrap();
    // Also moves the writer of a Space that was off to its new activation.
    // shortcut: refused while the old turn is still being stopped, then the next
    // opening of the chat does it. Retry here when that is seen.
    let space = c.space.clone();
    w.apply(&*host, c, ChatAction::Snapshot {})?;
    register(&slot, w, &host, true);
    let change = w.change.clone();
    finish(slot.clone(), guard, host, space, change, true);
    Ok(())
}

pub(crate) fn permissions_changed(app: &AppHandle) {
    teardown::permissions_changed(app);
    recheck();
}
pub(crate) fn recheck() {
    let ids = WATCH
        .lock()
        .map(|m| m.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    for id in ids {
        signal(&id)
    }
}

pub(crate) fn shutdown(app: &AppHandle) {
    if let Ok(mut all) = WATCH.lock() {
        all.clear()
    }
    teardown::shutdown(app);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    launch::extra::shutdown();
}

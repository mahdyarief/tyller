//! No timers while idle, except one per Space with scheduled looks on. The worker lock can post a hint, never acquire a writer.
use super::*;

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

pub(super) fn remember(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// The desktop window that shows the Space now. `Host::current` still checks it.
/// shortcut: the main window until recovery or a look hands over the app, pass it
/// at boot when a first run can start a Coordinator in a second window.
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

fn look_due(id: &str, due: u64) -> Result<(), String> {
    let (slot, host) = {
        let all = WATCH.lock().map_err(|_| BLOCKED)?;
        let Some(watch) = all.get(id) else {
            return Ok(());
        };
        (watch.slot.upgrade().ok_or(STALE)?, watch.host.clone())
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
            });
        let key = w.wake.look.timer();
        if watch.timer.as_ref().map(|t| t.key) != key {
            watch.timer = key.map(|key| timer(w.space.id.clone(), key));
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

fn process(id: &str) -> Result<(), String> {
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
    if w.draining || w.journal.interruption()?.is_some() {
        return Ok(());
    }
    if w.scheduled {
        // Completion publishes another hint. Cover the short gap before drive releases the slot.
        if w.active.is_none() && w.queue.is_empty() {
            signal(id);
        }
        return Ok(());
    }
    let before = w.change.revision;
    if w.wake.watching() {
        w.reconcile(&*host, restart)?;
    } else {
        w.delegated(&*host)?;
    }
    let change = w.refresh()?;
    let changed = change.revision > before;
    let space = w.space.clone();
    finish(slot.clone(), guard, host, space, change, changed);
    Ok(())
}

pub(in super::super::super) fn recover(app: &AppHandle, c: Context) -> Result<(), String> {
    remember(app);
    if !app.current(&c, &ChatAction::Snapshot {}) {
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
        w.restore_jobs(app)?;
        *guard = Some(w);
    }
    let w = guard.as_ref().unwrap();
    let host: Arc<dyn Host> = Arc::new(app.clone());
    register(&slot, w, &host, true);
    let change = w.change.clone();
    finish(slot.clone(), guard, host, c.space.clone(), change, true);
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

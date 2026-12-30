//! Typing a brief into the terminal of an automatic agent.

use super::*;

pub(super) fn visible_leaf(
    app: &AppHandle,
    model: &Workspace,
    space: &str,
    tab: u32,
    pane: u32,
    pty: u32,
) -> Result<(), String> {
    let leaf = terminal_leaf(model, tab, pane).ok_or("stale_context")?;
    if leaf.0.private || leaf.1.id != space {
        return Err("stale_context".into());
    }
    match app.state::<PtyState>().pane_target(pane, Some(pty)) {
        Some(_) => Ok(()),
        None => Err("stale_context".into()),
    }
}

/// A run still expects the brief Tyller is typing for it.
fn typing_run(run: &Live, space: &str, pty: u32) -> bool {
    run.space == space
        && run.pty == pty
        && !run.manual
        && !run.hidden
        && run.paste.is_some()
        && run.paste_state == Some("typing")
}

fn worker_still(app: &AppHandle, space: &str, run_id: &str, pty: u32) -> bool {
    let state = app.state::<Mutex<Workers>>();
    app.state::<WorkspaceService>()
        .with_session(|s| {
            let Ok(host) = state.lock() else {
                return Ok(false);
            };
            let attached = host.live.get(run_id).is_some_and(|run| {
                visible_leaf(app, &s.model, space, run.tab, run.pane, pty).is_ok()
            });
            Ok(host.still_typing(run_id, space, pty, attached))
        })
        .unwrap_or(false)
}

fn coordinator_still(app: &AppHandle, space: &str, pty: u32) -> bool {
    let state = app.state::<Mutex<Workers>>();
    app.state::<WorkspaceService>()
        .with_session(|s| {
            let Ok(host) = state.lock() else {
                return Ok(false);
            };
            let attached = host
                .coordinators
                .get(space)
                .is_some_and(|c| visible_leaf(app, &s.model, space, c.tab, c.pane, pty).is_ok());
            Ok(host.still_coordinator(space, pty, attached))
        })
        .unwrap_or(false)
}

/// Types the brief on its own thread and publishes every result; never logs
/// the text itself. Returns whether the thread started; on failure the caller
/// keeps the text and drops the typing mark without taking any lock again.
fn type_brief_in_background(
    app: &AppHandle,
    label: &str,
    space: &str,
    pty: u32,
    text: String,
    still: impl Fn(&AppHandle) -> bool + Send + 'static,
    store: impl FnOnce(&AppHandle, TypeBrief) + Send + 'static,
) -> bool {
    type_brief_with_spawn(
        app,
        label,
        space,
        pty,
        text,
        false,
        still,
        store,
        spawn_typing,
        panel_topic::sync,
    )
}

fn spawn_typing(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("tyller-type-brief".into())
        .spawn(work)
        .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn type_brief_with_spawn<R: tauri::Runtime>(
    app: &AppHandle<R>,
    label: &str,
    space: &str,
    pty: u32,
    text: String,
    // It waits at its prompt after a turn, not at its start.
    after_turn: bool,
    still: impl Fn(&AppHandle<R>) -> bool + Send + 'static,
    store: impl FnOnce(&AppHandle<R>, TypeBrief) + Send + 'static,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    sync: impl FnOnce(&AppHandle<R>, Option<&str>) + Send + 'static,
) -> bool {
    let thread_app = app.clone();
    let space = space.to_owned();
    let label = label.to_owned();
    log::info!("workers: typing brief target={label} space={space} pty={pty}");
    let thread_label = label.clone();
    let thread_space = space.clone();
    let sync_space = space.clone();
    let work = Box::new(move || {
        let result = match thread_app.state::<PtyState>().session_handle(pty) {
            Some(session) if after_turn => session.type_message(&text, || still(&thread_app)),
            Some(session) => session.type_brief(&text, || still(&thread_app)),
            None => TypeBrief::Stopped,
        };
        log::info!(
            "workers: typed brief target={thread_label} space={thread_space} pty={pty} result={result:?}"
        );
        store(&thread_app, result);
        sync(&thread_app, Some(&sync_space));
    });
    if spawn(work).is_err() {
        log::warn!("workers: typing thread could not start target={label} space={space} pty={pty}");
        return false;
    }
    true
}

pub(super) fn type_worker_brief(
    app: &AppHandle,
    space: &str,
    run_id: &str,
    pty: u32,
    text: String,
) -> bool {
    let still_space = space.to_owned();
    let still_run = run_id.to_owned();
    let store_space = space.to_owned();
    let store_run = run_id.to_owned();
    type_brief_in_background(
        app,
        run_id,
        space,
        pty,
        text,
        move |app| worker_still(app, &still_space, &still_run, pty),
        move |app, result| {
            let state = app.state::<Mutex<Workers>>();
            if let Ok(mut host) = state.lock() {
                host.worker_typed(&store_space, &store_run, pty, result);
            };
        },
    )
}

/// Types what the parts of an idle worker reported as its next message.
pub(super) fn type_wake(app: &AppHandle, wake: delegation::parts::wake::Typing) {
    let delegation::parts::wake::Typing {
        space,
        run,
        pty,
        text,
    } = wake;
    let (still_run, store_run) = (run.clone(), run.clone());
    let store = move |app: &AppHandle, result| {
        if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
            host.woken(&store_run, pty, result);
        }
    };
    let started = type_brief_with_spawn(
        app,
        &run,
        &space,
        pty,
        text,
        true,
        move |app| {
            let state = app.state::<Mutex<Workers>>();
            let host = state.lock();
            host.is_ok_and(|host| host.still_waking(&still_run, pty))
        },
        store,
        spawn_typing,
        panel_topic::sync,
    );
    if !started {
        if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
            host.woken(&run, pty, TypeBrief::NotReady);
        }
    }
}

pub(super) fn type_coordinator_brief(app: &AppHandle, space: &str, pty: u32, text: String) -> bool {
    let still_space = space.to_owned();
    let store_space = space.to_owned();
    type_brief_in_background(
        app,
        "coordinator",
        space,
        pty,
        text,
        move |app| coordinator_still(app, &still_space, pty),
        move |app, result| {
            let state = app.state::<Mutex<Workers>>();
            if let Ok(mut host) = state.lock() {
                host.coordinator_typed(&store_space, pty, result);
            };
        },
    )
}

impl Workers {
    pub(super) fn still_typing(&self, run_id: &str, space: &str, pty: u32, attached: bool) -> bool {
        attached
            && self
                .live
                .get(run_id)
                .is_some_and(|run| typing_run(run, space, pty))
    }

    pub(super) fn still_coordinator(&self, space: &str, pty: u32, attached: bool) -> bool {
        attached
            && self
                .coordinators
                .get(space)
                .is_some_and(|c| c.live && !c.by_hand && c.pty == pty && c.paste.is_some())
    }

    /// Records a typing result unless the run was taken over or dismissed.
    pub(super) fn worker_typed(&mut self, space: &str, run_id: &str, pty: u32, result: TypeBrief) {
        let Some(run) = self.live.get_mut(run_id) else {
            return;
        };
        if typing_run(run, space, pty) {
            run.type_result(result);
        }
    }

    /// Records a typing result for a coordinator that Tyller started.
    pub(super) fn coordinator_typed(&mut self, space: &str, pty: u32, result: TypeBrief) {
        let Some(c) = self.coordinators.get_mut(space) else {
            return;
        };
        if c.pty == pty && c.live && !c.by_hand && c.paste.is_some() {
            c.type_result(result);
        }
    }

    pub(super) fn dismiss_brief(
        &mut self,
        view: &HostView,
        run_id: &str,
        revision: u64,
    ) -> Result<(), String> {
        let run = self
            .live
            .get_mut(run_id)
            .filter(|r| stoppable(r, &view.scope.space_id, view.activation_epoch, revision))
            .ok_or("stale_context")?;
        // Older pages have a button for it.
        run.hand_over();
        Ok(())
    }

    /// Enter in a tab changes nothing else that would wake the panel.
    pub(super) fn watch_pastes(&mut self, app: &AppHandle) {
        for (id, run) in &mut self.live {
            if run.watched || run.paste.is_none() {
                continue;
            }
            let Some(session) = app.state::<PtyState>().session_handle(run.pty) else {
                continue;
            };
            run.watched = true;
            let (app, id, mut enter) = (app.clone(), id.clone(), session.submitted());
            tauri::async_runtime::spawn(async move {
                while enter.changed().await.is_ok() {
                    let (app, id) = (app.clone(), id.clone());
                    let waits = fs::blocking(move || {
                        panel_topic::sync(&app, None);
                        let host = app.state::<Mutex<Workers>>();
                        let host = host.lock().map_err(|_| "worker registry unavailable")?;
                        Ok(host.live.get(&id).is_some_and(|run| run.paste.is_some()))
                    });
                    if waits.await != Ok(true) {
                        break;
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod wait_tests {
    use super::super::tests::{host_view, live};
    use super::*;

    #[test]
    fn start_wait_is_scoped_and_expires_on_handover() {
        let mut workers = Workers::default();
        workers.live.insert(
            "r".into(),
            Live {
                paste: Some("secret".into()),
                paste_state: Some("typing"),
                ..live("space")
            },
        );
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let row = |host: &Workers, permissions| {
            host.snapshot(&HostView {
                permissions,
                ..host_view(&scope)
            })["runs"][0]
                .clone()
        };
        let assign = Permissions::none().allow(Permission::Assign);
        workers.worker_typed("space", "r", 4, TypeBrief::Question);
        assert!(row(&workers, assign).get("wait").is_none());
        workers.worker_typed("space", "r", 3, TypeBrief::NotReady);
        let seen = row(&workers, assign);
        assert_eq!(seen["wait"]["reason"], "unknown");
        assert_eq!(seen["wait"]["source"], "readiness");
        assert_eq!(seen["wait"]["observedAt"], seen["updatedAt"]);
        assert!(row(&workers, Permissions::none()).get("wait").is_none());
        let run = workers.live.get_mut("r").unwrap();
        run.submitted((run.updated_at + 1, 0));
        assert!(run.paste.is_some());
        assert_eq!(run.paste_state, None);
        assert!(row(&workers, assign).get("wait").is_none());
        workers.worker_typed("space", "r", 3, TypeBrief::Trust);
        assert!(row(&workers, assign).get("wait").is_none());
        workers.live.get_mut("r").unwrap().hand_over();
        workers.worker_typed("space", "r", 3, TypeBrief::Question);
        assert!(row(&workers, assign).get("wait").is_none());
    }
}

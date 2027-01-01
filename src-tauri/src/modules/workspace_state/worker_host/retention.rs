//! The automatic cleanup of old finished tasks: soon after the start, then daily.

use super::*;

/// The terminals of the last run are joined again by then.
const FIRST: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST).await;
        loop {
            let app = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || sweep(&app)).await;
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// One Space at a time, so that a long archive holds up nobody for long. A
/// Space that fails is tried again the next day.
fn sweep(app: &AppHandle) {
    let service = app.state::<WorkspaceService>();
    let state = app.state::<Mutex<Workers>>();
    let spaces = service.with_session(|s| {
        Ok(s.model
            .spaces()
            .iter()
            .map(|space| space.meta.id.clone())
            .collect::<Vec<_>>())
    });
    for space in spaces.unwrap_or_default() {
        let flush = tasks::lock_flush();
        let done = service.with_session(|s| {
            let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
            let removed = clean_space(&mut host, &s.model, &s.path, &space, clock());
            Ok((removed, host.take_task_writes()))
        });
        match done {
            Ok((removed, writes)) => {
                tasks::flush_after_lock(state.inner(), writes);
                match removed {
                    Ok(0) => {}
                    Ok(count) => log::info!("removed {count} old finished tasks of a Space"),
                    Err(error) => log::warn!("could not remove old finished tasks: {error}"),
                }
            }
            Err(error) => log::warn!("could not check for old finished tasks: {error}"),
        }
        drop(flush);
    }
    panel_topic::sync(app, None);
    // Nobody may open these Spaces, and the tabs of finished workers wait there.
    let waiting = state.lock().map(|host| host.tasks.restored_spaces());
    for space in waiting.unwrap_or_default() {
        panel_topic::sync(app, Some(&space));
    }
}

/// Only a local Space with orchestration on is cleaned.
pub(super) fn clean_space(
    host: &mut Workers,
    model: &Workspace,
    workspace: &Path,
    space: &str,
    now: u64,
) -> Result<usize, String> {
    let Some(found) = model.spaces().iter().find(|s| s.meta.id == space) else {
        return Ok(0);
    };
    let meta = &found.meta;
    let on = meta.orchestration.is_some_and(|pref| pref.enabled);
    let root = meta.root.as_deref().unwrap_or_default();
    if !on
        || !meta.env.is_local()
        || model.is_remote_preserved(space)
        || !Path::new(root).is_absolute()
    {
        return Ok(0);
    }
    host.tasks.ensure(
        space,
        super::super::team_store::tasks_path(workspace, space, root)?,
    );
    host.ensure_tasklist(
        space,
        super::super::task_list::tasklist_path(workspace, space, root)?,
    );
    host.clean_up(space, now)
}

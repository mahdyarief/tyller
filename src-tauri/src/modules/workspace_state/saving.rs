//! Saving the workspace, and what the app keeps when it quits.

use super::*;

pub(super) const DEBOUNCE: Duration = Duration::from_secs(3);

pub(super) const FIRST_RETRY: Duration = Duration::from_secs(1);

const MAX_RETRY: Duration = Duration::from_secs(30);

pub(super) fn write_workspace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("missing workspace directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    fs::file::write_atomic(path, bytes).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    {
        // The store's app-data directory may itself have just been created.
        // Sync both entries on every write so failed syncs remain retryable.
        sync_directory(parent).map_err(|e| e.to_string())?;
        if let Some(ancestor) = parent.parent() {
            sync_directory(ancestor).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn sync_directory(path: &Path) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

pub(super) fn space_roots(model: &Workspace) -> Vec<(String, String)> {
    model
        .spaces()
        .iter()
        .map(|space| {
            (
                space.meta.id.clone(),
                space.meta.root.clone().unwrap_or_default(),
            )
        })
        .collect()
}

impl WorkspaceService {
    /// Persisted layout change: schedule a flush and invalidate stale
    /// projections (single bump for this transaction). `no_bump` marks
    /// autosave bookkeeping without a model change.
    pub(super) fn changed(&self, session: &mut Session) {
        if let Some(devices) = self.0.devices.get() {
            devices.sync_spaces(
                session
                    .model
                    .spaces()
                    .iter()
                    .map(|space| space.meta.id.as_str()),
            );
        }
        self.notify_invalidated();
        session.generation += 1;
        session.deadline = Instant::now() + DEBOUNCE;
        if session.scheduled {
            return;
        }
        session.scheduled = true;
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut retry = FIRST_RETRY;
            loop {
                let session_service = service.clone();
                let delay = fs::blocking(move || {
                    session_service.with_session(|session| {
                        if session.saved == session.generation {
                            session.scheduled = false;
                            return Ok(None);
                        }
                        Ok(Some(
                            session.deadline.saturating_duration_since(Instant::now()),
                        ))
                    })
                })
                .await;
                match delay {
                    Ok(None) => return,
                    Ok(Some(delay)) if delay.is_zero() => {
                        let writer = service.clone();
                        match fs::blocking(move || writer.flush()).await {
                            Ok(()) => retry = FIRST_RETRY,
                            Err(e) => {
                                log::error!("Could not save workspace: {e}");
                                tokio::time::sleep(retry).await;
                                retry = (retry * 2).min(MAX_RETRY);
                            }
                        }
                    }
                    Ok(Some(delay)) => tokio::time::sleep(delay).await,
                    Err(e) => {
                        log::error!("Could not check workspace autosave: {e}");
                        tokio::time::sleep(retry).await;
                        retry = (retry * 2).min(MAX_RETRY);
                    }
                }
            }
        });
    }

    pub(crate) fn flush(&self) -> Result<(), String> {
        let mut last_write = self.0.last_write.lock().unwrap();
        let (path, generation, bytes, active_tabs, spaces) = {
            let slot = self.0.session.lock().unwrap();
            let Some(session) = slot.as_ref() else {
                return Ok(());
            };
            if session.saved == session.generation {
                return Ok(());
            }
            (
                session.path.clone(),
                session.generation,
                persistence::save_workspace(&session.model).map_err(|e| e.to_string())?,
                persistence::active_tab_ids(&session.model),
                space_roots(&session.model),
            )
        };
        if last_write.as_ref() != Some(&bytes) {
            write_workspace(&path, &bytes)?;
            *last_write = Some(bytes);
        }
        // Only now is a deleted Space gone for good, so its files may go too.
        let before = self.0.saved_spaces.lock().unwrap().clone();
        for (id, root) in before {
            if !spaces.iter().any(|(kept, _)| *kept == id) {
                coordinator_bot::remove(
                    &path,
                    coordinator_bot::SpaceKey {
                        id: id.clone(),
                        root: root.clone(),
                    },
                )?;
                worker_host::remove_space_files(&path, &id, &root);
            }
        }
        self.with_session(|session| {
            *self.0.saved_spaces.lock().unwrap() = spaces;
            session.saved = generation;
            persistence::record_saved_active_tab_ids(&mut session.model, active_tabs);
            Ok(())
        })
    }
}

static SESSION_ENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Quit seam: true while the app is exiting. Set from `RunEvent::Exit`
/// before flushing; `agent_state` retains resumable leaf identities
/// while this is set.
pub(crate) fn session_ending() -> bool {
    SESSION_ENDING.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn mark_session_ending() {
    SESSION_ENDING.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Call this after a Space was switched on or off, without holding the session.
pub(crate) fn space_switched(app: &AppHandle, space: &str) {
    coordinator_bot::lifecycle::recover(app, Some(space));
}

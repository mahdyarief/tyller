//! Closing sessions: by label, by device, all, or when idle.

use super::*;

impl SessionManager {
    /// Closes a relay; its spaces go back to main and their shells keep
    /// running, so the monitor lists them and any device can bring a space
    /// back. Never called with a `sessions` guard held: it awaits.
    pub async fn retire(&self, label: &str) {
        retire_label(self.host.clone(), &self.label_to_id, label).await;
        self.note_retired(label);
    }

    /// The sync form of [`Self::retire_device`], for the revoke commands and
    /// the listener stop: the same disposition runs on the async runtime, so
    /// a headless revoke parks and then closes rather than rescuing to a
    /// `main` window nobody can see.
    pub fn close_for_device(&self, device_id: &str) {
        let labels = self.take_device_labels(device_id);
        let discard = self.discard_device(device_id);
        let hook = self.on_retired.lock().unwrap().clone();
        let host = self.host.clone();
        let label_map = self.label_to_id.clone();
        tauri::async_runtime::spawn(async move {
            for label in &labels {
                if label_map.lock().unwrap().contains_key(label) {
                    continue;
                }
                if let Some(hook) = &hook {
                    hook(label);
                }
            }
            retire_labels(host, &label_map, labels, discard).await;
        });
    }

    fn take_device_labels(&self, device_id: &str) -> Vec<String> {
        let mut guard = self.sessions.lock().unwrap();
        let mut label_map = self.label_to_id.lock().unwrap();
        let ids: Vec<String> = guard
            .iter()
            .filter(|(_, e)| e.device_id == device_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut labels = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = guard.remove(&id) {
                label_map.remove(&entry.label);
                labels.push(entry.label);
            }
        }
        labels
    }

    /// The awaited form of [`Self::close_for_device`], for the reaper and
    /// tests: the relays are disposed of and closed before it returns.
    pub(crate) async fn retire_device(&self, device_id: &str) {
        let discard = self.discard_device(device_id);
        let labels = self.take_device_labels(device_id);
        for label in &labels {
            if !self.label_to_id.lock().unwrap().contains_key(label) {
                self.note_retired(label);
            }
        }
        retire_labels(self.host.clone(), &self.label_to_id, labels, discard).await;
    }

    /// A revoked device's shells are closed, not kept: only a headless host
    /// does this, since nobody at the machine could close them.
    fn discard_device(&self, device_id: &str) -> Option<String> {
        self.host
            .closes_revoked_shells()
            .then(|| device_id.to_string())
    }

    pub fn close_all(&self) {
        let labels: Vec<String> = {
            let mut guard = self.sessions.lock().unwrap();
            let mut label_map = self.label_to_id.lock().unwrap();
            label_map.clear();
            guard.drain().map(|(_, e)| e.label).collect()
        };
        for label in &labels {
            self.note_retired(label);
        }
        let host = self.host.clone();
        let label_map = self.label_to_id.clone();
        tauri::async_runtime::spawn(async move {
            retire_labels(host, &label_map, labels, None).await;
        });
    }

    /// Removes and returns the expired sessions' labels; the caller retires
    /// them, because a sweep must not await.
    pub fn sweep_expired(&self, now: Instant) -> Vec<String> {
        let labels: Vec<String> = {
            let mut guard = self.sessions.lock().unwrap();
            let mut label_map = self.label_to_id.lock().unwrap();
            let expired: Vec<String> = guard
                .iter()
                .filter(|(_, e)| {
                    let disconnected_expired = e.subscribers == 0
                        && e.last_disconnected
                            .map(|t| now.saturating_duration_since(t) >= DISCONNECT_GRACE)
                            .unwrap_or(false);
                    let idle_expired =
                        now.saturating_duration_since(e.last_activity) >= SESSION_IDLE_TIMEOUT;
                    disconnected_expired || idle_expired
                })
                .map(|(id, _)| id.clone())
                .collect();
            let mut labels = Vec::with_capacity(expired.len());
            for id in expired {
                if let Some(entry) = guard.remove(&id) {
                    label_map.remove(&entry.label);
                    labels.push(entry.label);
                }
            }
            labels
        };
        labels
    }
}

/// Closes one relay label; main shows its spaces from now on. A label a
/// newer session holds by now (the tab reloaded meanwhile) is left alone:
/// its relay and spaces are that session's.
async fn retire_label(host: Arc<dyn RelayHost>, label_map: &LabelMap, label: &str) {
    if label_map.lock().unwrap().contains_key(label) {
        return;
    }
    host.close_relay(label);
    host.release_relay(label);
}

/// Retires every label. With `discard` (a revoked device on a headless host)
/// the shells of all that device's tabs are closed first; otherwise they keep
/// running and main shows their spaces.
async fn retire_labels(
    host: Arc<dyn RelayHost>,
    label_map: &LabelMap,
    labels: Vec<String>,
    discard: Option<String>,
) {
    if let Some(device_id) = &discard {
        host.close_device_shells(device_id);
    }
    for label in labels {
        retire_label(host.clone(), label_map, &label).await;
    }
}

/// Spawns the background reaper that closes idle relay sessions after 60 s,
/// closes sessions for devices whose `app` grant was removed or revoked, and
/// closes all sessions when the listener stops.
pub fn spawn_reaper(
    sessions: Arc<SessionManager>,
    devices: Arc<DeviceStore>,
    mut stop: watch::Receiver<bool>,
) {
    let mut dev_rx = devices.subscribe();
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    for label in sessions.sweep_expired(Instant::now()) {
                        sessions.retire(&label).await;
                    }
                }
                changed = dev_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let device_ids: Vec<String> = {
                        let guard = sessions.sessions.lock().unwrap();
                        guard.values().map(|e| e.device_id.clone()).collect()
                    };
                    for dev_id in device_ids {
                        if !devices.has_app(&dev_id) {
                            sessions.retire_device(&dev_id).await;
                        }
                    }
                }
                _ = stop.changed() => {
                    if *stop.borrow() {
                        break;
                    }
                }
            }
        }
        sessions.close_all();
    });
}

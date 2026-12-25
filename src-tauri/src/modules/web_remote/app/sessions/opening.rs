//! Opening a session, or taking back the one the tab had.

use super::*;

impl SessionManager {
    /// Opens a session for one `/app` tab. `tab` is the id the page kept
    /// from an earlier load (a new one is minted if absent or malformed);
    /// `tab_cap` is how many tabs this device may run over its transport.
    pub async fn create_or_reuse(
        &self,
        device_id: &str,
        tab: Option<&str>,
        requested_id: Option<&str>,
        tab_cap: usize,
    ) -> Result<SessionInfo, SessionError> {
        self.create_or_reuse_scoped(device_id, tab, requested_id, tab_cap, "", 0)
            .await
    }

    /// Scoped variant: a new document epoch rotates the session ID (superseded
    /// IDs are rejected); a grant-epoch change invalidates reuse.
    pub async fn create_or_reuse_scoped(
        &self,
        device_id: &str,
        tab: Option<&str>,
        requested_id: Option<&str>,
        tab_cap: usize,
        document_id: &str,
        grant_epoch: u64,
    ) -> Result<SessionInfo, SessionError> {
        if let Some(req_id) = requested_id {
            let mut guard = self.sessions.lock().unwrap();
            if let Some(entry) = guard.get_mut(req_id) {
                if entry.device_id == device_id
                    && entry.grant_epoch == grant_epoch
                    && entry.document_id == document_id
                {
                    entry.last_activity = Instant::now();
                    return Ok(SessionInfo {
                        id: entry.id.clone(),
                        label: entry.label.clone(),
                        tab: entry.tab.clone(),
                    });
                }
            }
        }

        let tab = match tab {
            Some(t) if valid_tab(t) => t.to_string(),
            _ => random_hex(4),
        };
        let label = relay_tab_label(device_id, &tab);
        let id = random_hex(16);
        // One session per tab label: a new one replaces the old, whose
        // stream is told it was superseded. The new session takes the label
        // and its slot before its relay opens, so a request arriving
        // meanwhile (a double reload) replaces it in turn instead of both
        // holding the label, and a newcomer cannot take a reloading tab's
        // place.
        let evicted = {
            let mut guard = self.sessions.lock().unwrap();
            let mut label_map = self.label_to_id.lock().unwrap();
            let now = Instant::now();
            let old = label_map.remove(&label).and_then(|id| guard.remove(&id));
            let device_tabs = guard.values().filter(|e| e.device_id == device_id).count();
            let full = device_tabs >= tab_cap || guard.len() >= MAX_RELAY_SESSIONS;
            // At a cap, the device's tab that was closed first makes room,
            // only if that one is enough.
            let room_by_evicting = device_tabs <= tab_cap && guard.len() <= MAX_RELAY_SESSIONS;
            let evicted = if full && room_by_evicting {
                guard
                    .values()
                    .filter(|e| e.device_id == device_id && e.evictable(now))
                    .min_by_key(|e| e.last_disconnected)
                    .map(|e| e.id.clone())
                    .and_then(|id| guard.remove(&id))
                    .map(|entry| {
                        label_map.remove(&entry.label);
                        entry.label
                    })
            } else {
                None
            };
            if full && evicted.is_none() {
                if let Some(entry) = old {
                    label_map.insert(label.clone(), entry.id.clone());
                    guard.insert(entry.id.clone(), entry);
                }
                return Err(if device_tabs >= tab_cap {
                    SessionError::TooManyTabs(tab_cap)
                } else {
                    SessionError::TooManySessions
                });
            }
            let (tx, _) = broadcast::channel(BROADCAST_CAP);
            guard.insert(
                id.clone(),
                SessionEntry {
                    id: id.clone(),
                    device_id: device_id.to_string(),
                    label: label.clone(),
                    tab: tab.clone(),
                    tx,
                    history: VecDeque::new(),
                    history_bytes: 0,
                    next_seq: 1,
                    subscribers: 0,
                    ever_subscribed: false,
                    ready: false,
                    last_disconnected: Some(now),
                    last_activity: now,
                    document_id: document_id.to_string(),
                    grant_epoch,
                },
            );
            label_map.insert(label.clone(), id.clone());
            // Marked before the locks go, so a replaced request still
            // opening its relay sees it was superseded.
            if let Some(entry) = &old {
                self.mark_superseded(&entry.id);
            }
            evicted
        };
        // The tab's new page views the same spaces under the same label:
        // nothing is handed over, nothing moves to main.
        if let Some(evicted) = evicted {
            self.retire(&evicted).await;
        }

        let opened = self.host.open_relay(&label).await;
        let still_held = match self.sessions.lock().unwrap().get_mut(&id) {
            Some(entry) => {
                entry.ready = true;
                true
            }
            None => false,
        };
        let info = SessionInfo {
            id: id.clone(),
            label: label.clone(),
            tab,
        };
        match opened {
            Ok(()) if still_held => Ok(info),
            // A newer page with this tab id took over while the relay
            // opened; this page's stream says so.
            Ok(()) if self.was_superseded(&id) => Ok(info),
            // The device was revoked while the relay opened: the relay is
            // closed again unless a newer session holds the label.
            Ok(()) => {
                self.retire(&label).await;
                Err(SessionError::NotFound)
            }
            Err(err) => {
                self.forget(&id);
                self.retire(&label).await;
                Err(SessionError::HostFailed(err))
            }
        }
    }
}

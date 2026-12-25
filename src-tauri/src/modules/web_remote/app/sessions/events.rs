//! The callback events of a session, and their replay.

use super::*;

impl SessionManager {
    pub fn push_callback(&self, label: &str, id: u32, payload: serde_json::Value) -> bool {
        let session_id = {
            let map = self.label_to_id.lock().unwrap();
            match map.get(label) {
                Some(s) => s.clone(),
                None => return false,
            }
        };
        let mut guard = self.sessions.lock().unwrap();
        let Some(entry) = guard.get_mut(&session_id).filter(|e| e.ready) else {
            return false;
        };
        let seq = entry.next_seq;
        entry.next_seq += 1;
        let event = CallbackEvent { seq, id, payload };
        let approx_bytes = serde_json::to_string(&event.payload)
            .map(|s| s.len())
            .unwrap_or(64);
        entry.history.push_back(event.clone());
        entry.history_bytes += approx_bytes;
        while entry.history.len() > REPLAY_MAX_EVENTS || entry.history_bytes > REPLAY_MAX_BYTES {
            if let Some(evicted) = entry.history.pop_front() {
                let evicted_bytes = serde_json::to_string(&evicted.payload)
                    .map(|s| s.len())
                    .unwrap_or(64);
                entry.history_bytes = entry.history_bytes.saturating_sub(evicted_bytes);
            } else {
                break;
            }
        }
        let _ = entry.tx.send(event);
        true
    }

    pub fn subscribe(
        &self,
        session_id: &str,
        device_id: &str,
        last_event_id: Option<u64>,
    ) -> Result<ReplayResult, SessionError> {
        let mut guard = self.sessions.lock().unwrap();
        let entry = guard
            .get_mut(session_id)
            .filter(|e| e.device_id == device_id)
            .ok_or(SessionError::NotFound)?;
        entry.subscribers += 1;
        entry.ever_subscribed = true;
        entry.last_disconnected = None;
        entry.last_activity = Instant::now();
        let rx = entry.tx.subscribe();

        if let Some(last_id) = last_event_id {
            let earliest_seq = entry
                .history
                .front()
                .map(|e| e.seq)
                .unwrap_or(entry.next_seq);
            if last_id + 1 < earliest_seq {
                return Ok(ReplayResult::Reset { rx });
            }
            let events: Vec<CallbackEvent> = entry
                .history
                .iter()
                .filter(|e| e.seq > last_id)
                .cloned()
                .collect();
            Ok(ReplayResult::Events { events, rx })
        } else {
            Ok(ReplayResult::Events {
                events: Vec::new(),
                rx,
            })
        }
    }

    pub fn unsubscribe(&self, session_id: &str) {
        let mut guard = self.sessions.lock().unwrap();
        if let Some(entry) = guard.get_mut(session_id) {
            entry.subscribers = entry.subscribers.saturating_sub(1);
            if entry.subscribers == 0 {
                entry.last_disconnected = Some(Instant::now());
            }
        }
    }
}

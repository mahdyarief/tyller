//! One writer and one grid per live PTY. A read, focus or resize never claims it.
use super::{PtyState, Session};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const IDLE: Duration = Duration::from_secs(10);

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Client {
    Desktop(String),
    Browser(String, String),
}

#[derive(Default)]
pub(crate) struct Control {
    owner: Option<(Client, Instant)>,
    revision: u64,
}

impl Control {
    pub fn status(&self, client: &Client) -> &'static str {
        match &self.owner {
            None => "free",
            Some((owner, _)) if owner == client => "mine",
            _ => "other",
        }
    }

    pub fn challenge(&self, client: &Client, now: Instant) -> Option<String> {
        let (owner, last) = self.owner.as_ref()?;
        (owner != client && now.duration_since(*last) < IDLE).then(|| self.revision.to_string())
    }

    /// Confirm only the controller that caused this particular prompt.
    pub fn input(
        &mut self,
        client: Client,
        confirm: Option<&str>,
        now: Instant,
    ) -> Result<bool, String> {
        let changed = self.status(&client) != "mine";
        if changed {
            if let Some(required) = self.challenge(&client, now) {
                if confirm != Some(required.as_str()) {
                    return Err(format!("control-required:{required}"));
                }
            }
            self.revision += 1;
        }
        self.owner = Some((client, now));
        Ok(changed)
    }
}

pub(crate) type SharedControl = Arc<Mutex<Control>>;
pub(super) type Registry = std::sync::Mutex<
    std::collections::HashMap<(u32, u64), (std::sync::Weak<Session>, SharedControl)>,
>;

impl PtyState {
    // Sessions can be attached through several paths. Never let an id recycled
    // by the host inherit control, even when an old stream is still draining.
    pub(crate) fn control(&self, id: u32, session: &Arc<Session>) -> SharedControl {
        let mut controls = self.controls.lock().unwrap();
        let key = (id, session.generation);
        if let Some((previous, control)) = controls.get(&key) {
            if previous.as_ptr() == Arc::as_ptr(session) {
                return control.clone();
            }
        }
        controls.retain(|_, (s, _)| s.strong_count() != 0);
        let control = SharedControl::default();
        controls.insert(key, (Arc::downgrade(session), control.clone()));
        control
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_device_pages_share_one_grid_but_never_an_input_grant() {
        let mut state = Control::default();
        let a = Client::Browser("device".into(), "one".into());
        let b = Client::Browser("device".into(), "two".into());
        let desktop = Client::Desktop("main".into());
        let now = Instant::now();
        assert_eq!(state.status(&a), "free");
        assert_eq!(state.input(a.clone(), None, now), Ok(true));
        assert_eq!(state.status(&b), "other");
        assert_eq!(
            state.input(b.clone(), None, now),
            Err("control-required:1".into())
        );
        assert_eq!(state.status(&a.clone()), "mine"); // reconnect
        assert_eq!(state.input(b.clone(), Some("1"), now), Ok(true));
        assert_eq!(state.status(&a), "other");
        assert!(state.input(desktop.clone(), Some("1"), now).is_err());
        assert_eq!(state.input(b, None, now + IDLE / 2), Ok(false));
        assert!(state.input(a.clone(), None, now + IDLE).is_err());
        assert_eq!(state.input(desktop.clone(), None, now + IDLE * 2), Ok(true));
        assert_eq!(state.status(&desktop), "mine");
        assert_eq!(state.input(a, Some("3"), now + IDLE * 2), Ok(true));
    }
}

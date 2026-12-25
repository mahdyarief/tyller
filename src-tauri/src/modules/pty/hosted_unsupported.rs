//! Unsupported-host twin (React `hosted_unsupported.rs`): on platforms
//! without a local host daemon, new local panes use in-process sessions
//! only. Those never promised cross-process survival, so hosted ids are
//! refused and reconcile marks such targets disconnected.

#[cfg(test)]
use super::hosted_ids;
use super::view::{Replay, TransportCounters, Upstream};

/// Hosted transport on an unsupported platform: listing is always empty
/// and attach is refused by callers (reconcile sees `disconnected`).
#[derive(Default)]
pub struct UnsupportedHosted {
    pub counters: std::sync::Mutex<TransportCounters>,
}

impl UnsupportedHosted {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Upstream for UnsupportedHosted {
    #[cfg(test)]
    fn list(&self, _host: &str) -> Vec<u64> {
        Vec::new()
    }
    fn attach(&self, _id: u32, _after_seq: u64) -> Replay {
        self.counters.lock().unwrap().attach += 1;
        Replay {
            #[cfg(test)]
            events: vec![],
            truncated: true,
            exit_code: None,
        }
    }
    #[cfg(test)]
    fn write(&self, _id: u32, _bytes: &[u8]) {}
    fn detach_upstream(&self, _id: u32) {}
    #[cfg(test)]
    fn stop(&self, _id: u32) {}
    #[cfg(test)]
    fn live_events(&self, _id: u32) -> Vec<super::view::LiveEvent> {
        Vec::new()
    }
}

/// Windows fallback decision: in-process sessions only, no host survival.
#[cfg(test)]
pub fn windows_uses_in_process() -> bool {
    cfg!(windows)
}

/// Any hosted app id on an unsupported host is unattachable.
#[cfg(test)]
pub fn hosted_attachable(_id: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_host_lists_nothing_and_attaches_nothing() {
        let t = UnsupportedHosted::new();
        assert!(t.list("any").is_empty());
        assert!(!hosted_attachable(hosted_ids::app_id(3).unwrap()));
        let _ = windows_uses_in_process();
    }
}

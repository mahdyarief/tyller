use super::*;
use crate::modules::pty::agent_detect::AgentLink;
use std::sync::Arc;

pub(crate) struct FakeHost {
    pub(crate) live: Mutex<Option<PaneTarget>>,
    pub(crate) events: Mutex<Vec<AgentEvent>>,
    pub(crate) signals: Mutex<Vec<String>>,
}

impl FakeHost {
    pub(crate) fn new(pane_open: bool) -> Arc<Self> {
        Arc::new(Self {
            live: Mutex::new(pane_open.then(|| PaneTarget {
                pty_id: 9,
                owner: Arc::from("main"),
                link: AgentLink::new(),
            })),
            events: Mutex::new(Vec::new()),
            signals: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn kinds(&self) -> Vec<HookKind> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.facts.kind)
            .collect()
    }
}

impl AgentHost for FakeHost {
    fn pane(&self, pane_id: u32, expected_pty: Option<u32>) -> Option<PaneTarget> {
        (pane_id == 3)
            .then(|| self.live.lock().unwrap().clone())
            .flatten()
            .filter(|target| expected_pty.is_none_or(|id| id == target.pty_id))
    }

    fn emit_event(&self, _: &str, event: &AgentEvent, _: &AgentLink, _: Option<u64>) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn emit_signal(&self, signal: AgentSignal) {
        self.signals.lock().unwrap().push(format!(
            "{}:{}",
            signal.kind,
            signal.agent.unwrap_or_default()
        ));
    }
}

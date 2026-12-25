//! What a shell's tab shows, kept next to the session.
//!
//! The window used to be the only place that knew a tab's title, cwd and agent
//! state, because the Ghostty engine saw those sequences first. The monitor now
//! reads them from the process, so the reader thread records the terminal's own
//! OSC 0/2 (title) and OSC 7 (cwd) here, and the agent transitions update the
//! agent fields.

use std::sync::Mutex;

use crate::agent_detect::Transition;

/// The agent a shell runs, and where it is: `working`, `attention`,
/// `finished` or `idle`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentView {
    pub kind: Option<String>,
    pub state: Option<String>,
}

#[derive(Default)]
pub struct TerminalFacts {
    title: Mutex<Option<String>>,
    cwd: Mutex<Option<String>>,
    agent: Mutex<AgentView>,
}

impl TerminalFacts {
    pub fn title(&self) -> Option<String> {
        self.title.lock().unwrap().clone()
    }

    pub fn cwd(&self) -> Option<String> {
        self.cwd.lock().unwrap().clone()
    }

    pub fn agent(&self) -> AgentView {
        self.agent.lock().unwrap().clone()
    }

    /// OSC 0 and OSC 2 both set the window title.
    pub fn set_title(&self, title: String) -> bool {
        let title = title.trim();
        if title.is_empty() {
            return false;
        }
        let mut current = self.title.lock().unwrap();
        if current.as_deref() == Some(title) {
            return false;
        }
        *current = Some(title.to_string());
        true
    }

    /// OSC 7 reports `file://<host>/<path>`; only the path matters here.
    pub fn set_cwd(&self, cwd: String) -> bool {
        let mut current = self.cwd.lock().unwrap();
        if current.as_deref() == Some(cwd.as_str()) {
            return false;
        }
        *current = Some(cwd);
        true
    }

    /// The agent transitions the reader already emits to the window; the same
    /// ones feed the tab the monitor lists.
    pub fn apply_transition(&self, transition: &Transition) -> bool {
        let mut agent = self.agent.lock().unwrap();
        let before = agent.clone();
        match transition {
            Transition::Started { agent: kind } => {
                agent.kind = Some(kind.clone());
                agent.state = Some("idle".into());
            }
            Transition::Working => agent.state = Some("working".into()),
            Transition::Attention => agent.state = Some("attention".into()),
            Transition::Finished => agent.state = Some("finished".into()),
            Transition::Exited => {
                agent.kind = None;
                agent.state = None;
            }
        }
        *agent != before
    }
}

/// The path in an OSC 7 body (`file://host/path`), accepting a bare path too.
pub fn osc7_path(body: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    let path = match text.strip_prefix("file://") {
        Some(rest) => {
            let slash = rest.find('/')?;
            &rest[slash..]
        }
        None => text,
    };
    // Percent-escapes are rare (a cwd with a space), and a decoded path the
    // shell itself reported is what the frontend shows.
    Some(percent_decode(path))
}

fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_only_changes_once() {
        let facts = TerminalFacts::default();
        assert!(facts.set_title("vim".into()));
        assert!(!facts.set_title("  vim  ".into()));
        assert!(facts.set_title("zsh".into()));
        assert_eq!(facts.title().as_deref(), Some("zsh"));
        assert!(!facts.set_title("   ".into()));
    }

    #[test]
    fn osc7_keeps_the_local_path() {
        assert_eq!(
            osc7_path(b"file://host/tmp/projects/tyller-ai").as_deref(),
            Some("/tmp/projects/tyller-ai")
        );
        assert_eq!(
            osc7_path(b"file:///tmp/with%20space").as_deref(),
            Some("/tmp/with space")
        );
        assert_eq!(osc7_path(b"/tmp/bare").as_deref(), Some("/tmp/bare"));
        assert_eq!(osc7_path(b"file://host"), None);
        assert_eq!(osc7_path(b""), None);
    }

    #[test]
    fn agent_transitions_fill_and_clear_the_view() {
        let facts = TerminalFacts::default();
        assert!(facts.apply_transition(&Transition::Started {
            agent: "claude".into()
        }));
        assert_eq!(facts.agent().kind.as_deref(), Some("claude"));
        // `Started` leaves the agent idle, so the first `Working` is a change.
        assert!(facts.apply_transition(&Transition::Working));
        assert_eq!(facts.agent().state.as_deref(), Some("working"));
        assert!(facts.apply_transition(&Transition::Attention));
        assert_eq!(facts.agent().state.as_deref(), Some("attention"));
        assert!(facts.apply_transition(&Transition::Exited));
        assert_eq!(facts.agent(), AgentView::default());
    }
}

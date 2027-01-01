//! Looks after workers that split their task whenever something changed: wakes
//! them for their parts, and asks the owner when nobody goes on.

use super::*;
use delegation::parts::wake::{Look, Seen};

pub(super) struct Found {
    look: Look,
    stuck: Vec<next_move::Stuck>,
    again: Option<u64>,
    /// A worker that waited for a place has one.
    held: bool,
    /// The worker of a task is being replaced.
    #[cfg_attr(not(unix), allow(dead_code))]
    switches: bool,
}

/// `closing`: when a tab of a finished worker may close.
pub(super) fn look(app: &AppHandle, host: &mut Workers, closing: Option<u64>, now: u64) -> Found {
    let ptys = app.state::<PtyState>();
    let contacts = app
        .try_state::<crate::modules::control::ControlState>()
        .map(|state| state.contacts())
        .unwrap_or_default();
    let output = |pane, pty| {
        let target = ptys.pane_target(pane, Some(pty));
        target.and_then(|t| t.link.last_output()).unwrap_or(0)
    };
    let contact = |pty| contacts.get(&pty).copied().unwrap_or(0);
    for run in host.live.values_mut().filter(|r| r.talk.news.waits()) {
        run.look(&ptys);
    }
    let on = host.panels.keys().cloned().collect();
    let seen = |run: &Live| Seen {
        output: output(run.pane, run.pty),
        contact: contact(run.pty),
    };
    let mut look = host.wake_leaders(&on, seen, now);
    let last = |pane, pty| output(pane, pty).max(contact(pty));
    let (stuck, later) = host.stuck_parents(&ptys, last, now);
    let next = [
        look.again.take(),
        later,
        closing,
        host.tasks.switches.due(now),
    ]
    .into_iter()
    .flatten()
    .min();
    // One timer: an earlier or equal one looks again by itself.
    let planned = host.leaders_at.filter(|at| *at > now);
    let again = next.filter(|at| planned.is_none_or(|planned| *at < planned));
    host.leaders_at = again.or(planned);
    Found {
        look,
        stuck,
        again,
        held: host.has_held(),
        switches: !host.tasks.switches.waiting().is_empty(),
    }
}

impl Found {
    /// Outside the locks: typing and the question take them again.
    pub(super) fn act(self, app: &AppHandle) {
        for typing in self.look.typing {
            type_wake(app, typing);
        }
        if let Some(at) = self.again {
            expire_at(app.clone(), at);
        }
        if self.held {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || start_held(&app));
        }
        #[cfg(unix)]
        if self.switches {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || drive_switches(&app));
        }
        if !self.stuck.is_empty() {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || next_move::ask_stuck(&app, self.stuck));
        }
    }
}

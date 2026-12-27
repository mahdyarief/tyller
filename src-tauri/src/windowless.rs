//! A relay is a hidden webview. Only a paired /app callback stream keeps
//! a desktop launch alive after the last desktop window is destroyed.

use tauri::{AppHandle, Manager};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::modules::web_remote::{app::sessions::DISCONNECT_GRACE, WebRemoteState};

#[derive(Clone, Copy, Default)]
pub(crate) struct Pages {
    pub(crate) count: usize,
    deadline: Option<Instant>,
}

impl Pages {
    pub(crate) fn connect(&mut self) {
        self.count += 1;
        self.deadline = None;
    }

    pub(crate) fn disconnect(&mut self) {
        self.count -= 1;
        if self.count == 0 {
            self.deadline = Some(Instant::now() + DISCONNECT_GRACE);
        }
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    Keep,
    Exit,
    WaitUntil(Instant),
}

fn decide(headless: bool, windows: usize, pages: Pages, closing: bool, now: Instant) -> Action {
    if headless || windows > 0 || pages.count > 0 {
        return Action::Keep;
    }
    match pages.deadline {
        Some(deadline) if !closing && deadline > now => Action::WaitUntil(deadline),
        _ => Action::Exit,
    }
}

fn desktop_windows(app: &AppHandle) -> usize {
    app.webview_windows()
        .keys()
        .filter(|label| !label.starts_with("remote-"))
        .count()
}

pub(crate) struct Lifetime {
    headless: bool,
    waiting: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl Lifetime {
    pub(crate) fn new(headless: bool) -> Self {
        Self {
            headless,
            waiting: None,
        }
    }

    // Reconcile durable events as the last UI goes away without extending
    // desktop lifetime or requiring a subscribed browser.
    pub(crate) fn reconcile_if_windowless(&self, app: &AppHandle) {
        if self.headless || self.waiting.is_some() && desktop_windows(app) == 0 {
            crate::modules::workspace_state::coordinator_bot::recheck();
        }
    }

    pub(crate) fn prevent_implicit_exit(&self) -> bool {
        self.headless || self.waiting.is_some()
    }

    pub(crate) fn focused(&mut self, label: &str) {
        if !label.starts_with("remote-") {
            if let Some(task) = self.waiting.take() {
                task.abort();
            }
        }
    }

    pub(crate) fn destroyed(&mut self, app: &AppHandle, label: &str) {
        if self.headless || label.starts_with("remote-") || desktop_windows(app) > 0 {
            return;
        }
        self.focused(label);
        let pages = app.state::<WebRemoteState>().pages.subscribe();
        // A disconnect before the desktop closed earns no grace period.
        if decide(self.headless, 0, *pages.borrow(), true, Instant::now()) == Action::Exit {
            // With no relays, Tauri itself sends ExitRequested.
            if !app.webview_windows().is_empty() {
                app.exit(0);
            }
            return;
        }
        self.waiting = Some(tauri::async_runtime::spawn(wait_for_exit(
            app.clone(),
            pages,
        )));
    }
}

async fn wait_for_exit(app: AppHandle, mut pages: watch::Receiver<Pages>) {
    loop {
        let current = *pages.borrow_and_update();
        match decide(false, desktop_windows(&app), current, false, Instant::now()) {
            Action::Keep if current.count == 0 => return,
            Action::Keep => {
                if pages.changed().await.is_err() {
                    return;
                }
            }
            Action::WaitUntil(deadline) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => {}
                    _ = pages.changed() => {}
                }
            }
            Action::Exit => {
                if matches!(pages.has_changed(), Ok(false)) {
                    app.exit(0);
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_close_with_no_live_page_exits_immediately() {
        let now = Instant::now();
        assert_eq!(decide(false, 1, Pages::default(), true, now), Action::Keep);
        assert_eq!(decide(false, 0, Pages::default(), true, now), Action::Exit);
    }

    #[test]
    fn headless_never_starts_a_timer() {
        let mut pages = Pages::default();
        assert_eq!(decide(true, 0, pages, false, Instant::now()), Action::Keep);
        pages.connect();
        pages.disconnect();
        assert_eq!(decide(true, 0, pages, false, Instant::now()), Action::Keep);
        assert!(Lifetime::new(true).prevent_implicit_exit());
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_last_disconnect_starts_grace_and_reconnect_resets_it() {
        let mut pages = Pages::default();
        pages.connect();
        pages.connect();
        let start = Instant::now();
        assert_eq!(decide(false, 0, pages, false, start), Action::Keep);
        pages.disconnect();
        assert_eq!(decide(false, 0, pages, false, start), Action::Keep);
        pages.disconnect();
        let first = start + DISCONNECT_GRACE;
        assert_eq!(decide(false, 0, pages, true, start), Action::Exit);
        assert_eq!(
            decide(false, 0, pages, false, start),
            Action::WaitUntil(first)
        );
        assert_eq!(decide(false, 0, pages, false, first), Action::Exit);
        assert_eq!(decide(false, 1, pages, false, first), Action::Keep);
        tokio::time::advance(DISCONNECT_GRACE / 2).await;
        pages.connect();
        assert_eq!(decide(false, 0, pages, false, first), Action::Keep);
        pages.disconnect();
        let next = Instant::now() + DISCONNECT_GRACE;
        assert_eq!(
            decide(false, 0, pages, false, first),
            Action::WaitUntil(next)
        );
        assert_eq!(decide(false, 0, pages, false, next), Action::Exit);
    }
}

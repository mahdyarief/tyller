//! Follows the tasks and the Coordinator chat of every Space for the bell. It
//! reads a Space only when the topic of its panel or chat changed.

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tyller_state::agents::policy::work::{WorkClock, WorkPart, WorkRead};
use tyller_state::agents::policy::{NotificationGroup, NotificationKind};

use super::super::workspace_state::worker_host::notices;
use super::*;

/// Changes this close together are read once.
const BURST: Duration = Duration::from_millis(300);

/// A Space to read again, and which part of it.
pub(crate) type Ask = (String, bool);

#[derive(Default)]
pub(crate) struct WorkFeed(OnceLock<UnboundedSender<Ask>>);

impl WorkFeed {
    /// `None` when something listens already.
    pub(crate) fn listen(&self) -> Option<UnboundedReceiver<Ask>> {
        let (asks, asked) = unbounded_channel();
        self.0.set(asks).ok().map(|()| asked)
    }

    /// A topic got a new value. Every topic comes by here.
    pub(crate) fn touched(&self, topic: &str) {
        let Some(asks) = self.0.get() else { return };
        if let Some(space) = topic.strip_prefix("workers:") {
            let _ = asks.send((space.to_owned(), false));
        } else if let Some(space) = topic.strip_prefix("chat:") {
            let _ = asks.send((space.to_owned(), true));
        }
    }
}

pub(crate) fn start(app: &AppHandle) {
    let Some(mut asked) = app.state::<StateStream>().work_feed().listen() else {
        return;
    };
    let app = app.clone();
    let since = now_ms();
    tauri::async_runtime::spawn(async move {
        while let Some(first) = asked.recv().await {
            tokio::time::sleep(BURST).await;
            let mut asks = BTreeSet::from([first]);
            while let Ok(ask) = asked.try_recv() {
                asks.insert(ask);
            }
            for (space, chat) in asks {
                follow(&app, &space, chat, since).await;
            }
        }
    });
}

pub(super) fn read_spaces(app: &AppHandle, spaces: Vec<String>) {
    if let Some(asks) = app.state::<StateStream>().work_feed().0.get() {
        for space in spaces {
            let _ = asks.send((space.clone(), true));
            let _ = asks.send((space, false));
        }
    }
}

pub(super) fn read_all(app: &AppHandle) {
    let app = app.clone();
    // The caller may hold a lock of the workspace.
    tauri::async_runtime::spawn_blocking(move || read_spaces(&app, notices::spaces(&app)));
}

async fn follow(app: &AppHandle, space: &str, chat: bool, since: u64) {
    if chat {
        // While a turn runs its topic changes all the time and says so.
        let running = app
            .state::<StateStream>()
            .topic_value(&format!("chat:{space}"))
            .is_some_and(|value| value["activity"].is_string());
        if running {
            return;
        }
    }
    let read = notices::read(app, space, chat).await;
    let app = app.clone();
    let space = space.to_owned();
    let _ = tauri::async_runtime::spawn_blocking(move || apply(&app, &space, read, since)).await;
}

fn apply(app: &AppHandle, space: &str, reads: notices::Reads, since: u64) {
    let settings = agent_notification::settings(app);
    let service = app.state::<AgentService>();
    let mut registry = lock_bell(app, &service);
    if !registry.bell_loaded {
        return;
    }
    let clock = WorkClock {
        now: now_ms(),
        since,
    };
    let (changed, news) = match reads {
        notices::Reads::Busy => return,
        notices::Reads::Gone => (
            registry.notifications.as_mut().unwrap().forget_work(space),
            Vec::new(),
        ),
        notices::Reads::Found(reads) => take(&mut registry, reads, settings.enabled, &clock),
    };
    let effect = registry.announce(&news, settings);
    if changed {
        registry.bell_changed(app, None);
    }
    drop(registry);
    if changed {
        save_bell(app);
    }
    if let Some((label, effect)) = effect {
        agent_notification::deliver(app, &label, effect);
    }
}

pub(super) fn take(
    registry: &mut Registry,
    reads: Vec<WorkRead>,
    enabled: bool,
    clock: &WorkClock,
) -> (bool, Vec<WorkNotice>) {
    let mut result = (false, Vec::new());
    for read in reads {
        let looking = registry.looks_at(&read.space, read.part);
        let bell = registry.notifications.get_or_insert_with(Default::default);
        let (changed, news) = bell.read_work(read, looking, enabled, clock);
        result.0 |= changed;
        result.1.extend(news);
    }
    result
}

/// Opening the chat or the tasks settles what finished there.
pub(super) fn saw(bell: &mut NotificationState, view: &WorkFocus) -> bool {
    let chat = view.chat && bell.saw_work(&view.space_id, WorkPart::Chat);
    let tasks = view.tasks && bell.saw_work(&view.space_id, WorkPart::Tasks);
    chat || tasks
}

impl Registry {
    fn desktop(&self) -> impl Iterator<Item = (&String, &AgentFocus)> {
        self.windows
            .iter()
            .filter(|(label, _)| !label.starts_with("remote-"))
            .filter_map(|(label, owner)| Some((label, owner.focus.as_ref()?)))
    }

    /// Only a desktop window: a device leaves out what it shows itself.
    fn looks_at(&self, space: &str, part: WorkPart) -> bool {
        self.desktop().any(|(_, focus)| {
            focus.window_focused
                && focus.work.as_ref().is_some_and(|view| {
                    view.space_id == space
                        && match part {
                            WorkPart::Chat => view.chat,
                            WorkPart::Tasks => view.tasks,
                        }
                })
        })
    }

    /// One alert for one read, in the window the person uses. Without a window
    /// only the bell of the devices has it. A result never interrupts: it waits
    /// in the bell and on its task.
    pub(super) fn announce(
        &self,
        news: &[WorkNotice],
        settings: NotificationSettings,
    ) -> Option<(String, NotificationEffect)> {
        let needs = || {
            news.iter()
                .filter(|row| row.group == NotificationGroup::Needs)
        };
        let first = needs()
            .find(|row| row.kind == NotificationKind::Attention)
            .or(needs().next())?;
        let focused = self.desktop().find(|(_, focus)| focus.window_focused);
        let (label, _) = focused.or_else(|| self.desktop().next())?;
        let focus = NotificationFocus {
            focused: focused.is_some(),
            visible: false,
        };
        let mut effect = first.effect(focus, settings);
        let more = needs().count() - 1;
        if more > 0 {
            let body = effect.notification.body.get_or_insert_default();
            body.push_str(&format!(" · and {more} more"));
        }
        Some((label.clone(), effect))
    }
}

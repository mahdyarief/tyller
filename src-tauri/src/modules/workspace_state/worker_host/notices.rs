//! What the bell tells about a Space: its tasks as the board shows them and the
//! latest result or approval from each conversation. Only reads.

use super::super::coordinator_bot::{
    self, ChatAction, ChatItem, ChatRecord, ChatReply, ChatRequest, TurnState,
};
use super::super::task_list::{SetBy, Status, Task as ListTask};
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use tyller_state::agents::policy::work::{
    WorkItem, WorkNotice, WorkPart, WorkPlan, WorkPlanPart, WorkQuestion, WorkRead,
};
use tyller_state::agents::policy::{NotificationGroup, NotificationKind as Kind};

const TITLE_CHARS: usize = 80;

pub(crate) enum Reads {
    Found(Vec<WorkRead>),
    /// The Space is gone.
    Gone,
    /// It could not be read now; the rows stay.
    Busy,
}

struct Place {
    id: String,
    name: String,
    window: String,
    epoch: u64,
}

pub(crate) fn spaces(app: &AppHandle) -> Vec<String> {
    app.state::<WorkspaceService>()
        .with_session(|s| {
            Ok(s.model
                .spaces()
                .iter()
                .map(|space| space.meta.id.clone())
                .collect())
        })
        .unwrap_or_default()
}

/// The tasks of a Space, and with `chat` also its Coordinator replies.
pub(crate) async fn read(app: &AppHandle, space: &str, chat: bool) -> Reads {
    let (reader, id) = (app.clone(), space.to_owned());
    let found = fs::blocking(move || read_tasks(&reader, &id)).await;
    let (place, tasks) = match found {
        Ok(Some(found)) => found,
        Ok(None) => return Reads::Gone,
        Err(_) => return Reads::Busy,
    };
    let (mut tasks, bot) = tasks.unwrap_or_else(|| (empty(&place, WorkPart::Tasks), Vec::new()));
    let mut reads = Vec::new();
    if chat || !bot.is_empty() {
        match read_chat(app, &place).await {
            Some((turn, off, paused)) => {
                // Its reports wait for the person when the bot does not follow.
                let reviews = |item: &WorkItem| {
                    let task = item.notice.task.unwrap_or_default();
                    !bot.contains(&task) || off || paused.contains(&task)
                };
                tasks.items.retain(reviews);
                reads.push(turn);
            }
            None => tasks
                .items
                .retain(|item| !item.notice.task.is_some_and(|task| bot.contains(&task))),
        }
    }
    reads.push(tasks);
    Reads::Found(reads)
}

fn empty(place: &Place, part: WorkPart) -> WorkRead {
    WorkRead {
        space: place.id.clone(),
        part,
        items: Vec::new(),
        panes: BTreeMap::new(),
    }
}

type Tasks = (WorkRead, Vec<u32>);

/// `None` when the Space is gone; without tasks when it has no workers.
fn read_tasks(app: &AppHandle, id: &str) -> Result<Option<(Place, Option<Tasks>)>, String> {
    let state = app.state::<Mutex<Workers>>();
    let found = app.state::<WorkspaceService>().with_session(|s| {
        let Some(space) = s.model.spaces().iter().find(|space| space.meta.id == id) else {
            return Ok(None);
        };
        let pref = space.meta.orchestration.unwrap_or_default();
        let place = Place {
            id: id.to_owned(),
            name: space.meta.name.clone(),
            window: space.meta.window().to_owned(),
            epoch: u64::from(pref.activation_epoch),
        };
        let Ok((_, root)) = super::super::usage::local_root(&s.model, id) else {
            return Ok(Some((place, None)));
        };
        if !pref.enabled {
            return Ok(Some((place, None)));
        }
        let scope = SpaceScope::new(s.stamp.boot_id.as_str(), id, "host").map_err(failure)?;
        let view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: place.epoch,
            permissions: Permissions::none(),
            now_ms: clock(),
        };
        let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
        let runs = super::super::team_store::tasks_path(&s.path, id, &root)?;
        host.tasks.ensure(id, runs);
        let list = super::super::task_list::tasklist_path(&s.path, id, &root)?;
        host.ensure_tasklist(id, list);
        let tasks = host.notices(&view, &place)?;
        Ok(Some((place, Some(tasks))))
    });
    tasks::flush_tasks(state.inner());
    found
}

fn row(place: &Place, task: Option<u32>, title: String, at: u64) -> WorkNotice {
    WorkNotice {
        chat_id: None,
        id: WorkNotice::key(&place.id, task),
        space_id: place.id.clone(),
        space_name: place.name.clone(),
        activation_epoch: place.epoch,
        task,
        revision: 0,
        title,
        note: String::new(),
        label: String::new(),
        kind: Kind::Finished,
        group: NotificationGroup::New,
        agent: None,
        provider: None,
        restored_question_revision: None,
        question: None,
        leaf_id: None,
        at,
        read: false,
    }
}

impl Workers {
    /// The tasks with a state worth a row, and those whose report a bot checks
    /// unless it does not follow its workers.
    fn notices(&self, view: &HostView, place: &Place) -> Result<Tasks, String> {
        let space = place.id.as_str();
        let board = self.board(view, true)?;
        let rows = board["tasks"].as_array().map_or(&[][..], Vec::as_slice);
        let mut read = empty(place, WorkPart::Tasks);
        let mut bot = Vec::new();
        let told = coordinator_bot::told(space, place.epoch);
        for (shown, task) in rows.iter().zip(self.tasklists.tasks(space)) {
            let mut notice = row(place, Some(task.id), task.title.clone(), task.updated_at);
            notice.revision = task.revision;
            notice.note = task.note.clone();
            notice.agent = shown["agent"]["name"].as_str().map(str::to_owned);
            notice.provider = shown["agent"]["provider"].as_str().map(str::to_owned);
            let run = task.current_run().and_then(|id| self.live.get(id));
            if let Some(run) = run.filter(|run| {
                run.space == space
                    && !run.hidden
                    && !run.manual
                    && !run.taken_over
                    && !run.hands.in_use()
            }) {
                let mut pane = notice.clone();
                if !task.status.is_closed() {
                    pane.group = NotificationGroup::Needs;
                }
                read.panes.insert(run.pane, pane);
            }
            // The board asks for one session; a stop request is for its owner.
            let reason = tasks::reasons(
                task,
                space,
                &self.live,
                None,
                self.coordinators.get(space),
                self.chat_board(space, place.epoch),
                clock(),
            );
            let attention = reason
                .first()
                .map(|reason| reason.as_str())
                .or(shown["attention"].as_str());
            let told = told
                .iter()
                .find(|t| (t.task, t.revision) == (task.id, task.revision));
            if let Some(told) = told.filter(|_| !task.status.is_closed()) {
                read.items.push(reminded(task, attention, notice, told));
                continue;
            }
            if attention == Some("review") && shown["agent"]["coordinator"] == true {
                let Some(run) = run else { continue };
                if !matches!(run.coordinator, Some(Owner::Bot(..))) {
                    continue;
                }
                bot.push(task.id);
            }
            if let Some(item) = task_item(task, attention, notice) {
                read.items.push(item);
            }
        }
        Ok((read, bot))
    }
}

/// The time a promise was made for has come. An open question keeps its own words.
fn reminded(
    task: &ListTask,
    attention: Option<&str>,
    notice: WorkNotice,
    told: &coordinator_bot::Told,
) -> WorkItem {
    let mut item = task_item(task, attention, notice.clone()).unwrap_or(WorkItem {
        sign: String::new(),
        weak: false,
        notice,
    });
    if !matches!(attention, Some("approval" | "question" | "stop")) {
        item.notice.set(Kind::Attention, "Reminder");
        item.notice.note = told.reason.clone();
    }
    item.sign = format!("{}:reminder:{}", item.sign, told.at);
    item.weak = false;
    item
}

/// The name of a state as Board and Tasks show it (`ATTENTION_LABEL` in the web code).
/// Saved bells compare the older words, so a new name must not repeat an alert.
fn shown_label<'a>(sign: &'a str, attention: Option<&str>) -> &'a str {
    match sign {
        "Needs your approval" => "Waiting for approval",
        "Needs your answer" if attention == Some("question") => "Question",
        "Needs your answer" => "Needs you",
        "Asks to stop a worker" => "Stop requested",
        "Needs its brief" => "Waiting for input",
        "Worker is quiet" => "Quiet",
        sign => sign.strip_suffix(" · Review options").unwrap_or(sign),
    }
}

fn task_item(task: &ListTask, attention: Option<&str>, mut notice: WorkNotice) -> Option<WorkItem> {
    let question = task.decision.as_ref().filter(|_| task.pending());
    match (task.status, attention) {
        // The person did it, or it is a step of another task.
        (Status::Done | Status::Canceled, _)
            if task.set_by == SetBy::Person || task.parent_task.is_some() =>
        {
            return None
        }
        (Status::Done, _) => notice.set(Kind::Finished, "Done"),
        (Status::Canceled, _) => notice.set(Kind::Ended, "Canceled"),
        (_, None) => return None,
        (_, Some(reason)) => {
            let (kind, label) = match reason {
                "approval" => (Kind::Attention, "Needs your approval"),
                "question" => (Kind::Attention, "Needs your answer"),
                "stop" => (Kind::Attention, "Asks to stop a worker"),
                "brief" => (Kind::Attention, "Needs its brief"),
                "review" => (Kind::Attention, "Ready for review"),
                "failed" => (Kind::Error, "Failed"),
                "stopped" => (Kind::Attention, "Stopped"),
                "exited" => (Kind::Attention, "Worker ended"),
                "quiet" => (Kind::Attention, "Worker is quiet"),
                _ if question.is_some() => (Kind::Attention, "Needs your answer"),
                _ => (Kind::Attention, "Needs you"),
            };
            notice.set(kind, label);
            // These say what happened. A failure waits for someone to continue it.
            match reason {
                "failed" => notice.group = NotificationGroup::Needs,
                "review" | "stopped" | "exited" | "quiet" => notice.group = NotificationGroup::New,
                _ => {}
            }
        }
    }
    // Keep a single navigation target. Older bell editors can only send whole answers.
    if let Some(group) = question.filter(|d| !d.questions.is_empty()) {
        let left = group.remaining();
        let noun = if left == 1 { "question" } else { "questions" };
        notice.set(
            Kind::Attention,
            &format!("{left} {noun} left · Review options"),
        );
    }
    notice.question = question.map(|asked| WorkQuestion {
        remaining: (!asked.questions.is_empty()).then(|| asked.remaining() as u8),
        created_at: Some(task.created_at),
        approval: task
            .flow
            .as_ref()
            .filter(|flow| flow.asks_approval(asked))
            .and_then(|flow| flow.plan.as_ref())
            .map(|plan| WorkPlan {
                goal: plan.goal.clone(),
                verify: plan.verify.clone(),
                done_means: task.done_means.clone(),
                parts: plan
                    .parts
                    .iter()
                    .map(|part| WorkPlanPart {
                        work: part.work.clone(),
                        worker: part.worker.clone(),
                        files: part.files.clone(),
                    })
                    .collect(),
            }),
        revision: asked.revision,
        question: asked.question.clone(),
        choices: asked.choices.clone(),
        recommended: asked.recommended.clone(),
        confirm: asked.confirm,
        next: asked.next,
    });
    let asked = question.map_or(0, |asked| asked.revision);
    let run = task.current_run().map_or("", String::as_str);
    let sign = format!("{}:{asked}:{run}", notice.label);
    notice.label = shown_label(&notice.label, attention).to_owned();
    Some(WorkItem {
        sign,
        weak: attention == Some("quiet"),
        notice,
    })
}

/// Each chat’s latest result, whether the bot leaves reports alone, and the tasks it gave up.
async fn read_chat(app: &AppHandle, place: &Place) -> Option<(WorkRead, bool, BTreeSet<u32>)> {
    let request = ChatRequest {
        chat_id: Some("latest".into()),
        space_id: place.id.clone(),
        activation_epoch: place.epoch,
        action: ChatAction::Snapshot {},
    };
    let caller = Caller::Desktop(place.window.clone());
    let reply = coordinator_bot::dispatch(app.clone(), caller, request).await;
    let Ok(ChatReply::Snapshot { snapshot, wake, .. }) = reply else {
        return None;
    };
    let follow = wake.and_then(|wake| wake.follow);
    let off = follow.as_ref().is_none_or(|follow| !follow.enabled);
    let paused = follow
        .into_iter()
        .flat_map(|follow| follow.pending)
        .filter(|review| review.paused)
        .map(|review| review.task)
        .collect();
    let mut read = empty(place, WorkPart::Chat);
    for (chat, records) in snapshot.chats?.notices {
        read.items.extend(chat_item(place, &chat, &records));
    }
    Some((read, off, paused))
}

fn chat_item(place: &Place, chat: &str, records: &[ChatRecord]) -> Option<WorkItem> {
    let (last, state) = records.iter().rev().find_map(|record| match &record.item {
        ChatItem::Turn { state, .. } => Some((record, *state)),
        _ => None,
    })?;
    let (kind, label) = match state {
        TurnState::Completed => (Kind::Finished, "Replied"),
        TurnState::Failed | TurnState::Uncertain => (Kind::Error, "Reply failed"),
        TurnState::AwaitingApproval => (Kind::Attention, "Needs your approval"),
        TurnState::Accepted | TurnState::Queued | TurnState::Running | TurnState::Cancelled => {
            return None
        }
    };
    let turn = last.turn.as_deref()?;
    // A turn that Tyller started has a text for the agent, not for the person.
    let asked = records.iter().find_map(|record| match &record.item {
        ChatItem::User { text, .. }
            if record.turn.as_deref() == Some(turn)
                && !record.request.as_deref().is_some_and(|id| {
                    ["wake/", "review/", "answer/"]
                        .iter()
                        .any(|own| id.starts_with(own))
                }) =>
        {
            first_words(coordinator_bot::own_words(text))
        }
        _ => None,
    });
    let title = asked.unwrap_or_else(|| "Coordinator update".into());
    let mut notice = row(place, None, title, last.timestamp_ms);
    let origin = coordinator_bot::journal::chats::origin(turn);
    if origin != coordinator_bot::journal::chats::BASE {
        notice.id = format!("chat:{}:{origin}", place.id);
    }
    notice.chat_id = Some(chat.into());
    notice.revision = last.seq;
    notice.set(kind, label);
    notice.agent = Some("Coordinator".into());
    notice.provider = Some(last.engine.id().into());
    Some(WorkItem {
        sign: format!("{turn}:{label}"),
        weak: false,
        notice,
    })
}

fn first_words(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut words: String = line.chars().take(TITLE_CHARS).collect();
    if words.len() < line.len() {
        words.push('…');
    }
    Some(words)
}

#[cfg(test)]
mod tests;

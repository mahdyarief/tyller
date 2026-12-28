use super::super::task_list::Task as ListTask;
use super::*;
use engine::{Start, Stream};
use journal::{Durability, Journal};
use selection::Job;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

mod app_host;
mod delta;
mod drive;
#[cfg(all(test, target_os = "linux"))]
mod integration;
pub(super) mod knowledge;
mod restart;
mod selection;
mod submit;
mod teardown;
#[cfg(target_os = "linux")]
pub(crate) use teardown::on_terminate;
#[cfg(test)]
mod tests;
#[path = "wake/mod.rs"]
pub(in super::super) mod wake;
pub(in super::super) use teardown::remove;
pub(super) use wake::recover;

const BLOCKED: &str = "chat_unavailable";
const STALE: &str = "stale_context";
type Slot = Arc<Mutex<Option<Writer>>>;
static SPACES: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);

trait Host: Send + Sync {
    fn answer(
        &self,
        _c: &Context,
        _id: u32,
        _revision: u64,
        _text: &str,
        _close: bool,
        _prepare: &mut dyn FnMut(&ListTask) -> Result<(), String>,
    ) -> Result<(), String> {
        Err(STALE.into())
    }
    fn available(&self, engine: ChatEngine) -> bool;
    fn catalog(&self) -> Vec<ChatEngine>;
    fn bridge_available(&self) -> bool {
        true
    }
    fn ready(&self, c: &Context, engine: ChatEngine) -> bool {
        self.available(engine)
            && (self.bridge_available() || self.policy(c, engine).is_ok_and(|p| !p.mcp))
    }
    fn cli_only(&self, _engine: ChatEngine) -> bool {
        false
    }
    fn policy(&self, c: &Context, engine: ChatEngine) -> Result<context::Policy, String>;
    fn work(&self, c: &Context) -> Result<context::Work, String>;
    fn notes(&self, c: &Context) -> Result<String, String>;
    fn current(&self, c: &Context, action: &ChatAction) -> bool;
    fn begin(&self, _job: &Job) -> Result<(), String> {
        Ok(())
    }
    fn start(&self, job: &Job) -> Result<Box<dyn Stream>, String>;
    fn revoke(&self, key: &TurnKey) -> Result<(), String>;
    fn notify(&self, space: &SpaceKey, change: &ChatChanged);
}

struct Active {
    key: TurnKey,
    stopped: bool,
}
struct Writer {
    windows: delta::Windows,
    memory: knowledge::State,
    wake: wake::State,
    selection: selection::Selection,
    workspace: PathBuf,
    space: SpaceKey,
    journal: Box<dyn Journal>,
    change: ChatChanged,
    queue: VecDeque<Job>,
    active: Option<Active>,
    scheduled: bool,
    host: Option<std::sync::Weak<dyn Host>>,
    blocked: bool,
    draining: bool,
}

impl Writer {
    fn open(c: &Context, mut journal: Box<dyn Journal>) -> Result<Self, String> {
        let recovery = journal.recover()?;
        let snapshot = journal.snapshot(c.activation)?;
        if recovery.generation != snapshot.change.generation {
            return Err(STALE.into());
        }
        let mut writer = Self {
            windows: delta::Windows::default(),
            memory: knowledge::State::load(c)?,
            wake: wake::State::load(c)?,
            selection: selection::Selection::recover(&*journal, &snapshot)?,
            workspace: c.workspace.clone(),
            space: c.space.clone(),
            journal,
            change: snapshot.change,
            queue: VecDeque::new(),
            active: None,
            scheduled: false,
            host: None,
            blocked: recovery.read_only,
            draining: false,
        };
        if !writer.blocked {
            writer.index_answers(&recovery.queued)?;
        }
        if !writer.blocked && !recovery.queued.is_empty() {
            for turn in recovery.queued {
                if recovery.uncertain.binary_search(&turn).is_ok() {
                    writer.blocked = true;
                    break;
                }
                if writer.restoring_answer(&turn)
                    || writer
                        .journal
                        .saved(&turn)?
                        .is_some_and(|s| s.origin.is_some())
                {
                    continue;
                }
                writer.state(&turn, TurnState::Cancelled, Some("not_delivered".into()))?;
            }
            writer.refresh()?;
        }
        Ok(writer)
    }

    fn append(
        &mut self,
        turn: Option<&str>,
        item: ChatItem,
        durability: Durability,
    ) -> Result<(), String> {
        let record = ChatRecord {
            version: 1,
            seq: 0,
            timestamp_ms: 0,
            revision: 0,
            turn: turn.map(String::from),
            request: None,
            source: if matches!(
                item,
                ChatItem::MemoryUpdated {
                    author: Some(MemoryAuthor::You),
                    ..
                }
            ) {
                "you"
            } else {
                "bot"
            }
            .into(),
            engine: self.selection.engine,
            model: self.selection.model.clone(),
            item,
        };
        match self.journal.append(record, durability) {
            Ok(_) => Ok(()),
            Err(_) => {
                self.blocked = true;
                Err(BLOCKED.into())
            }
        }
    }

    fn state(
        &mut self,
        turn: &str,
        state: TurnState,
        reason: Option<String>,
    ) -> Result<(), String> {
        self.wake_transition(turn, state, reason.as_deref())?;
        self.append(
            Some(turn),
            ChatItem::Turn { state, reason },
            Durability::Sync,
        )?;
        self.forget_answer(turn)
    }

    fn refresh(&mut self) -> Result<ChatChanged, String> {
        let mut change = self.journal.metadata(self.change.activation_epoch)?.1;
        if self.active.is_some() {
            change.activity = self.change.activity.take();
            change.activity_at = self.change.activity_at;
        }
        self.change = change;
        Ok(self.change.clone())
    }

    fn stop(&mut self, host: &dyn Host) -> Result<(), String> {
        if let Some(active) = &mut self.active {
            if !active.stopped {
                active.stopped = true;
                if host.revoke(&active.key).is_err() {
                    self.blocked = true;
                    return Err(BLOCKED.into());
                }
            }
        }
        Ok(())
    }

    fn invalidate(&mut self, host: &dyn Host) -> Result<(), String> {
        self.stop(host)?;
        while let Some(job) = self.queue.pop_front() {
            self.state(&job.key.turn, TurnState::Cancelled, None)?;
        }
        Ok(())
    }

    fn apply(
        &mut self,
        host: &dyn Host,
        c: Context,
        action: ChatAction,
    ) -> Result<(ChatReply, bool), String> {
        if self.draining || !host.current(&c, &action) {
            return Err(STALE.into());
        }
        if self.change.activation_epoch != c.activation {
            self.invalidate(host)?;
            self.selection.clear();
            self.selection.pending = None;
            self.wake = wake::State::load(&c)?;
            self.change.activation_epoch = c.activation;
        }
        let generation = match action {
            ChatAction::Snapshot {} | ChatAction::Updates { .. } => {
                let mut reply = self.snapshot_reply(host, &c)?;
                let since = match &action {
                    ChatAction::Updates { cursor } => Some(cursor.as_str()),
                    _ => None,
                };
                self.windows.encode(&mut reply, since);
                return Ok((reply, false));
            }
            ChatAction::Policy {
                generation,
                ref edit,
            } if generation == self.change.generation && !self.blocked => {
                let reply = policy::edit(&c, generation, edit)?;
                let changed = self.review_decided(edit)?;
                return Ok((reply, changed));
            }
            ChatAction::Policy { .. } => return Err(STALE.into()),
            ChatAction::Archive {} => {
                if !matches!(c.caller, Caller::Desktop(_)) {
                    return Err(STALE.into());
                }
                let parent = self.workspace.parent().ok_or(BLOCKED)?;
                let path = journal::archive(&self.workspace, &self.space, parent)?;
                return Ok((
                    ChatReply::Archived {
                        path: path.to_string_lossy().into_owned(),
                    },
                    false,
                ));
            }
            ChatAction::Search { query, before } => {
                return Ok((self.journal.search(&query, before)?, false))
            }
            ChatAction::Page { before } => {
                return Ok((
                    ChatReply::Page {
                        page: self.journal.page(Some(before))?,
                    },
                    false,
                ))
            }
            ChatAction::ReadImage { ref turn, ref id } => {
                let image = self
                    .journal
                    .images(turn, std::slice::from_ref(id))?
                    .pop()
                    .ok_or(BLOCKED)?;
                if !host.current(&c, &action) {
                    return Err(STALE.into());
                }
                return Ok((
                    ChatReply::Image {
                        mime: image.mime.into(),
                        data: image.data,
                    },
                    false,
                ));
            }
            ChatAction::AnswerTask { .. } => self.change.generation,
            ChatAction::AddImage { generation, .. }
            | ChatAction::MemoryRead { generation, .. }
            | ChatAction::MemorySave { generation, .. }
            | ChatAction::MemoryUndo { generation, .. }
            | ChatAction::SendMessage { generation, .. }
            | ChatAction::ConfigureFollow { generation, .. }
            | ChatAction::ContinueWorker { generation, .. }
            | ChatAction::ConfigureWake { generation, .. }
            | ChatAction::AssignWake { generation, .. }
            | ChatAction::ConfirmEngine { generation, .. }
            | ChatAction::SetChoice { generation, .. }
            | ChatAction::ListModels { generation, .. }
            | ChatAction::SelectEngine { generation, .. }
            | ChatAction::ContinueReply { generation, .. }
            | ChatAction::Stop { generation, .. } => generation,
        };
        if let ChatAction::SendMessage {
            ref images,
            ref text,
            ref request,
            ..
        } = action
        {
            if !images.is_empty() {
                let msg = journal::Message {
                    text,
                    images,
                    caller: Some(&c),
                };
                if let Some(turn) = self.journal.accepted_turn(request, generation, msg)? {
                    return Ok((
                        ChatReply::Accepted {
                            request: request.clone(),
                            turn,
                        },
                        false,
                    ));
                }
            }
        }
        if generation != self.change.generation {
            return Err(STALE.into());
        }
        if let ChatAction::Stop { turn, .. } = &action {
            if self
                .active
                .as_ref()
                .is_some_and(|a| a.key.turn == *turn && a.key.activation == c.activation)
            {
                self.mark_stopping(turn)?;
                self.stop(host)?;
                return Ok((
                    ChatReply::Changed {
                        change: self.change.clone(),
                    },
                    false,
                ));
            }
        }
        if matches!(action, ChatAction::MemoryRead { .. }) {
            return Ok((self.document(&c, action)?, false));
        }
        if self.blocked {
            return Err(BLOCKED.into());
        }
        if let ChatAction::AddImage { ref data, .. } = action {
            let id = self.journal.stage(&c, data)?;
            if !host.current(&c, &action) {
                return Err(STALE.into());
            }
            return Ok((ChatReply::ImageAdded { id }, false));
        }
        match action {
            ChatAction::MemorySave { .. } | ChatAction::MemoryUndo { .. } => {
                return Ok((self.document(&c, action)?, true));
            }
            ChatAction::AnswerTask {
                task,
                revision,
                text,
                close,
            } => return self.answer_task(host, c, task, revision, text, close),
            ChatAction::SendMessage { .. } => return self.submit(host, c, action),
            ChatAction::ContinueReply { turn, .. } => {
                self.continue_reply(host, Some((c, &turn)))?;
            }
            ChatAction::Stop { turn, .. } => {
                let index = self
                    .queue
                    .iter()
                    .position(|j| j.key.turn == turn)
                    .ok_or(STALE)?;
                self.state(&turn, TurnState::Cancelled, None)?;
                self.queue.remove(index);
            }
            ChatAction::ContinueWorker { task, seq, .. } => {
                return self.continue_worker(host, c, task, seq)
            }
            ChatAction::ConfigureFollow { enabled, .. } => return self.configure_follow(enabled),
            ChatAction::ListModels { engine, .. } => return self.models(host, &c, engine),
            ChatAction::SetChoice {
                choice_revision,
                effort,
                engine,
                model,
                revision,
                ..
            } => {
                if (effort.is_some() && choice_revision.is_none())
                    || choice_revision.is_some_and(|v| v != self.selection.revision)
                {
                    return Err(STALE.into());
                }
                return self.choose(host, &c, engine, model, effort, revision);
            }
            ChatAction::SelectEngine { engine, .. } => {
                let model = self.selection.remembered.get(&engine).cloned().flatten();
                return Ok((self.preview(host, &c, engine, model)?, false));
            }
            ChatAction::ConfirmEngine {
                engine,
                review,
                sharing,
                ..
            } => self.confirm(host, &c, engine, &review, sharing)?,
            ChatAction::ConfigureWake { .. } | ChatAction::AssignWake { .. } => {
                self.configure(host, &c, action)?
            }
            _ => unreachable!(),
        }
        Ok((
            ChatReply::Changed {
                change: self.refresh()?,
            },
            true,
        ))
    }
}

pub(super) fn execute(
    app: &AppHandle,
    context: Context,
    action: ChatAction,
) -> Result<ChatReply, String> {
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .entry(context.space.id.clone())
        .or_default()
        .clone();
    dispatch_slot(slot, Arc::new(app.clone()), context, action)
}

fn dispatch_slot(
    slot: Slot,
    host: Arc<dyn Host>,
    c: Context,
    action: ChatAction,
) -> Result<ChatReply, String> {
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    if !host.current(&c, &action) {
        return Err(STALE.into());
    }
    if let Some(writer) = guard.as_mut() {
        if writer.workspace != c.workspace || writer.space != c.space {
            writer.invalidate(&*host)?;
            if writer.scheduled {
                return Err("turn_busy".into());
            }
            *guard = None;
        }
    }
    if guard.is_none() {
        let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space)?)?;
        w.restore_jobs(&*host)?;
        *guard = Some(w);
    }
    let writer = guard.as_ref().ok_or(BLOCKED)?;
    // Never hold the writer across a picker probe. Stop and stream updates must
    // still run. Admission below rechecks principal, generation and selection.
    if let Some(engine) = writer.probe_for(&action) {
        let revision = writer.selection.revision;
        drop(guard);
        if host.catalog().contains(&engine) && host.available(engine) {
            let _ =
                registry::models::list(engine, matches!(action, ChatAction::SendMessage { .. }));
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if let ChatAction::ListModels {
                model: Some(id), ..
            }
            | ChatAction::SetChoice {
                model: Some(id),
                effort: Some(_),
                ..
            } = &action
            {
                registry::models::probe_effort(&c, engine, id)?;
            }
        }
        guard = slot.lock().map_err(|_| BLOCKED)?;
        let current = guard.as_ref().ok_or(STALE)?;
        if current.space != c.space
            || current.workspace != c.workspace
            || current.selection.revision != revision
        {
            return Err(STALE.into());
        }
    }
    let writer = guard.as_mut().ok_or(STALE)?;
    let (reply, changed) = writer.apply(&*host, c, action)?;
    let change = writer.change.clone();
    let space = writer.space.clone();
    wake::finish(slot.clone(), guard, host, space, change, changed);
    Ok(reply)
}

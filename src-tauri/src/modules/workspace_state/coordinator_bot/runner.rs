use super::super::task_list::{Ended, Task as ListTask};
use super::super::worker_host::Prepare;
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
pub(super) mod chat_state;
mod chats;
mod delta;
pub(super) mod drive;
mod first_run;
#[cfg(unix)]
pub(super) mod history;
mod host;
mod parallel;
use host::Host;
#[cfg(all(test, target_os = "linux"))]
mod integration;
pub(super) mod knowledge;
mod next_step;
mod restart;
mod selection;
mod submit;
mod teardown;
mod tracking;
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

struct Active {
    key: TurnKey,
    stopped: bool,
}
struct Writer {
    parallel: Option<Box<parallel::Session>>,
    address: Option<String>,
    context_chat: String,
    context_floor: u64,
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
    scheduled: usize,
    host: Option<std::sync::Weak<dyn Host>>,
    blocked: bool,
    draining: bool,
    #[cfg(target_os = "linux")]
    reviews: Vec<String>,
}

mod records;
impl Writer {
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
            self.selection.discard_review();
            self.selection.pending = None;
            self.wake = wake::State::load(&c)?;
            self.change.activation_epoch = c.activation;
        }
        let generation = match action {
            ChatAction::LocateMessage { seq, ref turn } => return self.locate(seq, Some(turn)),
            ChatAction::LocateTurn { seq } => return self.locate(seq, None),
            ChatAction::CreateChat { .. }
            | ChatAction::HandoffChat { .. }
            | ChatAction::MakeHome { .. } => return self.edit_chats(&action),
            ChatAction::Snapshot {} | ChatAction::Updates { .. } => {
                let mut reply = self.snapshot_reply(host, &c)?;
                let since = match &action {
                    ChatAction::Updates { cursor } => Some(cursor.as_str()),
                    _ => None,
                };
                self.project(&mut reply, host, &c)?;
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
            ChatAction::Archive {} => return self.archive(&c),
            ChatAction::Search { query, before } => {
                return Ok((
                    self.journal.search_in(&query, before, self.address())?,
                    false,
                ))
            }
            ChatAction::Page { before } => {
                return Ok((
                    ChatReply::Page {
                        page: self.journal.page_in(Some(before), self.address())?,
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
            ChatAction::Look(_)
            | ChatAction::TaskActivity { .. }
            | ChatAction::WaitTask(_)
            | ChatAction::CancelWait(_)
            | ChatAction::Remind(_)
            | ChatAction::ReadPull(_) => self.change.generation,
            ChatAction::AnswerTask(ref ask) => ask
                .part
                .as_ref()
                .and_then(|p| p.generation)
                .unwrap_or(self.change.generation),
            ChatAction::AddImage { generation, .. }
            | ChatAction::MemoryRead { generation, .. }
            | ChatAction::MemorySave { generation, .. }
            | ChatAction::MemoryUndo { generation, .. }
            | ChatAction::SendMessage { generation, .. }
            | ChatAction::ConfigureFollow { generation, .. }
            | ChatAction::ConfigureTidy(Tidying { generation, .. })
            | ChatAction::ContinueWorker { generation, .. }
            | ChatAction::ConfigureWake { generation, .. }
            | ChatAction::AssignWake { generation, .. }
            | ChatAction::ConfirmEngine { generation, .. }
            | ChatAction::SetChoice { generation, .. }
            | ChatAction::ListModels { generation, .. }
            | ChatAction::SelectEngine { generation, .. }
            | ChatAction::EndReply { generation, .. }
            | ChatAction::ContinueReply { generation, .. }
            | ChatAction::InstructTask(Instruction { generation, .. })
            | ChatAction::CommentTask(TaskComment { generation, .. })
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
            if self.focus(turn)
                && self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.key.activation == c.activation)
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
            ChatAction::WaitTask(_) | ChatAction::CancelWait(_) => {
                let changed = self.edit_wait(
                    host,
                    &c,
                    action,
                    wake::wait_time(),
                    Default::default(),
                    |state, w| state.save(w),
                )?;
                return self.wait_reply(changed);
            }
            ChatAction::AnswerTask(ask) => return self.answer_task(host, c, ask),
            ChatAction::CommentTask(ask) => return self.comment_task(host, c, ask),
            ChatAction::SendMessage { ref text, .. } if selection::is_clear(text) => {
                if !self
                    .owner_interruptions(&*self.journal.routes()?, self.address())?
                    .is_empty()
                {
                    return Err("continue_required".into());
                }
                return self.new_conversation(&c);
            }
            ChatAction::SendMessage { .. } => return self.submit(host, c, action),
            ChatAction::EndReply { ref turn, seq, .. } => {
                if !host.wait_access(&c, self.selection.engine, &action) {
                    return Err(STALE.into());
                }
                self.end_reply(turn, seq)?;
            }
            ChatAction::ContinueReply { turn, .. } => {
                self.continue_reply(host, Some((c, &turn)))?;
            }
            ChatAction::Stop { turn, .. } => {
                let index = self
                    .queue
                    .iter()
                    .position(|j| j.key.turn == turn)
                    .ok_or(STALE)?;
                // A waiting Continue has no new journal turn to cancel.
                if !self.queue[index].continuing {
                    self.state(&turn, TurnState::Cancelled, None)?;
                }
                self.queue.remove(index);
            }
            ChatAction::ContinueWorker { .. }
            | ChatAction::InstructTask(_)
            | ChatAction::ConfigureFollow { .. } => return self.follow_action(host, c, action),
            ChatAction::ConfigureTidy(ask) => return self.configure_tidy(ask.enabled),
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
    chat_id: Option<String>,
) -> Result<ChatReply, String> {
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .entry(context.space.id.clone())
        .or_default()
        .clone();
    dispatch_in(slot, Arc::new(app.clone()), context, action, chat_id)
}

#[cfg(test)]
fn dispatch_slot(
    slot: Slot,
    host: Arc<dyn Host>,
    c: Context,
    action: ChatAction,
) -> Result<ChatReply, String> {
    dispatch_in(slot, host, c, action, None)
}

fn dispatch_in(
    slot: Slot,
    host: Arc<dyn Host>,
    c: Context,
    action: ChatAction,
    chat_id: Option<String>,
) -> Result<ChatReply, String> {
    if matches!(action, ChatAction::SendMessage { .. }) && host.current(&c, &action) {
        host.warm_models(&c);
    }
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    if !host.current(&c, &action) {
        return Err(STALE.into());
    }
    if let Some(writer) = guard.as_mut() {
        if writer.workspace != c.workspace || writer.space != c.space {
            writer.invalidate(&*host)?;
            if writer.scheduled > 0 {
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
        if host.catalog().contains(&engine) && host.installed(&c, engine) {
            let _ = registry::models::list(
                &c,
                engine,
                matches!(action, ChatAction::SendMessage { .. }),
            );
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
    // Reject new interactive messages before admission. Existing requests must
    // still go through the normal route, payload and receipt checks.
    if let ChatAction::SendMessage { request, text, .. } = &action {
        let chat = chat_id.as_deref().unwrap_or(journal::chats::BASE);
        if !selection::is_clear(text)
            && writer.selection.needs_review(&c, chat)?
            && writer.journal.request_turn(request)?.is_none()
        {
            return Err("context_review_required".into());
        }
    }
    let applied = writer.route(chat_id, &*host, c, action);
    writer.settle_comments(&*host);
    let (reply, changed) = applied?;
    let change = writer.change.clone();
    let space = writer.space.clone();
    wake::finish(slot.clone(), guard, host, space, change, changed);
    Ok(reply)
}

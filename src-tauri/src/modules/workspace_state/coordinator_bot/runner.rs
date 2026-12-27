use super::*;
use engine::{Start, Stream};
use journal::{Durability, Journal};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

mod drive;
#[cfg(all(test, target_os = "linux"))]
mod integration;
pub(super) mod knowledge;
mod selection;
mod teardown;
#[path = "wake/mod.rs"]
pub(in super::super) mod wake;
pub(in super::super) use teardown::remove;
pub(super) use wake::recover;

#[cfg(test)]
mod tests;

const BLOCKED: &str = "chat_unavailable";
const STALE: &str = "stale_context";
type Slot = Arc<Mutex<Option<Writer>>>;
static SPACES: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);

trait Host: Send + Sync {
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

impl Host for AppHandle {
    #[cfg(unix)]
    fn bridge_available(&self) -> bool {
        crate::modules::control::bot::executable(self).is_some()
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn cli_only(&self, engine: ChatEngine) -> bool {
        launch::cli_only(engine)
    }
    fn catalog(&self) -> Vec<ChatEngine> {
        context::catalog(self)
    }
    fn policy(&self, c: &Context, engine: ChatEngine) -> Result<context::Policy, String> {
        context::policy(self, c, engine)
    }
    fn work(&self, c: &Context) -> Result<context::Work, String> {
        context::work(self, c)
    }
    fn notes(&self, c: &Context) -> Result<String, String> {
        context::notes(c)
    }
    fn available(&self, engine: ChatEngine) -> bool {
        engine.entry().is_some_and(|e| e.stream && (e.available)())
    }
    fn current(&self, c: &Context, action: &ChatAction) -> bool {
        !super::super::session_ending()
            && self
                .state::<WorkspaceService>()
                .with_session(|session| {
                    let (meta, root) = local_root(&session.model, &c.space.id)?;
                    let pref = meta.orchestration.unwrap_or_default();
                    Ok(session.path == c.workspace
                        && root == c.space.root
                        && space_allows(meta.orchestration, action)
                        && u64::from(pref.activation_epoch) == c.activation
                        && match &c.caller {
                            Caller::Desktop(label) => meta.window() == label,
                            Caller::Browser(scope) => {
                                scope.space_ids.contains(&meta.id)
                                    && self
                                        .state::<WebRemoteState>()
                                        .devices()
                                        .orchestration_grant(
                                            &scope.device_id,
                                            scope.grant_epoch,
                                            &meta.id,
                                        )
                                        .is_some_and(|g| permitted(&g, action))
                            }
                        })
                })
                .unwrap_or(false)
    }
    fn begin(&self, job: &Job) -> Result<(), String> {
        lifecycle::begin(self, &job.key, &job.context.caller, job.automatic)
    }
    fn start(&self, job: &Job) -> Result<Box<dyn Stream>, String> {
        let entry = job.engine.entry().ok_or(STALE)?;
        if selection::policy(self, &job.context, job.engine, job.policy.model.clone())?
            != job.policy
            || !job.authorized(self)
        {
            return Err(STALE.into());
        }
        let bridge = registry::bridge(
            self,
            &job.key,
            entry,
            job.policy.mcp,
            job.automatic,
            job.include_memory
                && self.bridge_available()
                && self.current(&job.context, &job.memory_permission()),
        )?;
        (entry.adapter)(Start {
            app: Some(self.clone()),
            key: job.key.clone(),
            model: job.policy.model.clone(),
            input: job.input.clone(),
            context: job.extra.clone(),
            resume: job.resume.clone(),
            bridge,
        })
    }
    fn revoke(&self, key: &TurnKey) -> Result<(), String> {
        lifecycle::end(self, key)
    }
    fn notify(&self, space: &SpaceKey, change: &ChatChanged) {
        publish(self, space, change)
    }
}

use selection::Job;

struct Active {
    key: TurnKey,
    stopped: bool,
}
struct Writer {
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
}

impl Writer {
    fn open(c: &Context, mut journal: Box<dyn Journal>) -> Result<Self, String> {
        let recovery = journal.recover()?;
        let snapshot = journal.snapshot(c.activation)?;
        if recovery.generation != snapshot.change.generation {
            return Err(STALE.into());
        }
        let mut writer = Self {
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
        };
        if !writer.blocked && !recovery.queued.is_empty() {
            for turn in recovery.queued {
                if recovery.uncertain.binary_search(&turn).is_ok() {
                    writer.blocked = true;
                    break;
                }
                writer.state(&turn, TurnState::Cancelled, Some(STALE.into()))?;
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
        )
    }

    fn refresh(&mut self) -> Result<ChatChanged, String> {
        self.change = self.journal.snapshot(self.change.activation_epoch)?.change;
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
        if !host.current(&c, &action) {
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
            ChatAction::Snapshot {} => {
                return Ok((self.snapshot_reply(host, &c)?, false));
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
            ChatAction::Page { before } => {
                return Ok((
                    ChatReply::Page {
                        page: self.journal.page(Some(before))?,
                    },
                    false,
                ))
            }
            ChatAction::MemoryRead { generation, .. }
            | ChatAction::MemorySave { generation, .. }
            | ChatAction::MemoryUndo { generation, .. }
            | ChatAction::SendMessage { generation, .. }
            | ChatAction::ConfigureWake { generation, .. }
            | ChatAction::AssignWake { generation, .. }
            | ChatAction::ConfirmEngine { generation, .. }
            | ChatAction::SetChoice { generation, .. }
            | ChatAction::ListModels { generation, .. }
            | ChatAction::SelectEngine { generation, .. }
            | ChatAction::Stop { generation, .. } => generation,
        };
        if generation != self.change.generation {
            return Err(STALE.into());
        }
        if let ChatAction::Stop { turn, .. } = &action {
            if self
                .active
                .as_ref()
                .is_some_and(|a| a.key.turn == *turn && a.key.activation == c.activation)
            {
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
        match action {
            ChatAction::MemorySave { .. } | ChatAction::MemoryUndo { .. } => {
                return Ok((self.document(&c, action)?, true));
            }
            ChatAction::SendMessage { request, text, .. } => {
                memory::check(&text)?;
                let engine = self.selection.engine;
                let policy = self.next_policy(host, &c, request.starts_with("wake/"))?;
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
                let key = TurnKey {
                    space: c.space.clone(),
                    activation: c.activation,
                    generation,
                    turn: format!("{:032x}", u128::from_be_bytes(bytes)),
                };
                let source = if request.starts_with("wake/") {
                    "automatic"
                } else {
                    match c.caller {
                        Caller::Desktop(_) => "desktop",
                        Caller::Browser(_) => "browser",
                    }
                };
                let receipt = self.journal.accept(
                    &request,
                    &text,
                    &key,
                    source,
                    engine,
                    policy.model.as_deref(),
                )?;
                if receipt.duplicate {
                    let original = self.journal.read(receipt.seq)?.ok_or(BLOCKED)?;
                    if original.request.as_ref() != Some(&request)
                        || original.turn.as_ref() != Some(&receipt.turn)
                    {
                        return Err(BLOCKED.into());
                    }
                } else {
                    self.selection.accepted(engine, policy.model.clone());
                    self.queue.push_back(Job {
                        include_memory: true,
                        automatic: source == "automatic",
                        engine,
                        seq: receipt.seq,
                        policy,
                        extra: String::new(),
                        resume: None,
                        key: TurnKey {
                            turn: receipt.turn.clone(),
                            ..key
                        },
                        context: c,
                        input: text,
                    });
                }
                self.refresh()?;
                return Ok((
                    ChatReply::Accepted {
                        request,
                        turn: receipt.turn,
                    },
                    !receipt.duplicate,
                ));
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
            ChatAction::ListModels { engine, .. } => return self.models(host, &c, engine),
            ChatAction::SetChoice {
                engine,
                model,
                revision,
                ..
            } => return self.choose(host, &c, engine, model, revision),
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
        *guard = Some(Writer::open(&c, journal::open(&c.workspace, &c.space)?)?)
    }
    let writer = guard.as_ref().ok_or(BLOCKED)?;
    // Never hold the writer across a picker probe. Stop and stream updates must
    // still run. Admission below rechecks principal, generation and selection.
    if let Some(engine) = writer.probe_for(&action) {
        let revision = writer.selection.revision;
        drop(guard);
        if host.catalog().contains(&engine) && host.available(engine) {
            let _ = registry::models::list(engine);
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

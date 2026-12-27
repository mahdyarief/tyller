use super::*;
use engine::{Adapter, Start, Stream};
use journal::{Durability, Journal};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

mod drive;
#[cfg(all(test, target_os = "linux"))]
mod integration;
mod selection;
mod teardown;
pub(super) use teardown::recover;
pub(in super::super) use teardown::remove;
pub(crate) use teardown::{permissions_changed, shutdown};
#[cfg(test)]
mod tests;

const BLOCKED: &str = "chat_unavailable";
const STALE: &str = "stale_context";
type Slot = Arc<Mutex<Option<Writer>>>;
static SPACES: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);

trait Host: Send + Sync {
    fn available(&self, engine: ChatEngine) -> bool;
    fn catalog(&self) -> Vec<ChatEngine>;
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
        match engine {
            ChatEngine::Codex => codex::Codex.available(),
            ChatEngine::Claude => claude::Claude.available(),
        }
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
                        && pref.enabled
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
        lifecycle::begin(self, &job.key, &job.context.caller)
    }
    fn start(&self, job: &Job) -> Result<Box<dyn Stream>, String> {
        let bridge = grant::issue(
            self,
            grant::Grant {
                key: job.key.clone(),
                tools: tyller_control_protocol::bot::TOOLS
                    .iter()
                    .map(|name| grant::ReadTool::parse(name))
                    .collect::<Result<_, _>>()?,
                expires: Instant::now() + Duration::from_secs(620),
            },
        )?;
        if self.policy(&job.context, job.engine)? != job.policy {
            return Err(STALE.into());
        }
        let adapter: &dyn Adapter = match job.engine {
            ChatEngine::Codex => &codex::Codex,
            ChatEngine::Claude => &claude::Claude,
        };
        adapter.start(Start {
            app: self.clone(),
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
            source: "bot".into(),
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
            self.change.activation_epoch = c.activation;
        }
        let generation = match action {
            ChatAction::Snapshot {} => {
                let mut snapshot = self.journal.snapshot(c.activation)?;
                snapshot.can_assign = host.current(
                    &c,
                    &ChatAction::SendMessage {
                        request: String::new(),
                        text: String::new(),
                        generation: snapshot.change.generation,
                    },
                );
                snapshot.can_stop = host.current(
                    &c,
                    &ChatAction::Stop {
                        turn: String::new(),
                        generation: snapshot.change.generation,
                    },
                );
                snapshot.engine = self.selection.engine;
                let catalog = host.catalog();
                snapshot.available = catalog.contains(&snapshot.engine)
                    && host.available(snapshot.engine)
                    && !self.blocked;
                let engines = host
                    .current(
                        &c,
                        &ChatAction::SelectEngine {
                            engine: snapshot.engine,
                            generation: snapshot.change.generation,
                        },
                    )
                    .then_some(catalog);
                snapshot.read_only |= self.blocked;
                return Ok((ChatReply::Snapshot { snapshot, engines }, false));
            }
            ChatAction::Policy {
                generation,
                ref edit,
            } if generation == self.change.generation && !self.blocked => {
                return policy::edit(&c, generation, edit).map(|reply| (reply, false))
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
            ChatAction::SendMessage { generation, .. }
            | ChatAction::ConfirmEngine { generation, .. }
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
        if self.blocked {
            return Err(BLOCKED.into());
        }
        match action {
            ChatAction::SendMessage { request, text, .. } => {
                let engine = self.selection.engine;
                if !host.available(engine) {
                    return Err("engine_unavailable".into());
                }
                let policy = host.policy(&c, engine)?;
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
                let key = TurnKey {
                    space: c.space.clone(),
                    activation: c.activation,
                    generation,
                    turn: format!("{:032x}", u128::from_be_bytes(bytes)),
                };
                let source = match c.caller {
                    Caller::Desktop(_) => "desktop",
                    Caller::Browser(_) => "browser",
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
                    self.queue.push_back(Job {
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
            ChatAction::SelectEngine { engine, .. } => {
                return Ok((self.preview(host, &c, engine)?, false))
            }
            ChatAction::ConfirmEngine {
                engine,
                review,
                sharing,
                ..
            } => self.confirm(host, &c, engine, &review, sharing)?,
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
    let writer = guard.as_mut().unwrap();
    let (reply, changed) = writer.apply(&*host, c, action)?;
    let change = writer.change.clone();
    let space = writer.space.clone();
    let schedule = !writer.scheduled && !writer.queue.is_empty() && !writer.blocked;
    if schedule {
        writer.host = Some(Arc::downgrade(&host));
    }
    writer.scheduled |= schedule;
    drop(guard);
    if changed {
        host.notify(&space, &change)
    }
    if schedule {
        let worker = slot.clone();
        let service = host.clone();
        if std::thread::Builder::new()
            .name("coordinator-turn".into())
            .spawn(move || drive::run(worker, service))
            .is_err()
        {
            drive::run(slot, host);
        }
    }
    Ok(reply)
}

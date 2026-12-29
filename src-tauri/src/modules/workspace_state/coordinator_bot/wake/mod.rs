use super::*;
use serde::{Deserialize, Serialize};
mod answers;
mod look;
pub(in super::super) use look::look;
mod scheduler;
pub(crate) use scheduler::recheck;
pub(in super::super) use scheduler::recover;
pub(crate) use scheduler::{permissions_changed, remember, shutdown};
pub(in super::super::super) use scheduler::{report, signal};

pub(super) fn finish(
    slot: Slot,
    mut guard: std::sync::MutexGuard<'_, Option<Writer>>,
    host: Arc<dyn Host>,
    space: SpaceKey,
    change: ChatChanged,
    changed: bool,
) {
    let writer = guard.as_mut().unwrap();
    scheduler::register(&slot, writer, &host, false);
    let schedule = !writer.scheduled
        && !writer.queue.is_empty()
        && !writer.blocked
        && !writer.awaiting_continue();
    if schedule {
        writer.host = Some(Arc::downgrade(&host));
    }
    writer.scheduled |= schedule;
    drop(guard);
    if changed {
        host.notify(&space, &change)
    }
    if schedule {
        let run = move |slot: Slot, host: Arc<dyn Host>| {
            drive::run(slot, host.clone());
            host.settled(&space);
        };
        let (worker, service, turns) = (slot.clone(), host.clone(), run.clone());
        if std::thread::Builder::new()
            .name("coordinator-turn".into())
            .spawn(move || turns(worker, service))
            .is_err()
        {
            run(slot, host);
        }
    }
}
pub(in super::super::super) mod delegation;
mod follow;
pub(crate) use follow::OWNER;
mod reconcile;
mod review;
#[cfg(target_os = "linux")]
pub(in super::super) use review::{finish_review, request_review};
#[cfg(test)]
mod access_tests;
#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum Principal {
    Desktop(String),
    Device(String, u64),
}
impl Principal {
    fn from(c: &Context) -> Self {
        Self::caller(&c.caller)
    }
    fn caller(caller: &Caller) -> Self {
        match caller {
            Caller::Desktop(label) => Self::Desktop(label.clone()),
            Caller::Browser(scope) => Self::Device(scope.device_id.clone(), scope.grant_epoch),
        }
    }
    fn context(&self, w: &Writer) -> Context {
        let caller = match self {
            Self::Desktop(label) => Caller::Desktop(label.clone()),
            Self::Device(id, epoch) => {
                Caller::Browser(crate::modules::web_remote::access::AccessScope {
                    device_id: id.clone(),
                    grant_epoch: *epoch,
                    space_ids: [w.space.id.clone()].into(),
                    tab: String::new(),
                    session_id: String::new(),
                    document_id: String::new(),
                })
            }
        };
        Context {
            workspace: w.workspace.clone(),
            space: w.space.clone(),
            activation: w.change.activation_epoch,
            caller,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Task {
    person: u64,
    assigned: Option<(u64, Principal)>,
    last_assignment: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct State {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    answers: Vec<answers::Pending>,
    #[serde(default)]
    follow: follow::Follow,
    #[serde(default)]
    look: look::Look,
    activation: u64,
    owner: Option<Principal>,
    hourly: u32,
    daily: u32,
    spent: Vec<u64>,
    paused: Option<String>,
    cursor: u64,
    tasks: HashMap<u64, Task>,
    #[serde(skip)]
    pending: Option<String>,
    #[serde(skip)]
    review: Option<String>,
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn path(workspace: &std::path::Path, space: &SpaceKey) -> Result<PathBuf, String> {
    Ok(journal::directory(workspace, space)?.join("wake.json"))
}
pub(super) fn manage(enabled: bool) -> ChatAction {
    ChatAction::ConfigureWake {
        enabled,
        hourly: 12,
        daily: 48,
        generation: 0,
    }
}
impl State {
    pub(super) fn load(c: &Context) -> Result<Self, String> {
        let mut state = Self {
            answers: vec![],
            follow: Default::default(),
            look: Default::default(),
            activation: c.activation,
            owner: None,
            hourly: 12,
            daily: 48,
            spent: vec![],
            paused: None,
            cursor: 0,
            tasks: HashMap::new(),
            pending: None,
            review: None,
        };
        match std::fs::read(path(&c.workspace, &c.space)?) {
            Ok(bytes) => {
                let mut saved: Self = serde_json::from_slice(&bytes).map_err(|_| BLOCKED)?;
                if saved.activation == c.activation {
                    saved.look.reopen();
                    return Ok(saved);
                }
                state.follow.off = saved.follow.off;
                state.spent = saved.spent;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(BLOCKED.into()),
        }
        Ok(state)
    }
    fn save(&self, w: &Writer) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| BLOCKED)?;
        fs::file::write_atomic(&path(&w.workspace, &w.space)?, &bytes).map_err(|_| BLOCKED.into())
    }
    fn used(&self, time: u64, window: u64) -> u32 {
        self.spent
            .iter()
            .filter(|t| time.saturating_sub(**t) < window)
            .count() as u32
    }
    fn limit(&self, time: u64) -> Option<&'static str> {
        if self.used(time, 86400) >= self.daily {
            Some("Daily limit reached")
        } else if self.used(time, 3600) >= self.hourly {
            Some("Hourly limit reached")
        } else {
            None
        }
    }
    /// When a used up limit has room again. Any other hold has no known end.
    fn room_at(&self, why: &str, time: u64) -> Option<u64> {
        let (window, max) = match why {
            "Daily limit reached" => (86400, self.daily),
            "Hourly limit reached" => (3600, self.hourly),
            _ => return None,
        };
        let mut used: Vec<_> = self.spent.iter().map(|at| at + window).collect();
        used.retain(|end| *end > time);
        used.sort_unstable();
        used.get(used.len().checked_sub(max.max(1) as usize)?)
            .copied()
    }
    pub(super) fn status(&self, host: &dyn Host, c: &Context, engine: ChatEngine) -> WakeStatus {
        let time = now();
        let mut follow = self.follow.status();
        let held = if self.owner.is_some() {
            self.paused.clone()
        } else {
            self.follow.off.then(|| follow::OFF.into())
        };
        if held.is_some() {
            for r in follow.pending.iter_mut().filter(|r| r.waiting) {
                r.waiting = false;
                r.reason.clone_from(&held);
            }
        }
        WakeStatus {
            follow: Some(follow),
            look: Some(self.look.status(host, engine)),
            enabled: self.owner.is_some(),
            hourly: self.hourly,
            daily: self.daily,
            hour_used: self.used(time, 3600),
            day_used: self.used(time, 86400),
            paused: self.paused.clone(),
            can_manage: host.current(c, &manage(false)),
        }
    }
    fn watching(&self) -> bool {
        self.owner.is_some() && self.paused.is_none()
    }
}

impl Writer {
    pub(super) fn snapshot_reply(&self, host: &dyn Host, c: &Context) -> Result<ChatReply, String> {
        let mut snapshot = self.journal.snapshot(c.activation)?;
        snapshot.change.activity.clone_from(&self.change.activity);
        snapshot.change.activity_at = self.change.activity_at;
        snapshot.change.context.clone_from(&self.change.context);
        snapshot.can_assign = host.current(
            c,
            &ChatAction::SendMessage {
                images: vec![],
                choice_revision: None,
                request: String::new(),
                text: String::new(),
                generation: snapshot.change.generation,
            },
        );
        snapshot.can_stop = host.current(
            c,
            &ChatAction::Stop {
                turn: String::new(),
                generation: snapshot.change.generation,
            },
        );
        snapshot.engine = self.selection.engine;
        let catalog = host.catalog();
        let policy = host.policy(c, snapshot.engine).ok();
        let bridge = host.bridge_available();
        let agents: Vec<_> = registry::entries()
            .map(|entry| {
                let id = entry.id;
                let reason = if !catalog.contains(&id) {
                    Some(ChatReason::AgentDisabled)
                } else if !host.installed(c, id) {
                    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                    let reason = launch::extra::reason(id);
                    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
                    let reason = ChatReason::LauncherUnavailable;
                    Some(reason)
                } else if policy.is_none() && catalog.contains(&snapshot.engine) {
                    Some(ChatReason::SettingsUnavailable)
                } else if !bridge
                    && policy
                        .as_ref()
                        .map_or_else(|| !host.policy(c, id).is_ok_and(|p| !p.mcp), |p| p.mcp)
                {
                    Some(ChatReason::BridgeUnavailable)
                } else {
                    None
                };
                let label = entry.label.to_owned();
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                let label = if id == ChatEngine::OpenClaude && catalog.contains(&id) {
                    launch::extra::provider::label(policy.as_ref().is_some_and(|p| p.full))
                } else {
                    label
                };
                ChatAgent {
                    id,
                    label,
                    available: reason.is_none(),
                    reason,
                    models: if reason.is_none() {
                        registry::models::cached(c, id)
                    } else {
                        vec![]
                    },
                }
            })
            .collect();
        snapshot.read_only |= self.blocked;
        let reason = if snapshot.read_only {
            Some(ChatReason::ReadOnly)
        } else {
            agents
                .iter()
                .find(|a| a.id == snapshot.engine)
                .map_or(Some(ChatReason::AgentDisabled), |a| a.reason)
        };
        snapshot.available = reason.is_none();
        if snapshot.available {
            snapshot.cli_only =
                Some(!policy.as_ref().is_some_and(|p| p.full) && host.cli_only(snapshot.engine));
        }
        let manage = host.current(
            c,
            &ChatAction::SelectEngine {
                engine: snapshot.engine,
                generation: snapshot.change.generation,
            },
        );
        let engines = manage.then(|| {
            agents
                .iter()
                .filter(|a| a.available)
                .map(|a| a.id)
                .collect()
        });
        let access = ChatAccess {
            choice_revision: Some(self.selection.revision),
            ready: reason.is_none(),
            reason,
            action: None,
            rights: ChatRights {
                view: true,
                send: snapshot.can_assign,
                manage,
                approve: false,
                stop: snapshot.can_stop,
                delegate: false,
                terminal_mcp: policy.as_ref().is_some_and(|p| p.mcp),
            },
            delegation: ChatDelegation::NotPermitted,
            active: ChatChoice {
                effort: self.selection.effort.clone(),
                agent_id: snapshot.engine,
                model_id: self.selection.model.clone(),
            },
            pending: self.selection.pending.clone().or_else(|| {
                self.selection
                    .remembered
                    .get(&snapshot.engine)
                    .filter(|model| {
                        **model != self.selection.model
                            || self.selection.next_effort != self.selection.effort
                    })
                    .map(|model| ChatChoice {
                        effort: self.selection.next_effort.clone(),
                        agent_id: snapshot.engine,
                        model_id: model.clone(),
                    })
            }),
            agents,
        };
        let choice = access.pending.as_ref().unwrap_or(&access.active);
        snapshot.image_support = Some(
            access
                .agents
                .iter()
                .find(|a| a.id == choice.agent_id && a.available)
                .map_or(ImageSupport::Unsupported, |agent| {
                    ImageSupport::resolve(agent.id, choice.model_id.as_deref(), &agent.models)
                }),
        );
        let wake = Some(self.wake.status(host, c, self.selection.engine));
        let policy_access = Some(host.current(
            c,
            &ChatAction::Policy {
                generation: snapshot.change.generation,
                edit: PolicyEdit::List {},
            },
        ));
        Ok(ChatReply::Snapshot {
            cursor: None,
            delta: None,
            snapshot: Box::new(snapshot),
            access: Some(Box::new(access)),
            engines,
            policy_access,
            wake,
        })
    }

    fn notice(&mut self, summary: String) -> Result<(), String> {
        self.append(
            None,
            ChatItem::Worker {
                run: String::new(),
                task: None,
                summary,
            },
            Durability::Sync,
        )
    }
    fn pause(&mut self, reason: &str) -> Result<(), String> {
        self.wake.paused = Some(reason.into());
        self.wake.save(self)?;
        self.notice(format!("Automatic turns paused · {reason}"))
    }
    pub(super) fn configure(
        &mut self,
        host: &dyn Host,
        c: &Context,
        action: ChatAction,
    ) -> Result<(), String> {
        if let Some(index) = self
            .queue
            .iter()
            .position(|job| Some(&job.key.turn) == self.wake.pending.as_ref())
        {
            if !matches!(action, ChatAction::ConfigureWake { enabled: false, .. }) {
                return Err("turn_busy".into());
            }
            let job = self.queue.remove(index).unwrap();
            self.wake.pending = None;
            self.state(&job.key.turn, TurnState::Cancelled, None)?;
        }
        if self.wake.review.is_some() && self.active.is_some() {
            return Err("turn_busy".into());
        }
        self.wake.review = None;
        let mut next = self.wake.clone();
        let summary = match action {
            ChatAction::ConfigureWake {
                enabled,
                hourly,
                daily,
                ..
            } => {
                if !(1..=120).contains(&hourly) || !(1..=1000).contains(&daily) {
                    return Err("invalid_request".into());
                }
                next.hourly = hourly;
                next.daily = daily;
                if !enabled || next.owner.is_none() {
                    next.tasks.clear();
                    next.cursor = self.journal.page(None)?.records.last().map_or(0, |r| r.seq);
                    next.follow.cursor = next.cursor;
                }
                next.owner = enabled.then(|| Principal::from(c));
                next.paused = enabled
                    .then(|| next.limit(now()).map(String::from))
                    .flatten();
                if !enabled {
                    "Automatic turns off".into()
                } else if let Some(reason) = &next.paused {
                    format!("Automatic turns paused · {reason}")
                } else {
                    format!("Automatic turns on · {hourly} per hour · {daily} per day")
                }
            }
            ChatAction::AssignWake { task, revision, .. } => {
                if !next.watching() {
                    return Err(STALE.into());
                }
                let work = host.work(c)?;
                let row = work
                    .tasks
                    .iter()
                    .find(|t| t["id"] == task && t["revision"] == revision)
                    .ok_or(STALE)?;
                let item = next.tasks.entry(task.into()).or_default();
                if item.last_assignment >= revision {
                    return Ok(());
                }
                item.person = row["personRevision"].as_u64().ok_or(STALE)?;
                item.last_assignment = revision;
                item.assigned = Some((revision, Principal::from(c)));
                format!("Task #{task} assigned to the coordinator")
            }
            _ => unreachable!(),
        };
        next.save(self)?;
        self.wake = next;
        self.notice(summary)
    }
}
mod transition;

use super::{super::team_store, *};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadTool {
    TaskList,
    AgentList,
    AgentStatus,
    TaskCreate,
    TaskUpdate,
    AgentSpawn,
    AgentAssign,
    TaskSend,
    Direct,
    MindMap,
    Memory,
    History,
}

impl ReadTool {
    fn enabled(self, tools: bool) -> bool {
        tools || self == Self::Memory
    }
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            bot::HISTORY | bot::GUIDE => Ok(Self::History),
            bot::MINDMAP => Ok(Self::MindMap),
            "task_list" => Ok(Self::TaskList),
            "agent_list" => Ok(Self::AgentList),
            "agent_status" => Ok(Self::AgentStatus),
            "task_create" => Ok(Self::TaskCreate),
            "task_update" | "ask_owner" => Ok(Self::TaskUpdate),
            "agent_spawn" => Ok(Self::AgentSpawn),
            "agent_assign" => Ok(Self::AgentAssign),
            "task_send" => Ok(Self::TaskSend),
            n if bot::MEMORY.contains(&n) => Ok(Self::Memory),
            n if bot::DIRECT.contains(&n) => Ok(Self::Direct),
            _ => Err("not granted".into()),
        }
    }
}

/// The task that a review may touch, and the one the owner's message names.
pub(super) type Bound = (Option<(u32, String)>, Option<u32>);

pub struct Grant {
    #[cfg(unix)]
    pub review: Option<(u32, String)>,
    /// The task that the owner's message names.
    #[cfg(unix)]
    pub about: Option<u32>,
    pub key: TurnKey,
    pub tools: Vec<ReadTool>,
    pub expires: Instant,
}

#[cfg(unix)]
use super::super::worker_host;
#[cfg(unix)]
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tyller_control_protocol::bot;

const DENIED: &str = "not granted";

/// Integration supplies a live runner lookup. Return None on permission loss,
/// cancellation or a non-running turn. Never acquire the workspace lock here.
pub type CurrentTurn = fn(&AppHandle, &super::super::Session, &SpaceKey) -> Option<(TurnKey, u64)>;

pub struct Registry {
    current: CurrentTurn,
    entries: Arc<Mutex<Entries>>,
}

impl Registry {
    pub(super) fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.0.clear();
        }
    }
    pub fn new(current: CurrentTurn) -> Self {
        Self {
            current,
            entries: Default::default(),
        }
    }
}

#[derive(PartialEq, Eq)]
struct Revision {
    authorization: u64,
    team: u32,
    policy: u32,
}

struct Entry {
    grant: Grant,
    revision: Revision,
    binding: Binding,
}

#[cfg_attr(
    not(any(unix, test)),
    allow(
        dead_code,
        reason = "Only Unix bridge exchange consumes proofs and establishes connections"
    )
)]
enum Binding {
    Pending([u8; 32]),
    Connected(u64),
}

#[derive(Default)]
struct Entries(HashMap<String, Entry>);

pub struct LaunchProof([u8; 32]);

impl Drop for LaunchProof {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

#[cfg(any(unix, test))]
pub struct VerifiedConnection {
    key: TurnKey,
    connection: u64,
    entries: Arc<Mutex<Entries>>,
}

#[cfg(any(unix, test))]
impl Drop for VerifiedConnection {
    fn drop(&mut self) {
        drop_binding(self);
    }
}

#[cfg(any(unix, test))]
impl VerifiedConnection {
    fn matches(&self, entry: &Entry) -> bool {
        entry.grant.key == self.key
            && matches!(entry.binding, Binding::Connected(id) if id == self.connection)
    }
}

impl Entries {
    fn issue(&mut self, grant: Grant, revision: Revision) -> Result<LaunchProof, String> {
        let now = Instant::now();
        self.0.retain(|_, e| e.grant.expires > now);
        if grant.expires <= now || grant.tools.is_empty() || grant.key.turn.is_empty() {
            return Err(DENIED.into());
        }
        let mut proof = [0; 32];
        getrandom::fill(&mut proof).map_err(|_| DENIED)?;
        self.0.insert(
            grant.key.space.id.clone(),
            Entry {
                grant,
                revision,
                binding: Binding::Pending(proof),
            },
        );
        Ok(LaunchProof(proof))
    }

    #[cfg(any(unix, test))]
    fn consume(&mut self, proof: &[u8], connection: u64) -> Result<TurnKey, String> {
        let entry = self
            .0
            .values_mut()
            .find(|e| matches!(&e.binding, Binding::Pending(p) if p == proof))
            .ok_or(DENIED)?;
        if entry.grant.expires <= Instant::now() {
            return Err(DENIED.into());
        }
        entry.binding = Binding::Connected(connection);
        Ok(entry.grant.key.clone())
    }

    #[cfg(any(unix, test))]
    fn validate(
        &self,
        identity: &VerifiedConnection,
        current: &TurnKey,
        revision: &Revision,
        tool: Option<ReadTool>,
    ) -> Result<Owner, String> {
        self.0
            .get(&current.space.id)
            .filter(|e| {
                identity.matches(e)
                    && &e.grant.key == current
                    && &e.revision == revision
                    && e.grant.expires > Instant::now()
                    && tool.is_none_or(|t| e.grant.tools.contains(&t))
            })
            .ok_or(DENIED)?;
        Ok(Owner::Bot(current.space.clone(), current.activation))
    }

    fn revoke(&mut self, key: &TurnKey) {
        self.0.retain(|_, e| &e.grant.key != key);
    }
}

fn scoped<T>(
    app: &AppHandle,
    key: &TurnKey,
    f: impl FnOnce(&Registry, &super::super::Session, Revision, bool) -> Result<T, String>,
) -> Result<T, String> {
    let registry = app.try_state::<Registry>().ok_or(DENIED)?;
    app.try_state::<WorkspaceService>()
        .ok_or(DENIED)?
        .with_session(|session| {
            let (meta, root) = local_root(&session.model, &key.space.id)?;
            let pref = meta.orchestration.unwrap_or_default();
            if meta.orchestration.is_some() && !pref.enabled
                || u64::from(pref.activation_epoch) != key.activation
                || root != key.space.root
            {
                return Err(DENIED.into());
            }
            let team = team_store::load(&team_store::path(&session.path, &meta.id, &root)?)?;
            let (current, authorization) =
                (registry.current)(app, session, &key.space).ok_or(DENIED)?;
            if &current != key {
                return Err(DENIED.into());
            }
            f(
                &registry,
                session,
                Revision {
                    authorization,
                    team: team.revision,
                    policy: pref.revision,
                },
                pref.enabled && team.mcp,
            )
        })
}

pub fn issue(app: &AppHandle, grant: Grant) -> Result<LaunchProof, String> {
    scoped(app, &grant.key.clone(), |registry, _, revision, enabled| {
        if grant.tools.iter().any(|t| !t.enabled(enabled)) {
            return Err(DENIED.into());
        }
        registry
            .entries
            .lock()
            .map_err(|_| DENIED)?
            .issue(grant, revision)
    })
}

#[cfg(unix)]
pub fn exchange(
    app: &AppHandle,
    proof: &[u8],
    connection: u64,
) -> Result<VerifiedConnection, String> {
    let entries = app.try_state::<Registry>().ok_or(DENIED)?.entries.clone();
    let key = entries
        .lock()
        .map_err(|_| DENIED)?
        .consume(proof, connection)?;
    let identity = VerifiedConnection {
        key,
        connection,
        entries,
    };
    authorized(app, &identity, None, |_, _| Ok(()))?;
    Ok(identity)
}

#[cfg(unix)]
pub(super) fn authorized<T>(
    app: &AppHandle,
    identity: &VerifiedConnection,
    tool: Option<ReadTool>,
    f: impl FnOnce(&super::super::Session, Owner) -> Result<T, String>,
) -> Result<T, String> {
    let result = scoped(
        app,
        &identity.key,
        |registry, session, revision, enabled| {
            if tool.is_some_and(|t| !t.enabled(enabled)) {
                return Err(DENIED.into());
            }
            if !Arc::ptr_eq(&registry.entries, &identity.entries) {
                return Err(DENIED.into());
            }
            // Serialize admission and effects with Stop / disconnect. Pending starts
            // leave this section before Reserve takes the session lock again.
            let entries = registry.entries.lock().map_err(|_| DENIED)?;
            let owner = entries.validate(identity, &identity.key, &revision, tool)?;
            let value = match f(session, owner) {
                Ok(value) => value,
                Err(error) => return Ok(Err(error)),
            };
            drop(entries);
            let (current, authorization) =
                (registry.current)(app, session, &identity.key.space).ok_or(DENIED)?;
            if authorization != revision.authorization {
                return Err(DENIED.into());
            }
            registry
                .entries
                .lock()
                .map_err(|_| DENIED)?
                .validate(identity, &current, &revision, tool)?;
            Ok(Ok(value))
        },
    );
    settle(identity, result)
}

#[cfg(unix)]
pub fn check(
    app: &AppHandle,
    identity: &VerifiedConnection,
    current: &TurnKey,
    tool: ReadTool,
) -> Result<Owner, String> {
    if &identity.key != current {
        return Err(DENIED.into());
    }
    authorized(app, identity, Some(tool), |_, owner| Ok(owner))
}

pub fn revoke(app: &AppHandle, key: &TurnKey) -> Result<(), String> {
    app.try_state::<Registry>()
        .ok_or(DENIED)?
        .entries
        .lock()
        .map_err(|_| DENIED)?
        .revoke(key);
    Ok(())
}

#[cfg(any(unix, test))]
pub(crate) fn operations(identity: &VerifiedConnection) -> Vec<&'static str> {
    let Ok(entries) = identity.entries.lock() else {
        return vec![];
    };
    let Some(entry) = entries
        .0
        .get(&identity.key.space.id)
        .filter(|e| identity.matches(e) && e.grant.expires > Instant::now())
    else {
        return vec![];
    };
    bot::TOOLS
        .iter()
        .copied()
        .filter(|name| ReadTool::parse(name).is_ok_and(|tool| entry.grant.tools.contains(&tool)))
        .collect()
}

#[cfg(unix)]
pub(crate) fn dispatch(
    app: &AppHandle,
    identity: &VerifiedConnection,
    call: bot::Call,
    connected: &dyn Fn() -> bool,
) -> Result<Value, String> {
    let tool = ReadTool::parse(&call.name)?;
    let key = &identity.key;
    check(app, identity, key, tool)?;
    match tool {
        ReadTool::History => return runner::history::dispatch(app, identity, key, call),
        ReadTool::MindMap => {
            return journal::mindmap::dispatch(app, identity, key, call.arguments, connected)
        }
        ReadTool::Memory => return runner::knowledge::dispatch(app, identity, key, call),
        ReadTool::Direct => return policy::call(app, identity, key, call, connected),
        _ => {}
    }
    let mut args = review::prepare(app, identity, &call.name, call.arguments)?;
    let (review, about) = review::bind(app, identity, tool, &mut args)?;
    if bot::READS.contains(&call.name.as_str()) {
        return authorized(app, identity, Some(tool), |session, owner| {
            let mut value = worker_host::bot_read(app, session, owner, tool, &args)?;
            review::keep(review.as_ref(), &mut value)?;
            Ok(worker_host::page(value, &args))
        })?;
    }
    let workspace = review::workspace(app, identity, tool)?;
    let mut replay = true;
    let result = journal::receipts::once(&workspace, key, &call.name, &args, || {
        replay = false;
        let probe = review::probe(app, identity, tool, &args)?;
        let mut pending = None;
        let result = authorized(app, identity, Some(tool), |session, owner| {
            if session.path != workspace {
                return Err(DENIED.into());
            }
            Ok(worker_host::bot_write(
                session,
                app,
                owner,
                &call.name,
                &args,
                (about, probe),
                &mut pending,
            ))
        })?
        .inspect_err(|reason| worker_host::evidence::flush_refusal(app, reason))?;
        if let Some(start) = pending.as_mut() {
            start.permit = Some(AutoPermit {
                key: key.clone(),
                connection: identity.connection,
                tool,
            });
        }
        worker_host::finish_call(app, &call.name, result, pending)
    })?;
    if replay && result["proposalId"].is_string() {
        return authorized(app, identity, Some(tool), |_, owner| {
            worker_host::refresh_proposal(app, &owner, &result)
        });
    }
    Ok(result)
}

/// A delayed automatic start crosses two more workspace admissions.
/// Neither may reuse the bot's long-lived ownership as an engine grant.
pub(in super::super) struct AutoPermit {
    key: TurnKey,
    connection: u64,
    tool: ReadTool,
}
impl AutoPermit {
    pub(in super::super) fn check(
        &self,
        app: &AppHandle,
        s: &super::super::Session,
        owner: &Owner,
        team: u32,
    ) -> Result<(), String> {
        let registry = app.try_state::<Registry>().ok_or(DENIED)?;
        let (current, authorization) = (registry.current)(app, s, &self.key.space).ok_or(DENIED)?;
        let (meta, _) = local_root(&s.model, &current.space.id)?;
        let policy = meta.orchestration.ok_or(DENIED)?.revision;
        if owner != &Owner::Bot(current.space.clone(), current.activation) {
            return Err(DENIED.into());
        }
        let entries = registry.entries.lock().map_err(|_| DENIED)?;
        self.validate(
            &entries,
            &current,
            &Revision {
                authorization,
                team,
                policy,
            },
        )
    }
    fn validate(
        &self,
        entries: &Entries,
        current: &TurnKey,
        revision: &Revision,
    ) -> Result<(), String> {
        entries
            .0
            .get(&current.space.id)
            .filter(|entry| {
                current == &self.key
                    && entry.grant.key == self.key
                    && matches!(entry.binding,Binding::Connected(id) if id==self.connection)
                    && entry.grant.expires > Instant::now()
                    && entry.grant.tools.contains(&self.tool)
                    && entry.revision == *revision
            })
            .map(|_| ())
            .ok_or_else(|| DENIED.into())
    }
}

#[cfg(unix)]
impl LaunchProof {
    pub fn launch(self, app: &AppHandle) -> Result<std::process::Child, String> {
        crate::modules::control::bot::launch(app, &self.0)
    }
}

#[cfg(test)]
mod tests;

#[cfg(unix)]
mod review;
#[cfg(any(unix, test))]
mod settle;
#[cfg(any(unix, test))]
use settle::{drop_binding, settle};

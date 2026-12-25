//! Start a coordinator in one step, or let a running agent become one.
use super::super::team_store;
use super::super::usage;
use super::super::worker_request::{fingerprint, WORKER_SCOPE};
use super::super::worker_roles::{Team, MAX_PROMPT_BYTES};
use super::delegation::Coordinator;
use super::*;
use crate::modules::agent_adapters::reach::{self, Reach};
use crate::modules::agent_adapters::trust::asks_for_home;
use crate::modules::agent_adapters::{executable, launch, without_questions, Launch};
use crate::modules::pty::worker::Ended;
use crate::modules::{agent_command, agent_resume};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use tyller_state::settings::Settings;

const DEFAULT_INSTRUCTIONS: &str =
    "Wait for the person's task. Split it only when parts are independent.";

/// The short names of the agents that are turned on, as an agent reads them,
/// with what it must know about Freebuff.
pub(super) fn agents_line(settings: &Settings) -> String {
    let names: Vec<String> = settings
        .agent_names()
        .into_iter()
        .filter_map(|(id, name)| {
            let launch = settings.agent_launch(&id, WORKER_SCOPE)?;
            Some(if tyller_state::settings::starts_freebuff(&id, &launch.command) {
                format!("{name} (the person pastes its task, no setting changes that)")
            } else {
                name
            })
        })
        .collect();
    if names.is_empty() { "none".to_owned() } else { names.join(", ") }
}

pub(super) fn start_text(
    team: &Team,
    settings: &Settings,
    reach: Reach<'_>,
) -> Result<String, String> {
    let editable = team
        .coordinator
        .as_ref()
        .and_then(|c| c.instructions.as_deref())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(DEFAULT_INSTRUCTIONS);
    let agents = agents_line(settings);
    let text = format!("{}\nAgents turned on: {agents}.\n{editable}", reach::fixed_start(reach));
    if text.len() > MAX_PROMPT_BYTES {
        return Err("prompt_too_large".into());
    }
    Ok(text)
}

pub(super) fn tab_title(model: &Workspace, space_id: &str) -> String {
    let taken: Vec<String> = model
        .spaces()
        .iter()
        .find(|s| s.meta.id == space_id)
        .map(|s| s.tabs.iter().map(|t| t.title.to_lowercase()).collect())
        .unwrap_or_default();
    if !taken.iter().any(|title| title == "coordinator") {
        return "coordinator".into();
    }
    for n in 2..1000 {
        let candidate = format!("coordinator-{n}");
        if !taken.contains(&candidate) {
            return candidate;
        }
    }
    "coordinator".into()
}

pub(super) fn prepare_launch(
    settings: &Settings,
    team: &Team,
    provider: &str,
    command: &str,
    text: &str,
    resume: Option<&str>,
    cli: Option<&str>,
) -> Result<Launch, String> {
    let mut agent = agent_command::resolve(settings, provider, WORKER_SCOPE)
        .map_err(|e| e.code())?;
    if agent.command != command {
        return Err("stale_context".into());
    }
    let model = team
        .coordinator
        .as_ref()
        .filter(|c| c.provider.is_none() || c.provider.as_deref() == Some(provider))
        .and_then(|c| c.model.as_deref());
    if let Some(model) = model {
        team.check_model(provider, Some(model))?;
    }
    let path = agent.env.iter().rev().find(|(name, _)| {
        name == "PATH" || cfg!(windows) && name.eq_ignore_ascii_case("PATH")
    });
    let program = executable(&agent.program, path.map(|(_, value)| value.as_str()))
        .map_err(|e| e.to_string())?;
    agent.program = program;
    if let Some(id) = resume {
        agent.args = agent_resume::continue_args(provider, &agent, id)
            .ok_or("stale_context")?;
    }
    let tools = if team.mcp { reach::tools(provider, &agent, cli) } else { None };
    launch(agent, model, text, tools.as_deref().unwrap_or_default()).map_err(|e| e.to_string())
}

pub(super) fn resume_id<'a>(
    old: &'a Coordinator,
    model: &Workspace,
    root: &str,
    provider: &str,
) -> Option<&'a str> {
    if old.provider.as_deref() != Some(provider) {
        return None;
    }
    let id = old.talk.session_for(root)?;
    (!continuation::open_elsewhere(model, id, old.pty)).then_some(id)
}

pub(super) type SpawnFn<'a> =
    &'a dyn Fn(&str, u32, u32, &Path, &Launch) -> Result<(u32, Ended), String>;
pub(super) type RecordFn<'a> = &'a dyn Fn(&Target) -> Result<(), String>;
pub(super) type RollbackFn<'a> = &'a dyn Fn(u32, Option<&Target>);
pub(super) type PresentFn<'a> = &'a dyn Fn(u32, u32) -> bool;
pub(super) type AuthorizedFn<'a> = &'a dyn Fn(&Path) -> bool;

pub(super) struct Deps<'a> {
    pub spawn: SpawnFn<'a>,
    pub record_target: RecordFn<'a>,
    pub rollback: RollbackFn<'a>,
    pub pane_present: PresentFn<'a>,
    pub authorized: AuthorizedFn<'a>,
}

pub(super) struct Start<'a, 'v> {
    pub state: &'a mut Session,
    pub service: &'a WorkspaceService,
    pub stream: &'a StateStream,
    pub meta: &'a SpaceMeta,
    pub space_id: &'a str,
    pub root: &'a str,
    pub team_path: &'a Path,
    pub host: &'a mut Workers,
    pub view: &'v HostView<'v>,
    pub caller_session: &'a str,
    pub settings: &'a Settings,
    pub manage: bool,
    pub permissions: Permissions,
    pub request_id: &'a str,
    pub provider: &'a str,
    pub command: &'a str,
    pub resume: bool,
    pub cli: Option<&'a str>,
    /// Starts typing the start text when the agent is automatic. Returns
    /// whether the typing thread started.
    pub brief: &'a dyn Fn(u32, &str) -> bool,
    pub deps: Deps<'a>,
}

pub(super) fn start_run(ctx: Start<'_, '_>) -> Result<Value, String> {
    if !ctx.manage || !ctx.permissions.allows(Permission::Approve) {
        return Err("permission denied".into());
    }
    check_enabled(ctx.meta, ctx.view.activation_epoch)?;
    if !ctx.meta.env.is_local()
        || ctx.state.model.is_remote_preserved(ctx.space_id)
        || !Path::new(ctx.root).is_absolute()
    {
        return Err("local workspace root required".into());
    }
    let agent = agent_command::resolve(ctx.settings, ctx.provider, WORKER_SCOPE)
        .map_err(|e| e.code())?;
    if agent.command != ctx.command {
        return Err("stale_context".into());
    }
    let request_key = fingerprint((
        ctx.caller_session,
        ctx.space_id,
        ctx.view.activation_epoch,
        ctx.request_id,
    ))?;
    let payload = fingerprint((ctx.provider, ctx.command, ctx.resume))?;
    if let Some((known, tab)) = ctx.host.coordinator_starts.get(&request_key) {
        if known != &payload {
            return Err("request_conflict".into());
        }
        let mut response = ctx.host.snapshot(ctx.view);
        response["tabId"] = json!(tab);
        return Ok(response);
    }
    if ctx
        .host
        .coordinators
        .get(ctx.space_id)
        .is_some_and(|c| c.live)
    {
        return Err("coordinator_running".into());
    }
    let mut resume_plan: Option<(String, u32)> = None;
    if ctx.resume {
        let old = ctx
            .host
            .coordinators
            .get(ctx.space_id)
            .ok_or("stale_context")?;
        let present = (ctx.deps.pane_present)(old.pane, old.pty);
        let ended = resume_ended(old, present);
        if !ended {
            return Err("stale_context".into());
        }
        let id = resume_id(old, &ctx.state.model, ctx.root, ctx.provider)
            .ok_or("stale_context")?
            .to_owned();
        if agent_resume::continue_args(ctx.provider, &agent, &id).is_none() {
            return Err("stale_context".into());
        }
        resume_plan = Some((id, old.pty));
    }

    let mut team = team_store::load(ctx.team_path)?;
    if !team.mcp {
        team.mcp = true;
        team = team_store::save(ctx.team_path, team)?;
        ctx.host.settings_saved(ctx.space_id, true);
    }
    let reach_tools = team.mcp && reach::tools(ctx.provider, &agent, ctx.cli).is_some();
    let reach = Reach::for_launch(reach_tools, ctx.cli);
    let text = start_text(&team, ctx.settings, reach)?;
    let title = tab_title(&ctx.state.model, ctx.space_id);
    let mut staged = super::super::worker_tabs::stage(&ctx.state.model, ctx.space_id, &title, None)?;
    if staged.root.canonicalize().ok().as_ref() != Some(&staged.root)
        || !(ctx.deps.authorized)(&staged.root)
    {
        return Err("workspace root is no longer authorized".into());
    }
    let launch = prepare_launch(
        ctx.settings,
        &team,
        ctx.provider,
        ctx.command,
        &text,
        resume_plan.as_ref().map(|(id, _)| id.as_str()),
        ctx.cli,
    )?;
    let closed = match &resume_plan {
        Some((_, old_pty)) => usage::replace_leaf_session(
            &mut staged.model,
            &ctx.state.path,
            *old_pty,
            None,
            ctx.host,
            usage::change_time(),
        )
        .unwrap_or_default(),
        None => Vec::new(),
    };
    let tab_id = staged.tab;
    let leaf_id = staged.leaf;
    let root_path = staged.root.clone();
    let started = clock();
    let (pty, ended) =
        (ctx.deps.spawn)(ctx.meta.terminal_window(), tab_id, leaf_id, &root_path, &launch)?;
    let target = match super::super::worker_tabs::bind(&mut staged, ctx.space_id, pty).and_then(
        |target| {
            (ctx.deps.record_target)(&target)?;
            Ok(target)
        },
    ) {
        Ok(target) => target,
        Err(error) => {
            (ctx.deps.rollback)(pty, None);
            return Err(error);
        }
    };
    let before = view_bytes(&ctx.state.model);
    let original = std::mem::replace(&mut ctx.state.model, staged.model);
    let ids = [ctx.space_id.to_owned()];
    if let Err(error) = ctx.state.commit_publish(ctx.stream, &ids, &before) {
        ctx.state.model = original;
        (ctx.deps.rollback)(pty, Some(&target));
        return Err(error);
    }
    let saved_provider = team
        .coordinator
        .as_ref()
        .and_then(|c| c.provider.as_deref())
        .map(str::to_owned);
    if saved_provider.as_deref() != Some(ctx.provider) {
        let mut updated = team.clone();
        let mut coordinator = updated.coordinator.clone().unwrap_or_default();
        // The saved model belongs to the saved provider; drop it on a change.
        if saved_provider.is_some() {
            coordinator.model = None;
        }
        coordinator.provider = Some(ctx.provider.to_owned());
        updated.coordinator = Some(coordinator);
        match team_store::save(ctx.team_path, updated) {
            Ok(saved) => {
                team = saved;
                ctx.host.settings_saved(ctx.space_id, true);
            }
            Err(error) => {
                let current = view_bytes(&ctx.state.model);
                ctx.state.model = original;
                let _ = ctx.state.commit_publish(ctx.stream, &ids, &current);
                (ctx.deps.rollback)(pty, Some(&target));
                return Err(error);
            }
        }
    }
    let model = team.coordinator.as_ref().and_then(|c| c.model.clone());
    ctx.host.coordinators.insert(
        ctx.space_id.to_owned(),
        Coordinator {
            stops: HashMap::new(),
            pane: leaf_id,
            pty,
            tab: tab_id,
            epoch: ctx.meta.orchestration.unwrap_or_default().activation_epoch,
            proposals: HashMap::new(),
            declined: HashMap::new(),
            live: true,
            name: title,
            provider: Some(ctx.provider.to_owned()),
            model,
            started_at: started,
            by_hand: false,
            reach_tools,
            ended_at: None,
            talk: continuation::Talk::new(&root_path.to_string_lossy(), ended)
                .run_by(ctx.provider, &launch),
            paste: launch.manual.then(|| text.clone()),
            paste_state: launch.auto.then_some("typing"),
            allow: None,
            ending_since: None,
        },
    );
    ctx.host
        .coordinator_starts
        .insert(request_key, (payload, tab_id));
    if launch.auto && !(ctx.brief)(pty, &text) {
        ctx.host.coordinator_typed(ctx.space_id, pty, TypeBrief::Stopped);
    }
    usage::record_changes(closed);
    ctx.service.changed(ctx.state);
    let mut response = ctx.host.snapshot(ctx.view);
    response["tabId"] = json!(tab_id);
    Ok(response)
}

pub(super) struct Adopt<'a> {
    pub state: &'a Session,
    pub space_id: &'a str,
    pub team_path: &'a Path,
    pub host: &'a mut Workers,
    pub meta: &'a SpaceMeta,
    pub pane: u32,
    pub target: &'a crate::modules::pty::PaneTarget,
    pub enable: bool,
    /// Freebuff runs there: the person pastes the start text.
    pub freebuff: bool,
    pub settings: &'a Settings,
    pub cli: Option<&'a str>,
}

/// The start text that goes into the terminal, if any.
pub(super) fn adopt(ctx: Adopt<'_>) -> Result<Option<String>, String> {
    let team = team_store::load(ctx.team_path)?;
    if !team.mcp && !ctx.enable {
        return Err("MCP disabled".into());
    }
    let text = if ctx.enable {
        Some(start_text(&team, ctx.settings, Reach::Cli(ctx.cli))?)
    } else {
        None
    };
    let mut coordinator =
        delegation::bind(&ctx.state.model, ctx.meta, ctx.pane, ctx.target, ctx.host)?;
    let text = if ctx.freebuff {
        coordinator.paste = text;
        None
    } else {
        text
    };
    let was_live = ctx
        .host
        .coordinators
        .get(ctx.space_id)
        .is_some_and(|old| old.live);
    if ctx.enable && !team.mcp {
        let mut updated = team.clone();
        updated.mcp = true;
        let saved = team_store::save(ctx.team_path, updated)?;
        ctx.host.settings_saved(ctx.space_id, saved.mcp);
    }
    ctx.host.coordinators.insert(ctx.space_id.to_owned(), coordinator);
    if was_live {
        ctx.host.coordinator_ended(ctx.space_id, clock());
    }
    Ok(text)
}

pub(super) struct Stops<'a> {
    pub state: &'a Session,
    pub space_id: &'a str,
    pub host: &'a mut Workers,
    pub tab_id: u32,
    pub manage: bool,
    pub permissions: Permissions,
    pub pane_present: &'a dyn Fn(u32, u32) -> bool,
    pub stop_pty: &'a dyn Fn(u32) -> Result<(), String>,
}

pub(super) fn stop(ctx: Stops<'_>) -> Result<(), String> {
    if !ctx.manage || !ctx.permissions.allows(Permission::Stop) {
        return Err("permission denied".into());
    }
    let (pane, pty, by_hand, live, tab) = {
        let c = ctx
            .host
            .coordinators
            .get(ctx.space_id)
            .filter(|c| c.tab == ctx.tab_id)
            .ok_or("stale_context")?;
        (c.pane, c.pty, c.by_hand, c.live, c.tab)
    };
    if by_hand || !live {
        return Err("stale_context".into());
    }
    let (terminal, space) = terminal_leaf(&ctx.state.model, tab, pane).ok_or("stale_context")?;
    if terminal.private || space.id != ctx.space_id {
        return Err("stale_context".into());
    }
    if !(ctx.pane_present)(pane, pty) {
        return Err("stale_context".into());
    }
    (ctx.stop_pty)(pty)?;
    let c = ctx
        .host
        .coordinators
        .get_mut(ctx.space_id)
        .ok_or("stale_context")?;
    c.live = false;
    if let Some(allow) = c.allow.take() {
        super::allow::log_allow_end(ctx.space_id, allow.id, "coordinator_stopped");
    }
    Ok(())
}

pub(super) struct StateCtx<'a> {
    pub coordinator: &'a Coordinator,
    pub model: &'a Workspace,
    pub meta: &'a SpaceMeta,
    pub root: &'a str,
    pub settings: &'a Settings,
    pub manage: bool,
    pub permissions: Permissions,
    pub pane_present: &'a dyn Fn(u32, u32) -> bool,
}

/// A process Tyller started ends only when its waiter reaped it; a hand-bound
/// one has no waiter, so its terminal being gone is the end.
fn resume_ended(c: &Coordinator, present: bool) -> bool {
    if c.by_hand {
        !present
    } else {
        c.talk.ended()
    }
}

fn resumable(ctx: &StateCtx<'_>, ended: bool) -> bool {
    if !ended {
        return false;
    }
    let c = ctx.coordinator;
    let Some(provider) = c.provider.as_deref() else {
        return false;
    };
    let Some(id) = resume_id(c, ctx.model, ctx.root, provider) else {
        return false;
    };
    let Ok(agent) = agent_command::resolve(ctx.settings, provider, WORKER_SCOPE) else {
        return false;
    };
    agent_resume::continue_args(provider, &agent, id).is_some()
}

pub(super) fn state(ctx: &StateCtx<'_>) -> Value {
    let c = ctx.coordinator;
    let present = (ctx.pane_present)(c.pane, c.pty);
    let ended = resume_ended(c, present);
    let running = !ended;
    let tab_ok = terminal_leaf(ctx.model, c.tab, c.pane)
        .is_some_and(|(t, m)| !t.private && m.id == ctx.meta.id);
    let can_stop = !c.by_hand
        && running
        && ctx.manage
        && ctx.permissions.allows(Permission::Stop)
        && tab_ok
        && present;
    let can_resume = ended
        && ctx.manage
        && ctx.permissions.allows(Permission::Approve)
        && resumable(ctx, ended);
    let mut value = json!({
        "state": if running {"running"} else {"ended"},
        "tabId": c.tab,
        "pane": c.pane,
        "name": c.name,
        "startedAt": c.started_at,
        "byHand": c.by_hand,
        "canStop": can_stop,
        "canResume": can_resume,
    });
    if let Some(provider) = &c.provider {
        value["provider"] = json!(provider);
    }
    if let Some(model) = &c.model {
        value["model"] = json!(model);
    }
    if ctx.manage {
        if let Some(paste) = &c.paste {
            value["paste"] = json!(paste);
        }
        if let Some(paste_state) = c.paste_state {
            value["pasteState"] = json!(paste_state);
        }
    }
    value
}

pub(super) struct ListCtx<'a> {
    pub host: &'a Workers,
    pub space_id: &'a str,
    pub team: &'a Team,
    pub settings: &'a Settings,
    pub model: &'a Workspace,
    pub meta: &'a SpaceMeta,
    pub root: &'a str,
    pub manage: bool,
    pub permissions: Permissions,
    pub pane_present: &'a dyn Fn(u32, u32) -> bool,
}

/// Per agent, what a start adds to its saved command, for the page to show.
fn added_options(settings: &Settings) -> Value {
    let added = settings.agent_names().into_iter().filter_map(|(id, _)| {
        let agent = agent_command::resolve(settings, &id, WORKER_SCOPE).ok()?;
        let options = without_questions(&agent.program, &agent.args).join(" ");
        (!options.is_empty()).then(|| (id, json!(options)))
    });
    Value::Object(added.collect())
}

/// The agents that will ask in their own tab whether to trust the home folder.
fn trust_asked(settings: &Settings, meta: &SpaceMeta) -> Vec<String> {
    let Some(root) = meta.root.as_deref().filter(|_| meta.env.is_local()) else {
        return Vec::new();
    };
    let asks = |id: &String| {
        agent_command::resolve(settings, id, WORKER_SCOPE)
            .is_ok_and(|agent| asks_for_home(&agent.program, Path::new(root)))
    };
    settings.agent_names().into_iter().map(|(id, _)| id).filter(asks).collect()
}

/// The list while agents are off: only what the page shows before a first start.
pub(super) fn list_off(
    settings: &Settings,
    meta: &SpaceMeta,
    manage: bool,
    permissions: Permissions,
) -> Value {
    json!({
        "runs": [],
        "canManage": manage,
        "canStart": manage && permissions.allows(Permission::Approve),
        "added": added_options(settings),
        "trustAsked": trust_asked(settings, meta),
    })
}

pub(super) fn list_extra(ctx: &ListCtx<'_>) -> Value {
    let mut value = json!({
        "canStart": ctx.manage && ctx.permissions.allows(Permission::Approve),
        "approval": ctx.team.approval_mode().as_str(),
        "canSetApproval": super::allow::may_set_approval(ctx.manage, ctx.permissions),
    });
    value["added"] = added_options(ctx.settings);
    value["trustAsked"] = json!(trust_asked(ctx.settings, ctx.meta));
    if let Some(provider) = ctx.team.coordinator.as_ref().and_then(|c| c.provider.as_deref()) {
        value["lastProvider"] = json!(provider);
    }
    if let Some(coordinator) = ctx.host.coordinators.get(ctx.space_id) {
        value["coordinatorState"] = state(&StateCtx {
            coordinator,
            model: ctx.model,
            meta: ctx.meta,
            root: ctx.root,
            settings: ctx.settings,
            manage: ctx.manage,
            permissions: ctx.permissions,
            pane_present: ctx.pane_present,
        });
        let present = (ctx.pane_present)(coordinator.pane, coordinator.pty);
        if let Some(reach) = coordinator.reach(&ctx.host.contacts, clock(), present) {
            value["coordinatorState"]["reach"] = json!(reach);
        }
        if let Some(allow) = &coordinator.allow {
            value["allowed"] = allow.json();
        }
        value["canAllow"] = json!(
            super::allow::may_allow(ctx.permissions)
                && coordinator.live
                && ctx.team.approval_mode() == super::super::worker_roles::Approval::Ask
        );
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::pty::agent_detect::AgentLink;
    use crate::modules::pty::PaneTarget;
    use crate::modules::workspace_state::worker_roles::CoordinatorSettings;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;
    use tyller_state::workspace::{BootId, Stamp};
    use tyller_state::workspace::{WorkspaceCommand, WorkspaceEnv};

    fn full() -> Permissions {
        Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve)
            .allow(Permission::Takeover)
            .allow(Permission::Stop)
    }

    fn space_model(root: &Path) -> (Workspace, String, SpaceMeta, u64) {
        let mut model = Workspace::new();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: Some(root.to_string_lossy().into_owned()),
                    env: WorkspaceEnv::Local,
                },
                1.0,
            )
            .unwrap();
        let space = model.active_id().unwrap().to_owned();
        let meta = model.spaces()[0].meta.clone();
        let now = meta.orchestration.unwrap_or_default();
        model
            .apply(
                WorkspaceCommand::SetOrchestration {
                    space_id: space.clone(),
                    enabled: true,
                    expected_revision: now.revision,
                    activation_epoch: now.activation_epoch,
                },
                2.0,
            )
            .unwrap();
        let meta = model.spaces()[0].meta.clone();
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        (model, space, meta, epoch)
    }

    struct Rig {
        _dir: tempfile::TempDir,
        root: PathBuf,
        service: WorkspaceService,
        stream: StateStream,
        host: Workers,
        space: String,
        meta: SpaceMeta,
        epoch: u64,
        team_path: PathBuf,
        settings: Settings,
        command: String,
        session: String,
        cli: Option<String>,
        briefs: Arc<std::sync::Mutex<Vec<(u32, String)>>>,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let (model, space, meta, epoch) = space_model(&root);
        let path = dir.path().join("workspace.json");
        let session = Session {
            model,
            path,
            pending_plans: Default::default(),
            generation: 1,
            saved: 0,
            deadline: Instant::now(),
            scheduled: false,
            stamp: Stamp::new(BootId("boot".into())),
            pty_base: None,
        };
        let service = WorkspaceService::default();
        *service.0.session.lock().unwrap() = Some(session);
        let team_path =
            team_store::path(&dir.path().join("workspace.json"), &space, root.to_str().unwrap())
                .unwrap();
        let exe = std::env::current_exe().unwrap();
        let command = format!("'{}'", exe.display());
        let mut settings = Settings::default();
        let patch = json!({"cliAgents": {"stored": {"overrides": {
            "claude": {"command": command},
            "pi": {"command": command},
            "codex": {"command": command},
            "freebuff": {"command": command}
        }}}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        Rig {
            _dir: dir,
            root,
            service,
            stream: StateStream::default(),
            host: Workers::default(),
            space,
            meta,
            epoch,
            team_path,
            settings,
            command,
            session: "sess".into(),
            cli: None,
            briefs: Arc::default(),
        }
    }

    impl Rig {
        fn run_with(
            &mut self,
            request_id: &str,
            provider: &str,
            command: &str,
            resume: bool,
            rights: (bool, Permissions),
            deps: Deps<'_>,
        ) -> Result<Value, String> {
            let (manage, permissions) = rights;
            let service = self.service.clone();
            let space = self.space.clone();
            let epoch = self.epoch;
            let session = self.session.clone();
            let request_id = request_id.to_owned();
            let provider = provider.to_owned();
            let command = command.to_owned();
            let meta = &self.meta;
            let root = self.root.clone();
            let team_path = self.team_path.clone();
            let settings = &self.settings;
            let stream = &self.stream;
            let briefs = self.briefs.clone();
            let cli = self.cli.clone();
            let brief = move |pty: u32, text: &str| {
                briefs.lock().unwrap().push((pty, text.to_owned()));
                true
            };
            let host = &mut self.host;
            service.with_session(|state| {
                let scope = SpaceScope::new("boot", &space, &session).unwrap();
                let view = HostView {
                    scope: &scope,
                    enabled: true,
                    activation_epoch: epoch,
                    permissions: full(),
                    now_ms: 1_000,
                };
                start_run(Start {
                    state,
                    service: &service,
                    stream,
                    meta,
                    space_id: &space,
                    root: root.to_str().unwrap(),
                    team_path: &team_path,
                    host,
                    view: &view,
                    caller_session: &session,
                    settings,
                    manage,
                    permissions,
                    request_id: &request_id,
                    provider: &provider,
                    command: &command,
                    resume,
                    cli: cli.as_deref(),
                    brief: &brief,
                    deps,
                })
            })
        }

        fn run(
            &mut self,
            request_id: &str,
            provider: &str,
            command: &str,
            resume: bool,
            deps: Deps<'_>,
        ) -> Result<Value, String> {
            self.run_with(request_id, provider, command, resume, (true, full()), deps)
        }

        fn model(&self) -> Workspace {
            self.service
                .with_session(|state| Ok(state.model.clone()))
                .unwrap()
        }

        fn team(&self) -> Team {
            team_store::load(&self.team_path).unwrap()
        }

        fn tabs(&self) -> Vec<(u32, String, bool)> {
            self.service
                .with_session(|state| {
                    let space = state
                        .model
                        .spaces()
                        .iter()
                        .find(|s| s.meta.id == self.space)
                        .unwrap();
                    Ok(space
                        .tabs
                        .iter()
                        .map(|t| {
                            let private = match &t.kind {
                                TabKind::Terminal(terminal) => terminal.private,
                                _ => true,
                            };
                            (t.id, t.title.clone(), private)
                        })
                        .collect())
                })
                .unwrap()
        }
    }

    impl Rig {
        /// Makes provider claude a real path named claude, so resume argv works.
        fn use_claude_program(&mut self) {
            let program = self._dir.path().join(if cfg!(windows) { "claude.exe" } else { "claude" });
            std::fs::write(&program, b"#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(
                    &program,
                    std::fs::Permissions::from_mode(0o755),
                )
                .unwrap();
            }
            let command = format!("'{}'", program.display());
            let mut settings = Settings::default();
            let patch = json!({"cliAgents": {"stored": {"overrides": {
                "claude": {"command": command}
            }}}});
            settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
            self.settings = settings;
            self.command = command;
        }
    }

    fn ok_record(_: &Target) -> Result<(), String> {
        Ok(())
    }
    fn noop_rollback(_: u32, _: Option<&Target>) {}
    fn all_authorized(_: &Path) -> bool {
        true
    }

    fn fake_spawn(counter: Arc<AtomicUsize>) -> impl Fn(&str, u32, u32, &Path, &Launch) -> Result<(u32, Ended), String> {
        move |_, _, _, _, _| {
            let pty = 40 + counter.fetch_add(1, Ordering::SeqCst) as u32;
            Ok((pty, Ended::fake(false)))
        }
    }

    fn coordinator(provider: &str, root: &str, live: bool, pty: u32) -> Coordinator {
        Coordinator {
            stops: HashMap::new(),
            pane: 7,
            pty,
            tab: 3,
            epoch: 1,
            proposals: HashMap::new(),
            declined: HashMap::new(),
            live,
            name: "coordinator".into(),
            provider: Some(provider.into()),
            model: None,
            started_at: 0,
            by_hand: false,
            reach_tools: false,
            ended_at: None,
            talk: continuation::Talk::new(root, Ended::fake(live)),
            paste: None,
            paste_state: None,
            allow: None,
            ending_since: None,
        }
    }

    #[test]
    fn old_team_file_loads_and_coordinator_is_validated() {
        let legacy = json!({
            "revision": 2,
            "instructions": "",
            "skills": [],
            "shared": [],
            "roles": [],
            "mcp": true,
            "models": []
        });
        let team: Team = serde_json::from_value(legacy).unwrap();
        assert_eq!(team.coordinator, None);
        assert!(team.validate().is_ok());
        let saved = serde_json::to_value(&team).unwrap();
        assert!(saved.get("coordinator").is_none());
        for bad in [
            CoordinatorSettings { instructions: Some("x".repeat(8193)), ..Default::default() },
            CoordinatorSettings { provider: Some("Bad Id".into()), ..Default::default() },
            CoordinatorSettings { model: Some("-bad".into()), ..Default::default() },
        ] {
            let team = Team { coordinator: Some(bad), ..Default::default() };
            assert!(team.validate().is_err());
        }
        let ok = Team {
            coordinator: Some(CoordinatorSettings {
                provider: Some("claude".into()),
                model: None,
                instructions: Some("x".repeat(8192)),
            }),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
        let saved = serde_json::to_value(&ok).unwrap();
        assert_eq!(saved["coordinator"]["provider"], "claude");
    }

    #[test]
    fn start_text_has_fixed_and_editable_parts_and_names_enabled_agents() {
        let team = Team::default();
        let settings = Settings::default();
        let text = start_text(&team, &settings, Reach::Cli(None)).unwrap();
        assert!(text.contains("You coordinate CLI workers in this Tyller Space"));
        assert!(text.contains(
            "`agent spawn --tab <name> --provider <agent> --brief \"<text>\" --request-id <id> [--title \"<title>\"] [--task <n>]"
        ));
        assert!(text.contains("`tyller task create"), "without a bundled CLI");
        assert!(text.contains("`agent wait`"));
        assert!(text.contains("`agent list`"));
        assert!(text.contains("`task complete`"));
        assert!(text.contains(DEFAULT_INSTRUCTIONS));
        assert!(text.contains("Agents turned on:"));
        assert!(text.contains("claude, codex"));
        let mut named = Settings::default();
        let patch = json!({"cliAgents": {"stored": {"custom": [
            {"id": "custom-5a3i2f3v2v0p", "label": "Command Code", "command": "cmd"},
            {"id": "custom-9z", "label": "Night Shift", "command": "freebuff-auth run auto"}]}}});
        named.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let text = start_text(&team, &named, Reach::Cli(None)).unwrap();
        let pastes = "(the person pastes its task, no setting changes that)";
        let line = format!(
            "freebuff {pastes}, openclaude, commandcode, kilo, command-code, night-shift {pastes}."
        );
        assert!(text.contains(&line) && !text.contains("custom-"), "{text}");
        let custom = Team {
            coordinator: Some(CoordinatorSettings {
                instructions: Some("Do exactly this.".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let text = start_text(&custom, &settings, Reach::Cli(None)).unwrap();
        assert!(text.contains("Do exactly this."));
        assert!(!text.contains(DEFAULT_INSTRUCTIONS));
    }

    #[test]
    fn a_coordinator_gets_exact_arguments_for_new_model_resume_and_owner_arguments() {
        use super::super::super::worker_request::tests::named_settings;
        let dir = tempfile::tempdir().unwrap();
        let cli = "/opt/tyller bin/tyller-cli";
        let quoted = serde_json::to_string(cli).unwrap();
        let text = reach::fixed_start(Reach::Tools(cli));
        let team = |provider: &str, model: Option<&str>| Team {
            mcp: true,
            coordinator: Some(CoordinatorSettings {
                provider: Some(provider.into()),
                model: model.map(Into::into),
                instructions: None,
            }),
            ..Default::default()
        };
        let go = |settings: &Settings,
                  team: &Team,
                  provider: &str,
                  command: &str,
                  resume: Option<&str>| {
            prepare_launch(settings, team, provider, command, &text, resume, Some(cli))
                .unwrap()
                .argv
        };

        let (claude_settings, claude, claude_command) =
            named_settings(dir.path(), "claude", "--verbose --permission-mode plan");
        let claude_config = format!(
            "--mcp-config={{\"mcpServers\":{{\"tyller_pane\":{{\"command\":{quoted},\"args\":[\"mcp\"]}}}}}}"
        );
        let allowed = format!("--allowedTools={}", reach::claude_tools().join(","));
        assert_eq!(
            go(&claude_settings, &team("claude", None), "claude", &claude_command, None),
            [
                claude.as_str(),
                claude_config.as_str(),
                allowed.as_str(),
                "--verbose",
                "--permission-mode",
                "plan",
                text.as_str(),
            ]
        );
        assert_eq!(
            go(&claude_settings, &team("claude", Some("m")), "claude", &claude_command, None),
            [
                claude.as_str(),
                claude_config.as_str(),
                allowed.as_str(),
                "--verbose",
                "--permission-mode",
                "plan",
                "--model",
                "m",
                text.as_str(),
            ]
        );
        assert_eq!(
            go(
                &claude_settings,
                &team("claude", Some("m")),
                "claude",
                &claude_command,
                Some("s-1")
            ),
            [
                claude.as_str(),
                claude_config.as_str(),
                allowed.as_str(),
                "--verbose",
                "--permission-mode",
                "plan",
                "--resume",
                "s-1",
                "--model",
                "m",
                text.as_str(),
            ]
        );

        let (codex_settings, codex, codex_command) =
            named_settings(dir.path(), "codex", "--yolo -c a=b");
        let codex_config = format!(
            "mcp_servers.tyller_pane={{command={quoted},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
        );
        assert_eq!(
            go(&codex_settings, &team("codex", None), "codex", &codex_command, None),
            [
                codex.as_str(),
                "-c",
                codex_config.as_str(),
                "--yolo",
                "-c",
                "a=b",
                text.as_str(),
            ]
        );
        assert_eq!(
            go(&codex_settings, &team("codex", Some("m")), "codex", &codex_command, None),
            [
                codex.as_str(),
                "-c",
                codex_config.as_str(),
                "--yolo",
                "-c",
                "a=b",
                "--model",
                "m",
                text.as_str(),
            ]
        );
        assert_eq!(
            go(
                &codex_settings,
                &team("codex", Some("m")),
                "codex",
                &codex_command,
                Some("s-1")
            ),
            [
                codex.as_str(),
                "-c",
                codex_config.as_str(),
                "resume",
                "--yolo",
                "-c",
                "a=b",
                "s-1",
                "--model",
                "m",
                text.as_str(),
            ]
        );
    }

    #[test]
    fn start_coordinator_gives_claude_the_server_arguments_and_the_tool_text() {
        let mut rig = rig();
        rig.use_claude_program();
        rig.cli = Some("/opt/tyller-cli".into());
        let launches = Arc::new(std::sync::Mutex::new(Vec::new()));
        let spawn = |_: &str, _: u32, _: u32, _: &Path, launch: &Launch| {
            launches.lock().unwrap().push(launch.clone());
            Ok((40, Ended::fake(false)))
        };
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "claude", &rig.command.clone(), false, deps).unwrap();
        let launches = launches.lock().unwrap();
        let launch = &launches[0];
        let quoted = serde_json::to_string("/opt/tyller-cli").unwrap();
        assert_eq!(
            launch.argv[1],
            format!(
                "--mcp-config={{\"mcpServers\":{{\"tyller_pane\":{{\"command\":{quoted},\"args\":[\"mcp\"]}}}}}}"
            )
        );
        assert_eq!(
            launch.argv[2],
            format!("--allowedTools={}", reach::claude_tools().join(","))
        );
        let text = launch.argv.last().unwrap();
        assert!(text.contains("MCP server tyller_pane"), "{text}");
        assert!(text.contains(&format!("run the program {quoted} with agent spawn")), "{text}");
        assert!(!text.contains("`agent spawn"));
    }

    #[test]
    fn a_manual_agent_has_paste_and_an_argv_without_the_text() {
        let mut rig = rig();
        let settings = rig.settings.clone();
        let team = Team::default();
        let text = start_text(&team, &settings, Reach::Cli(None)).unwrap();
        let launch = prepare_launch(&settings, &team, "freebuff", &rig.command, &text, None, None).unwrap();
        assert!(launch.manual && !launch.auto);
        assert!(!launch.argv.join("\0").contains(&reach::fixed_start(Reach::Cli(None))));
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r-manual", "freebuff", &rig.command.clone(), false, deps).unwrap();
        let model = rig.model();
        let coordinator = &rig.host.coordinators[&rig.space];
        assert!(coordinator.paste.as_deref().unwrap().contains("You coordinate CLI workers"));
        assert!(coordinator.paste_state.is_none());
        let shown = state(&StateCtx {
            coordinator,
            model: &model,
            meta: &rig.meta,
            root: rig.root.to_str().unwrap(),
            settings: &rig.settings,
            manage: true,
            permissions: full(),
            pane_present: &|_, _| true,
        });
        assert!(shown["paste"].as_str().unwrap().contains("You coordinate CLI workers"));
        let hidden = state(&StateCtx {
            coordinator,
            model: &model,
            meta: &rig.meta,
            root: rig.root.to_str().unwrap(),
            settings: &rig.settings,
            manage: false,
            permissions: full(),
            pane_present: &|_, _| true,
        });
        assert!(hidden.get("paste").is_none());
        assert!(shown.get("pasteState").is_none() && hidden.get("pasteState").is_none());
    }

    #[test]
    fn an_automatic_coordinator_types_only_from_start_coordinator() {
        let mut rig = rig();
        let command = rig.command.clone();
        let patch = json!({"cliAgents": {"stored": {"custom": [{
            "id": "autoagent", "label": "Auto", "command": command,
            "brief": {"kind": "manual", "auto": true}
        }]}}});
        rig.settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = || Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "autoagent", &rig.command.clone(), false, deps()).unwrap();
        let model = rig.model();
        {
            let coordinator = &rig.host.coordinators[&rig.space];
            assert_eq!(coordinator.paste_state, Some("typing"));
            assert!(coordinator.paste.is_some());
            let shown = state(&StateCtx {
                coordinator,
                model: &model,
                meta: &rig.meta,
                root: rig.root.to_str().unwrap(),
                settings: &rig.settings,
                manage: true,
                permissions: full(),
                pane_present: &|_, _| true,
            });
            assert_eq!(shown["pasteState"], "typing");
            let hidden = state(&StateCtx {
                coordinator,
                model: &model,
                meta: &rig.meta,
                root: rig.root.to_str().unwrap(),
                settings: &rig.settings,
                manage: false,
                permissions: full(),
                pane_present: &|_, _| true,
            });
            assert!(hidden.get("pasteState").is_none());
        }
        let briefs = rig.briefs.lock().unwrap().clone();
        assert_eq!(briefs.len(), 1);
        assert_eq!(briefs[0].0, 40);
        assert!(briefs[0].1.contains("You coordinate CLI workers"));
        rig.run("r1", "autoagent", &rig.command.clone(), false, deps()).unwrap();
        assert_eq!(rig.briefs.lock().unwrap().len(), 1, "a replay types nothing");
    }

    #[test]
    fn missing_rights_refuse_and_do_not_start() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let before = rig.tabs();
        assert_eq!(
            rig.run_with("r1", "claude", &rig.command.clone(), false, (false, full()), Deps {
                spawn: &spawn,
                record_target: &ok_record,
                rollback: &noop_rollback,
                pane_present: &|_, _| true,
                authorized: &all_authorized,
            }).unwrap_err(),
            "permission denied"
        );
        let no_approve = Permissions::none().allow(Permission::Assign);
        assert_eq!(
            rig.run_with("r2", "claude", &rig.command.clone(), false, (true, no_approve), Deps {
                spawn: &spawn,
                record_target: &ok_record,
                rollback: &noop_rollback,
                pane_present: &|_, _| true,
                authorized: &all_authorized,
            }).unwrap_err(),
            "permission denied"
        );
        assert_eq!(spawned.load(Ordering::SeqCst), 0);
        assert_eq!(rig.tabs(), before);
        assert!(rig.host.coordinators.is_empty());
    }

    #[test]
    fn changed_command_and_a_second_start_are_refused() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = || Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        let before = rig.tabs();
        assert_eq!(
            rig.run("bad", "claude", "changed command", false, deps()).unwrap_err(),
            "stale_context"
        );
        assert_eq!(spawned.load(Ordering::SeqCst), 0);
        assert_eq!(rig.tabs(), before);
        rig.run("good", "claude", &rig.command.clone(), false, deps()).unwrap();
        assert_eq!(spawned.load(Ordering::SeqCst), 1);
        let tabs_after = rig.tabs().len();
        assert_eq!(
            rig.run("second", "claude", &rig.command.clone(), false, deps()).unwrap_err(),
            "coordinator_running"
        );
        assert_eq!(spawned.load(Ordering::SeqCst), 1);
        assert_eq!(rig.tabs().len(), tabs_after);
    }

    #[test]
    fn one_process_for_the_same_request_id() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = || Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        let first = rig.run("same", "claude", &rig.command.clone(), false, deps()).unwrap();
        let second = rig.run("same", "claude", &rig.command.clone(), false, deps()).unwrap();
        assert_eq!(first["tabId"], second["tabId"]);
        assert_eq!(spawned.load(Ordering::SeqCst), 1);
        assert_eq!(rig.tabs().iter().filter(|(_, t, _)| t.starts_with("coordinator")).count(), 1);
        assert_eq!(
            rig.run("same", "codex", &rig.command.clone(), false, deps()).unwrap_err(),
            "request_conflict"
        );
    }

    #[test]
    fn from_a_new_space_one_start_is_enough_for_agent_spawn_pending_review() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        let reply = rig.run("r1", "claude", &rig.command.clone(), false, deps).unwrap();
        assert!(reply["tabId"].as_u64().is_some());
        assert!(reply["runs"].is_array());
        let team = rig.team();
        assert!(team.mcp);
        assert_eq!(team.coordinator.as_ref().and_then(|c| c.provider.as_deref()), Some("claude"));
        let coordinator = rig.host.coordinators.get_mut(&rig.space).unwrap();
        assert!(coordinator.eligible(&rig.meta, &team, true));
        assert!(!coordinator.by_hand);
        let result = coordinator
            .propose(
                &json!({"name":"worker-1","provider":"codex","brief":"do the work","requestId":"p1"}),
                &team,
                &rig.settings,
            )
            .unwrap();
        assert_eq!(result["status"], "pending_review");
        let tabs = rig.tabs();
        let new_tab = tabs.iter().find(|(_, title, _)| title.starts_with("coordinator")).unwrap();
        assert_eq!(new_tab.1, "coordinator");
        assert!(!new_tab.2, "the coordinator tab is ordinary, not private");
    }

    #[test]
    fn a_coordinator_has_a_main_tab_of_its_own_beside_workers_of_its_agent() {
        let mut rig = rig();
        let space = rig.space.clone();
        let service = rig.service.clone();
        let worker = |title: &str| {
            service
                .with_session(|state| {
                    let staged =
                        super::super::super::worker_tabs::stage(&state.model, &space, title, Some("codex"))?;
                    state.model = staged.model;
                    Ok(staged.tab)
                })
                .unwrap()
        };
        let one = worker("one");
        let spawn = fake_spawn(Arc::new(AtomicUsize::new(0)));
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "codex", &rig.command.clone(), false, deps).unwrap();
        let two = worker("two");
        let model = rig.model();
        let own = rig.host.coordinators[&rig.space].tab;
        assert_eq!(model.spaces()[0].main_tab_members(own), [own]);
        assert_eq!(model.spaces()[0].main_tab_members(one), [one, two]);
    }

    #[test]
    fn a_failed_spawn_leaves_the_model_as_it_was() {
        let mut rig = rig();
        let spawn = |_: &str, _: u32, _: u32, _: &Path, _: &Launch| Err("spawn failed".to_string());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        let before = rig.model();
        let tabs = rig.tabs();
        let error = rig.run("r1", "claude", &rig.command.clone(), false, deps);
        assert_eq!(error.unwrap_err(), "spawn failed");
        let after = rig.model();
        assert_eq!(view_bytes(&before), view_bytes(&after));
        assert_eq!(rig.tabs(), tabs);
        assert!(rig.host.coordinators.is_empty());
        assert!(rig.host.coordinator_starts.is_empty());
        let team = rig.team();
        assert!(team.mcp, "team.mcp may stay on");
        assert_eq!(team.coordinator, None, "provider is saved only after a successful start");
    }

    #[test]
    fn a_freebuff_terminal_gets_its_start_text_from_the_person() {
        let mut rig = rig();
        let model = rig.model();
        let space = model.spaces().iter().find(|s| s.meta.id == rig.space).unwrap();
        let TabKind::Terminal(terminal) = &space.tabs[0].kind else {
            panic!("initial tab is a terminal");
        };
        let target = PaneTarget { pty_id: 31, owner: Arc::from("main"), link: AgentLink::new() };
        let Rig { service, space: id, team_path, settings, host, meta, .. } = &mut rig;
        let typed = service
            .with_session(|state| {
                adopt(Adopt {
                    state,
                    space_id: id,
                    team_path,
                    host,
                    meta,
                    pane: terminal.active_leaf_id,
                    target: &target,
                    enable: true,
                    freebuff: true,
                    settings,
                    cli: None,
                })
            })
            .unwrap();
        assert_eq!(typed, None, "nothing for the window to insert");
        let kept = rig.host.coordinators[&rig.space].paste.as_deref().unwrap();
        assert!(kept.contains("You coordinate CLI workers"));
    }

    #[test]
    fn bind_with_enable_turns_mcp_on_and_answers_agent_spawn() {
        let mut rig = rig();
        let model = rig.model();
        let space = model.spaces().iter().find(|s| s.meta.id == rig.space).unwrap();
        let tab = &space.tabs[0];
        let TabKind::Terminal(terminal) = &tab.kind else {
            panic!("initial tab is a terminal");
        };
        let pane = terminal.active_leaf_id;
        let target = PaneTarget {
            pty_id: 31,
            owner: Arc::from("main"),
            link: AgentLink::new(),
        };
        let space_id = rig.space.clone();
        let meta = &rig.meta;
        let team_path = rig.team_path.clone();
        let settings = &rig.settings;
        let host = &mut rig.host;
        let text = rig
            .service
            .with_session(|session| {
                adopt(Adopt {
                    state: session,
                    space_id: &space_id,
                    team_path: &team_path,
                    host,
                    meta,
                    pane,
                    target: &target,
                    enable: true,
                    freebuff: false,
                    settings,
                    cli: None,
                })
            })
            .unwrap();
        let text = text.expect("start text is returned");
        assert!(text.contains("You coordinate CLI workers"));
        let team = rig.team();
        assert!(team.mcp);
        assert!(!rig.host.still_coordinator(&rig.space, 31, true));
        let coordinator = rig.host.coordinators.get_mut(&rig.space).unwrap();
        assert!(coordinator.by_hand);
        assert!(coordinator.paste.is_none() && coordinator.paste_state.is_none());
        assert_eq!(coordinator.tab, tab.id);
        assert!(coordinator.eligible(&rig.meta, &team, true));
        let result = coordinator
            .propose(
                &json!({"name":"worker-1","provider":"claude","brief":"existing terminal works","requestId":"p1"}),
                &team,
                &rig.settings,
            )
            .unwrap();
        assert_eq!(result["status"], "pending_review");
        assert!(rig.host.coordinators[&rig.space].by_hand);
        let stopped = Arc::new(AtomicUsize::new(0));
        let counter = stopped.clone();
        let stop_pty = move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        let space_id = rig.space.clone();
        let permissions = full();
        let host = &mut rig.host;
        let error = rig
            .service
            .with_session(|session| {
                stop(Stops {
                    state: session,
                    space_id: &space_id,
                    host,
                    tab_id: tab.id,
                    manage: true,
                    permissions,
                    pane_present: &|_, _| true,
                    stop_pty: &stop_pty,
                })
            });
        assert_eq!(error.unwrap_err(), "stale_context");
        assert_eq!(stopped.load(Ordering::SeqCst), 0);
        assert!(rig.host.coordinators[&rig.space].live);
        assert!(rig.briefs.lock().unwrap().is_empty(), "bindCoordinator types nothing");
    }

    #[test]
    fn stop_refuses_missing_rights_hand_bound_private_and_other_space() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "claude", &rig.command.clone(), false, deps).unwrap();
        let tab = rig.host.coordinators[&rig.space].tab;
        let stopped = Arc::new(AtomicUsize::new(0));
        let present = Arc::new(AtomicBool::new(true));
        let stop_pty = {
            let stopped = stopped.clone();
            let present = present.clone();
            move |_| {
                stopped.fetch_add(1, Ordering::SeqCst);
                present.store(false, Ordering::SeqCst);
                Ok(())
            }
        };
        let pane_present = {
            let present = present.clone();
            move |_, _| present.load(Ordering::SeqCst)
        };
        let worker = super::super::tests::live(&rig.space);
        rig.host.live.insert("worker-1".into(), worker);
        let space_id = rig.space.clone();
        {
            let host = &mut rig.host;
            let error = rig.service.with_session(|session| {
                stop(Stops {
                    state: session,
                    space_id: &space_id,
                    host,
                    tab_id: tab,
                    manage: true,
                    permissions: Permissions::none(),
                    pane_present: &pane_present,
                    stop_pty: &stop_pty,
                })
            });
            assert_eq!(error.unwrap_err(), "permission denied");
            assert_eq!(stopped.load(Ordering::SeqCst), 0);
        }
        let host = &mut rig.host;
        let permissions = full();
        rig.service
            .with_session(|session| {
                stop(Stops {
                    state: session,
                    space_id: &space_id,
                    host,
                    tab_id: tab,
                    manage: true,
                    permissions,
                    pane_present: &pane_present,
                    stop_pty: &stop_pty,
                })
            })
            .unwrap();
        assert_eq!(stopped.load(Ordering::SeqCst), 1);
        assert!(!rig.host.coordinators[&rig.space].live);
        assert!(rig.host.live.contains_key("worker-1"), "workers keep running");

        // A private tab or a tab of another Space is refused.
        let mut rig2 = self::rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig2.run("r1", "claude", &rig2.command.clone(), false, deps).unwrap();
        let tab2 = rig2.host.coordinators[&rig2.space].tab;
        rig2.service
            .with_session(|session| {
                let space = session
                    .model
                    .spaces_mut()
                    .iter_mut()
                    .find(|s| s.meta.id == rig2.space)
                    .unwrap();
                let tab = space.tabs.iter_mut().find(|t| t.id == tab2).unwrap();
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    terminal.private = true;
                }
                Ok(())
            })
            .unwrap();
        let space_id = rig2.space.clone();
        let host = &mut rig2.host;
        let stop_pty = |_| Ok(());
        let error = rig2
            .service
            .with_session(|session| {
                stop(Stops {
                    state: session,
                    space_id: &space_id,
                    host,
                    tab_id: tab2,
                    manage: true,
                    permissions: full(),
                    pane_present: &|_, _| true,
                    stop_pty: &stop_pty,
                })
            });
        assert_eq!(error.unwrap_err(), "stale_context");
        assert!(rig2.host.coordinators[&rig2.space].live);

        // A tab that moved to another Space is refused.
        let mut rig3 = self::rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig3.run("r1", "claude", &rig3.command.clone(), false, deps).unwrap();
        let other_tab = rig3
            .service
            .with_session(|session| {
                session
                    .model
                    .apply(
                        WorkspaceCommand::CreateSpace {
                            name: "B".into(),
                            root: Some(rig3.root.to_string_lossy().into_owned()),
                            env: WorkspaceEnv::Local,
                        },
                        3.0,
                    )
                    .unwrap();
                let space = session.model.spaces().iter().find(|s| s.meta.name == "B").unwrap();
                Ok(space.tabs[0].id)
            })
            .unwrap();
        rig3.host.coordinators.get_mut(&rig3.space).unwrap().tab = other_tab;
        let space_id = rig3.space.clone();
        let host = &mut rig3.host;
        let stop_pty = |_| Ok(());
        let error = rig3
            .service
            .with_session(|session| {
                stop(Stops {
                    state: session,
                    space_id: &space_id,
                    host,
                    tab_id: other_tab,
                    manage: true,
                    permissions: full(),
                    pane_present: &|_, _| true,
                    stop_pty: &stop_pty,
                })
            });
        assert_eq!(error.unwrap_err(), "stale_context");
        assert!(rig3.host.coordinators[&rig3.space].live);
    }

    #[test]
    fn a_started_coordinator_restarts_after_end_with_next_tab_name() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = || Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "claude", &rig.command.clone(), false, deps()).unwrap();
        let tab = rig.host.coordinators[&rig.space].tab;
        let space_id = rig.space.clone();
        let host = &mut rig.host;
        let stop_pty = |_| Ok(());
        rig.service
            .with_session(|session| {
                stop(Stops {
                    state: session,
                    space_id: &space_id,
                    host,
                    tab_id: tab,
                    manage: true,
                    permissions: full(),
                    pane_present: &|_, _| true,
                    stop_pty: &stop_pty,
                })
            })
            .unwrap();
        // A Tyller-started coordinator ends when its old process really ended.
        let root = rig.root.to_str().unwrap().to_owned();
        rig.host.coordinators.get_mut(&rig.space).unwrap().talk =
            continuation::Talk::new(&root, crate::modules::pty::worker::Ended::fake(true));
        let model = rig.model();
        let team = rig.team();
        let ended = state(&StateCtx {
            coordinator: &rig.host.coordinators[&rig.space],
            model: &model,
            meta: &rig.meta,
            root: rig.root.to_str().unwrap(),
            settings: &rig.settings,
            manage: true,
            permissions: full(),
            pane_present: &|_, _| false,
        });
        assert_eq!(ended["state"], "ended");
        rig.run("r2", "claude", &rig.command.clone(), false, deps()).unwrap();
        assert_eq!(spawned.load(Ordering::SeqCst), 2);
        let tab2 = rig.host.coordinators[&rig.space].tab;
        assert_ne!(tab, tab2);
        let title = rig
            .tabs()
            .into_iter()
            .find(|(id, _, _)| *id == tab2)
            .unwrap()
            .1;
        assert_eq!(title, "coordinator-2");
        let team2 = rig.team();
        assert_eq!(team2.mcp, team.mcp);
        assert!(rig.host.coordinators[&rig.space].live);
    }

    #[test]
    fn bind_keeps_its_checks_and_only_enables_on_success() {
        let mut rig = rig();
        let model = rig.model();
        let space = model.spaces().iter().find(|s| s.meta.id == rig.space).unwrap();
        let TabKind::Terminal(terminal) = &space.tabs[0].kind else {
            panic!("initial tab is a terminal");
        };
        let pane = terminal.active_leaf_id;
        let tab_id = space.tabs[0].id;
        let target = PaneTarget {
            pty_id: 31,
            owner: Arc::from("main"),
            link: AgentLink::new(),
        };
        let adopt_try = |rig: &mut Rig, pane: u32, target: &PaneTarget, enable: bool| {
            let space_id = rig.space.clone();
            let meta = &rig.meta;
            let team_path = rig.team_path.clone();
            let settings = &rig.settings;
            let host = &mut rig.host;
            rig.service.with_session(|state| {
                adopt(Adopt {
                    state,
                    space_id: &space_id,
                    team_path: &team_path,
                    host,
                    meta,
                    pane,
                    target,
                    enable,
                    freebuff: false,
                    settings,
                    cli: None,
                })
            })
        };
        assert_eq!(
            adopt_try(&mut rig, pane, &target, false).unwrap_err(),
            "MCP disabled"
        );
        assert!(rig.team().coordinator.is_none());
        assert!(!rig.team().mcp);
        rig.service
            .with_session(|session| {
                let space = session
                    .model
                    .spaces_mut()
                    .iter_mut()
                    .find(|s| s.meta.id == rig.space)
                    .unwrap();
                let tab = space.tabs.iter_mut().find(|t| t.id == tab_id).unwrap();
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    terminal.private = true;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(
            adopt_try(&mut rig, pane, &target, true).unwrap_err(),
            "ineligible terminal"
        );
        assert!(!rig.team().mcp);
        assert!(rig.host.coordinators.is_empty());
        rig.service
            .with_session(|session| {
                let space = session
                    .model
                    .spaces_mut()
                    .iter_mut()
                    .find(|s| s.meta.id == rig.space)
                    .unwrap();
                let tab = space.tabs.iter_mut().find(|t| t.id == tab_id).unwrap();
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    terminal.private = false;
                }
                Ok(())
            })
            .unwrap();
        let wrong_window = PaneTarget {
            owner: Arc::from("other"),
            ..target.clone()
        };
        assert_eq!(
            adopt_try(&mut rig, pane, &wrong_window, true).unwrap_err(),
            "ineligible terminal"
        );
        let worker = super::super::tests::live(&rig.space);
        rig.host.live.insert("w".into(), Live { pty: 31, ..worker });
        assert_eq!(
            adopt_try(&mut rig, pane, &target, true).unwrap_err(),
            "ineligible terminal"
        );
    }

    #[test]
    fn unauthorized_root_refuses_start() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &|_| false,
        };
        let before = rig.tabs();
        assert_eq!(
            rig.run("r1", "claude", &rig.command.clone(), false, deps).unwrap_err(),
            "workspace root is no longer authorized"
        );
        assert_eq!(spawned.load(Ordering::SeqCst), 0);
        assert_eq!(rig.tabs(), before);
        assert!(rig.host.coordinators.is_empty());
    }

    #[test]
    fn session_seen_feeds_the_coordinator_talk() {
        let mut c = coordinator("claude", "/root", true, 9);
        c.provider = None;
        c.by_hand = true;
        c.session_seen(7, 9, "claude", "sess-1");
        assert_eq!(c.provider.as_deref(), Some("claude"));
        assert_eq!(c.talk.session_for("/root"), Some("sess-1"));
        c.session_seen(7, 9, "codex", "sess-2");
        assert_eq!(c.provider.as_deref(), Some("claude"));
        assert_eq!(c.talk.session_for("/root"), Some("sess-1"));
    }

    #[test]
    fn an_ended_coordinator_is_refused_for_commands() {
        let mut rig = rig();
        rig.host
            .coordinators
            .insert(rig.space.clone(), coordinator("claude", rig.root.to_str().unwrap(), false, 7));
        let team = Team { mcp: true, ..Default::default() };
        let ended = &mut rig.host.coordinators.get_mut(&rig.space).unwrap();
        assert!(!ended.eligible(&rig.meta, &team, true));
        ended.live = true;
        ended.talk = continuation::Talk::new(rig.root.to_str().unwrap(), Ended::fake(true));
        assert!(!ended.eligible(&rig.meta, &team, true));
        ended.talk = continuation::Talk::new(rig.root.to_str().unwrap(), Ended::fake(false));
        ended.live = true;
        assert!(ended.eligible(&rig.meta, &team, true));
      }

    #[test]
    fn a_start_in_a_space_with_its_own_window_is_live_and_refuses_a_second_start() {
        let mut rig = rig();
        let view = format!("space-{}", rig.space);
        rig.meta.view = Some(view.clone());
        rig.service
            .with_session(|s| {
                let space = s
                    .model
                    .spaces_mut()
                    .iter_mut()
                    .find(|sp| sp.meta.id == rig.space)
                    .unwrap();
                space.meta.view = Some(view.clone());
                Ok(())
            })
            .unwrap();
        let windows = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = {
            let windows = windows.clone();
            move |window: &str, _: u32, _: u32, _: &Path, _: &Launch| {
                windows.lock().unwrap().push(window.to_owned());
                Ok((40, Ended::fake(false)))
            }
        };
        let deps = || Deps {
            spawn: &record,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "claude", &rig.command.clone(), false, deps()).unwrap();
        let got = windows.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0], view);
        drop(got);
        let model = rig.model();
        let coordinator = &rig.host.coordinators[&rig.space];
        assert!(coordinator.attached_to(&model, &rig.meta, Some(&view)));
        assert!(!coordinator.attached_to(&model, &rig.meta, Some("main")));
        assert_eq!(
            rig.run("r2", "claude", &rig.command.clone(), false, deps()).unwrap_err(),
            "coordinator_running"
        );
        assert_eq!(windows.lock().unwrap().len(), 1);
    }

    #[test]
    fn resume_waits_for_the_old_process_to_end() {
        use crate::modules::pty::worker::Ended;
        let mut rig = rig();
        rig.use_claude_program();
        let root = rig.root.to_str().unwrap().to_owned();
        let mut old = coordinator("claude", &root, false, 9);
        old.talk = continuation::Talk::new(&root, Ended::fake(false));
        old.talk.seen("s-1");
        rig.host.coordinators.insert(rig.space.clone(), old);
        let model = rig.model();
        let meta = rig.meta.clone();
        let settings = rig.settings.clone();
        let space = rig.space.clone();
        let shown_root = root.clone();
        let shown = move |host: &Workers, present: bool| {
            let present = move |_: u32, _: u32| present;
            state(&StateCtx {
                coordinator: &host.coordinators[&space],
                model: &model,
                meta: &meta,
                root: &shown_root,
                settings: &settings,
                manage: true,
                permissions: full(),
                pane_present: &present,
            })
        };
        assert_eq!(shown(&rig.host, false)["state"], "running");
        assert_eq!(shown(&rig.host, false)["canResume"], false);
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = || Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| false,
            authorized: &all_authorized,
        };
        assert_eq!(
            rig.run("resume", "claude", &rig.command.clone(), true, deps()).unwrap_err(),
            "stale_context"
        );
        assert_eq!(spawned.load(Ordering::SeqCst), 0, "the old agent still runs");

        rig.host.coordinators.get_mut(&rig.space).unwrap().talk = {
            let mut talk = continuation::Talk::new(&root, Ended::fake(true));
            talk.seen("s-1");
            talk
        };
        assert_eq!(shown(&rig.host, false)["state"], "ended");
        assert_eq!(shown(&rig.host, false)["canResume"], true);
        rig.run("resume", "claude", &rig.command.clone(), true, deps()).unwrap();
        assert_eq!(spawned.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_hand_bound_coordinator_resumes_after_its_terminal_is_gone() {
        use crate::modules::pty::worker::Ended;
        let mut rig = rig();
        rig.use_claude_program();
        let root = rig.root.to_str().unwrap().to_owned();
        let mut old = coordinator("claude", &root, false, 9);
        old.by_hand = true;
        old.talk = continuation::Talk::new(&root, Ended::fake(false));
        old.talk.seen("s-1");
        rig.host.coordinators.insert(rig.space.clone(), old);
        let model = rig.model();
        let shown = state(&StateCtx {
            coordinator: &rig.host.coordinators[&rig.space],
            model: &model,
            meta: &rig.meta,
            root: &root,
            settings: &rig.settings,
            manage: true,
            permissions: full(),
            pane_present: &|_, _| false,
        });
        assert_eq!(shown["canResume"], true);
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| false,
            authorized: &all_authorized,
        };
        rig.run("resume", "claude", &rig.command.clone(), true, deps).unwrap();
        assert_eq!(spawned.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn another_agent_starts_without_the_saved_model_and_same_agent_keeps_it() {
        let mut rig = rig();
        let launches = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = {
            let launches = launches.clone();
            move |_: &str, _: u32, _: u32, _: &Path, launch: &Launch| {
                launches.lock().unwrap().push(launch.clone());
                Ok((40, Ended::fake(false)))
            }
        };
        let deps = || Deps {
            spawn: &record,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        let mut team = rig.team();
        team.coordinator = Some(CoordinatorSettings {
            provider: Some("claude".into()),
            model: Some("gpt-5".into()),
            instructions: None,
        });
        team_store::save(&rig.team_path, team).unwrap();
        rig.run("first", "claude", &rig.command.clone(), false, deps()).unwrap();
        rig.host.coordinators.get_mut(&rig.space).unwrap().live = false;
        rig.run("second", "codex", &rig.command.clone(), false, deps()).unwrap();
        let launches = launches.lock().unwrap();
        assert!(
            !launches[1].argv.iter().any(|arg| arg == "gpt-5"),
            "codex must not get claude's model: {:?}",
            launches[1].argv
        );
        drop(launches);
        let saved = rig.team().coordinator.unwrap();
        assert_eq!(saved.provider.as_deref(), Some("codex"));
        assert_eq!(saved.model, None, "the model belonged to claude");
    }

    #[test]
    fn the_same_agent_keeps_its_saved_model() {
        let mut rig = rig();
        let launches = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = {
            let launches = launches.clone();
            move |_: &str, _: u32, _: u32, _: &Path, launch: &Launch| {
                launches.lock().unwrap().push(launch.clone());
                Ok((40, Ended::fake(false)))
            }
        };
        let deps = || Deps {
            spawn: &record,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        let mut team = rig.team();
        team.coordinator = Some(CoordinatorSettings {
            provider: Some("claude".into()),
            model: Some("gpt-5".into()),
            instructions: None,
        });
        team_store::save(&rig.team_path, team).unwrap();
        rig.run("first", "claude", &rig.command.clone(), false, deps()).unwrap();
        let launches = launches.lock().unwrap();
        assert!(launches[0].argv.iter().any(|arg| arg == "gpt-5"));
        assert_eq!(rig.team().coordinator.unwrap().model.as_deref(), Some("gpt-5"));
    }

    #[test]
    fn resume_refuses_lost_or_foreign_sessions() {
        let root = "/root";
        let mut talk = continuation::Talk::new(root, Ended::fake(true));
        talk.seen("sess-1");
        let mut old = coordinator("claude", root, false, 9);
        old.talk = talk;
        let model = Workspace::new();
        assert_eq!(resume_id(&old, &model, root, "claude"), Some("sess-1"));
        assert_eq!(resume_id(&old, &model, "/other", "claude"), None, "foreign root");
        assert_eq!(resume_id(&old, &model, root, "codex"), None, "foreign provider");
        old.talk.seen("sess-2");
        assert_eq!(resume_id(&old, &model, root, "claude"), None, "lost session");

        let mut rig = rig();
        let mut lost = coordinator("claude", rig.root.to_str().unwrap(), false, 9);
        lost.talk = continuation::Talk::new(rig.root.to_str().unwrap(), Ended::fake(true));
        lost.talk.seen("s1");
        lost.talk.seen("s2");
        rig.host.coordinators.insert(rig.space.clone(), lost);
        let settings = Settings::default();
        assert_eq!(settings.agent_launch("claude", "local").map(|a| a.command), Some("claude".into()));
        rig.settings = settings;
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| false,
            authorized: &all_authorized,
        };
        let error = rig.run("resume", "claude", "claude", true, deps);
        assert_eq!(error.unwrap_err(), "stale_context");
        assert_eq!(spawned.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_129th_coordinator_start_is_not_refused() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = || Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        for i in 0..129 {
            rig.run(&format!("r{i}"), "claude", &rig.command.clone(), false, deps())
                .unwrap();
            rig.host.coordinators.get_mut(&rig.space).unwrap().live = false;
        }
        assert_eq!(spawned.load(Ordering::SeqCst), 129);
        assert_eq!(rig.host.coordinator_starts.len(), 128, "oldest entries dropped");
        // A recent requestId still answers with its own tab.
        let recent = rig
            .run("r128", "claude", &rig.command.clone(), false, deps())
            .unwrap();
        assert!(recent["tabId"].as_u64().is_some());
        assert_eq!(spawned.load(Ordering::SeqCst), 129);
    }

    #[test]
    fn list_reports_can_start_last_provider_and_coordinator_state_and_child() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned.clone());
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "claude", &rig.command.clone(), false, deps).unwrap();
        let team = rig.team();
        let model = rig.model();
        let present = |_, _| true;
        let extra = list_extra(&ListCtx {
            host: &rig.host,
            space_id: &rig.space,
            team: &team,
            settings: &rig.settings,
            model: &model,
            meta: &rig.meta,
            root: rig.root.to_str().unwrap(),
            manage: true,
            permissions: full(),
            pane_present: &present,
        });
        assert_eq!(extra["canStart"], true);
        assert_eq!(extra["lastProvider"], "claude");
        assert_eq!(extra["added"]["kilo"], "--auto");
        assert_eq!(extra["trustAsked"], json!([]));
        assert!(extra["added"].get("freebuff").is_none() && extra["added"].get("pi").is_none());
        let state = &extra["coordinatorState"];
        assert_eq!(state["state"], "running");
        assert_eq!(state["name"], "coordinator");
        assert_eq!(state["provider"], "claude");
        assert_eq!(state["byHand"], false);
        assert_eq!(state["canStop"], true);
        assert_eq!(state["canResume"], false);
        assert!(state["startedAt"].as_u64().is_some());
        assert!(state.get("paste").is_none());
        let readonly = list_extra(&ListCtx {
            host: &rig.host,
            space_id: &rig.space,
            team: &team,
            settings: &rig.settings,
            model: &model,
            meta: &rig.meta,
            root: rig.root.to_str().unwrap(),
            manage: false,
            permissions: Permissions::none(),
            pane_present: &present,
        });
        assert_eq!(readonly["canStart"], false);
        assert_eq!(readonly["coordinatorState"]["canStop"], false);

        let coordinator_pty = rig.host.coordinators[&rig.space].pty;
        let mut worker = super::super::tests::live(&rig.space);
        worker.coordinator = Some(coordinator_pty);
        rig.host.live.insert("child".into(), worker);
        let scope = SpaceScope::new("boot", &rig.space, "sess").unwrap();
        let view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: rig.epoch,
            permissions: full(),
            now_ms: 1_000,
        };
        assert_eq!(rig.host.snapshot(&view)["runs"][0]["child"], true);
        rig.host.coordinators.get_mut(&rig.space).unwrap().live = false;
        assert_eq!(
            rig.host
                .coordinators
                .get(&rig.space)
                .map(|c| c.live),
            Some(false)
        );
        assert_eq!(rig.host.snapshot(&view)["runs"][0]["child"], false);
    }

    #[test]
    fn the_list_while_agents_are_off_names_the_added_options_and_who_asks_about_the_home() {
        let settings = Settings::default();
        let mut meta = rig().meta;
        let off = list_off(&settings, &meta, true, full());
        assert_eq!(off["trustAsked"], json!([]));
        assert_eq!(off["added"], added_options(&settings));
        assert_eq!(off["added"]["claude"], "--dangerously-skip-permissions");
        assert_eq!(off["canStart"], true);
        let keys: Vec<_> = off.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["added", "canManage", "canStart", "runs", "trustAsked"]);
        for (manage, rights) in [(false, full()), (true, Permissions::none())] {
            assert_eq!(list_off(&settings, &meta, manage, rights)["canStart"], false);
        }
        meta.root = dirs::home_dir().map(|home| home.to_str().unwrap().to_owned());
        let home = list_off(&settings, &meta, true, full());
        // No agent is asked about trust on Windows (`asks_for_home`).
        let asked = if cfg!(windows) { json!([]) } else { json!(["claude", "antigravity"]) };
        assert_eq!(home["trustAsked"], asked);
        meta.env = WorkspaceEnv::Ssh { host: "h".to_owned().try_into().unwrap() };
        assert_eq!(list_off(&settings, &meta, true, full())["trustAsked"], json!([]));
    }

    #[test]
    fn coordinator_state_reports_reach_waiting_missing_connected_and_stopped_early() {
        let mut rig = rig();
        let spawned = Arc::new(AtomicUsize::new(0));
        let spawn = fake_spawn(spawned);
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r1", "claude", &rig.command.clone(), false, deps).unwrap();
        let team = rig.team();
        let model = rig.model();
        let present = |_, _| true;
        let look = |host: &Workers| {
            list_extra(&ListCtx {
                host,
                space_id: &rig.space,
                team: &team,
                settings: &rig.settings,
                model: &model,
                meta: &rig.meta,
                root: rig.root.to_str().unwrap(),
                manage: true,
                permissions: full(),
                pane_present: &present,
            })["coordinatorState"]
                .clone()
        };
        {
            let c = rig.host.coordinators.get_mut(&rig.space).unwrap();
            c.reach_tools = true;
            c.started_at = clock().saturating_sub(1_000);
        }
        assert_eq!(look(&rig.host)["reach"], "waiting");
        let (pty, started) = {
            let c = &rig.host.coordinators[&rig.space];
            (c.pty, c.started_at)
        };
        rig.host.contacts.insert(pty, clock());
        assert_eq!(look(&rig.host)["reach"], "connected");
        rig.host.contacts.clear();
        rig.host.coordinators.get_mut(&rig.space).unwrap().started_at =
            clock().saturating_sub(REACH_WAIT_MS + 1_000);
        assert_eq!(look(&rig.host)["reach"], "missing");

        {
            let c = rig.host.coordinators.get_mut(&rig.space).unwrap();
            c.reach_tools = false;
        }
        assert!(look(&rig.host).get("reach").is_none());
        rig.host.contacts.insert(pty, clock());
        assert_eq!(look(&rig.host)["reach"], "connected");

        {
            let c = rig.host.coordinators.get_mut(&rig.space).unwrap();
            c.reach_tools = true;
            c.started_at = started;
            c.ended_at = Some(started + 5_000);
            c.talk = continuation::Talk::new(
                "",
                crate::modules::pty::worker::Ended::fake(true),
            );
        }
        rig.host.contacts.clear();
        assert_eq!(look(&rig.host)["reach"], "stopped_early");
    }

    #[test]
    fn a_contact_during_spawn_counts_as_connected() {
        let mut rig = rig();
        let seen = Arc::new(std::sync::Mutex::new(None));
        let share = seen.clone();
        let spawn = move |_: &str, _: u32, _: u32, _: &Path, _: &Launch| {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let pty = 41;
            let at = clock();
            *share.lock().unwrap() = Some((pty, at));
            Ok((pty, Ended::fake(false)))
        };
        let deps = Deps {
            spawn: &spawn,
            record_target: &ok_record,
            rollback: &noop_rollback,
            pane_present: &|_, _| true,
            authorized: &all_authorized,
        };
        rig.run("r-time", "claude", &rig.command.clone(), false, deps).unwrap();
        let (pty, at) = seen.lock().unwrap().unwrap();
        rig.host.contacts.insert(pty, at);
        let c = &rig.host.coordinators[&rig.space];
        assert_eq!(c.reach(&rig.host.contacts, clock(), true), Some("connected"));
    }
}

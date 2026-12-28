//! Starting a coordinator in a new tab.

use super::*;

pub(super) const DEFAULT_INSTRUCTIONS: &str =
    "Wait for the person's task. Split it only when parts are independent.";

/// The short names of the agents that are turned on, as an agent reads them,
/// with what it must know about Freebuff.
pub(in super::super) fn agents_line(settings: &Settings) -> String {
    let names: Vec<String> = settings
        .agent_names()
        .into_iter()
        .filter_map(|(id, name)| {
            let launch = settings.agent_launch(&id, WORKER_SCOPE)?;
            Some(
                if tyller_state::settings::starts_freebuff(&id, &launch.command) {
                    format!("{name} (the person pastes its task, no setting changes that)")
                } else {
                    name
                },
            )
        })
        .collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

pub(in super::super) fn start_text(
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
    let text = format!(
        "{}\nAgents turned on: {agents}.\n{editable}",
        reach::fixed_start(reach)
    );
    if text.len() > MAX_PROMPT_BYTES {
        return Err("prompt_too_large".into());
    }
    Ok(text)
}

pub(in super::super) fn tab_title(model: &Workspace, space_id: &str) -> String {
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

// The human-driven entry always runs the official CLI directly. Never start
// an account picker, user wrapper, trust flag, resume or prompt automatically.
pub(super) fn freebuff_enabled(settings: &Settings) -> bool {
    settings
        .agent_launch("freebuff", WORKER_SCOPE)
        .is_some_and(|a| matches!(a.command.as_str(), "freebuff" | "freebuff-auth run auto"))
}

fn local_agent(
    settings: &Settings,
    provider: &str,
) -> Result<agent_command::ResolvedAgent, String> {
    let mut agent =
        agent_command::resolve(settings, provider, WORKER_SCOPE).map_err(|e| e.code())?;
    if provider == "freebuff" && freebuff_enabled(settings) {
        agent.command = "freebuff".into();
        agent.program = agent.command.clone();
        agent.args.clear();
    }
    Ok(agent)
}

pub(in super::super) fn prepare_launch(
    settings: &Settings,
    team: &Team,
    provider: &str,
    command: &str,
    text: &str,
    resume: Option<&str>,
    cli: Option<&str>,
) -> Result<Launch, String> {
    let mut agent = local_agent(settings, provider)?;
    if agent.command != command {
        return Err("stale_context".into());
    }
    let model = team
        .coordinator
        .as_ref()
        .filter(|_| provider != "freebuff")
        .filter(|c| c.provider.is_none() || c.provider.as_deref() == Some(provider))
        .and_then(|c| c.model.as_deref());
    if let Some(model) = model {
        team.check_model(provider, Some(model))?;
    }
    let path = agent
        .env
        .iter()
        .rev()
        .find(|(name, _)| name == "PATH" || cfg!(windows) && name.eq_ignore_ascii_case("PATH"));
    let program = executable(&agent.program, path.map(|(_, value)| value.as_str()))
        .map_err(|e| e.to_string())?;
    agent.program = program;
    if let Some(id) = resume {
        agent.args = agent_resume::continue_args(provider, &agent, id).ok_or("stale_context")?;
    }
    let tools = if team.mcp {
        reach::tools(provider, &agent, cli)
    } else {
        None
    };
    launch(agent, model, text, tools.as_deref().unwrap_or_default()).map_err(|e| e.to_string())
}

pub(in super::super) fn resume_id<'a>(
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

pub(in super::super) struct Start<'a, 'v> {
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

pub(in super::super) fn start_run(ctx: Start<'_, '_>) -> Result<Value, String> {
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
    let agent = local_agent(ctx.settings, ctx.provider)?;
    if ctx.provider == "freebuff" && !ctx.permissions.allows(Permission::Assign) {
        return Err("permission denied".into());
    }
    if ctx.provider == "freebuff" && ctx.resume {
        return Err("unsupported".into());
    }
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
    if !team.mcp && ctx.provider == "freebuff" && freebuff_enabled(ctx.settings) {
        return Err("stale_context".into());
    }
    if !team.mcp {
        team.mcp = true;
        team = team_store::save(ctx.team_path, team)?;
        ctx.host.settings_saved(ctx.space_id, true);
    }
    let reach_tools = team.mcp && reach::tools(ctx.provider, &agent, ctx.cli).is_some();
    let reach = Reach::for_launch(reach_tools, ctx.cli);
    let text = start_text(&team, ctx.settings, reach)?;
    let title = tab_title(&ctx.state.model, ctx.space_id);
    let mut staged =
        super::super::super::worker_tabs::stage(&ctx.state.model, ctx.space_id, &title, None)?;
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
    let (pty, ended) = (ctx.deps.spawn)(
        ctx.meta.terminal_window(),
        tab_id,
        leaf_id,
        &root_path,
        &launch,
    )?;
    let target = match super::super::super::worker_tabs::bind(&mut staged, ctx.space_id, pty)
        .and_then(|target| {
            (ctx.deps.record_target)(&target)?;
            Ok(target)
        }) {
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
    if ctx.provider != "freebuff" && saved_provider.as_deref() != Some(ctx.provider) {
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
    let model = team
        .coordinator
        .as_ref()
        .filter(|_| ctx.provider != "freebuff")
        .and_then(|c| c.model.clone());
    ctx.host.coordinators.insert(
        ctx.space_id.to_owned(),
        Coordinator {
            stops: HashMap::new(),
            pane: leaf_id,
            pty,
            tab: tab_id,
            epoch: ctx.meta.orchestration.unwrap_or_default().activation_epoch,
            board: crate::modules::workspace_state::worker_host::delegation::Board::terminal(
                pty,
                ctx.meta.orchestration.unwrap_or_default().activation_epoch,
            ),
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
            ending_since: None,
        },
    );
    ctx.host
        .coordinator_starts
        .insert(request_key, (payload, tab_id));
    if launch.auto && !(ctx.brief)(pty, &text) {
        ctx.host
            .coordinator_typed(ctx.space_id, pty, TypeBrief::Stopped);
    }
    usage::record_changes(closed);
    ctx.service.changed(ctx.state);
    let mut response = ctx.host.snapshot(ctx.view);
    response["tabId"] = json!(tab_id);
    Ok(response)
}

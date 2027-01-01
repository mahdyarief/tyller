//! Start a coordinator in one step, or let a running agent become one.
use super::super::team_store;
use super::super::usage;
use super::super::worker_request::{fingerprint, WORKER_SCOPE};
use super::super::worker_roles::{Team, MAX_PROMPT_BYTES};
use super::delegation::Coordinator;
use super::*;
use crate::modules::agent_adapters::reach::{self, Reach};
use crate::modules::agent_adapters::trust::asks_for_home;
use crate::modules::agent_adapters::{executable, launch, permission_args, Launch};
use crate::modules::pty::worker::Ended;
use crate::modules::{agent_command, agent_resume};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use tyller_state::settings::Settings;

mod start;

pub(super) use start::*;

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
    ctx.host
        .coordinators
        .insert(ctx.space_id.to_owned(), coordinator);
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
    let can_resume =
        ended && ctx.manage && ctx.permissions.allows(Permission::Approve) && resumable(ctx, ended);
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
    if let Some(account) = c.talk.account().filter(|_| running) {
        value["account"] = json!(account.label);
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
        let options = permission_args(&agent.program, &agent.args, agent.permission).join(" ");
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
    settings
        .agent_names()
        .into_iter()
        .map(|(id, _)| id)
        .filter(asks)
        .collect()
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
        "access": if ctx.team.full_access() {"full"} else {"limited"},
        "approval": ctx.team.approval_mode().as_str(),
        "subWorkerLevels": ctx.team.sub_levels(),
        "planFirst": ctx.team.plan_first,
        "canSetApproval": super::allow::may_set_approval(ctx.manage, ctx.permissions),
    });
    value["added"] = added_options(ctx.settings);
    value["trustAsked"] = json!(trust_asked(ctx.settings, ctx.meta));
    if let Some(provider) = ctx
        .team
        .coordinator
        .as_ref()
        .and_then(|c| c.provider.as_deref())
    {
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
mod tests;

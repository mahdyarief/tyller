use super::*;
use crate::modules::workspace_state::{coordinator_bot, team_store, usage};

// Chat is available before workers are enabled. Expose only the access
// choice in this state, never team instructions or a way to enable workers.
pub(super) fn before_setup(
    app: &AppHandle,
    caller: &Caller,
    req: &Request,
    s: &Session,
    meta: &SpaceMeta,
    permissions: Permissions,
) -> Result<Value, String> {
    let manage = manage(app, caller, req);
    let path = || {
        let (_, root) = usage::local_root(&s.model, &req.space_id)?;
        team_store::path(&s.path, &req.space_id, &root)
    };
    if matches!(req.action, Action::List) {
        let mut list = coordinator::list_off(&agent_settings(app), meta, manage, permissions);
        if let Ok(team) = path().and_then(|p| team_store::load(&p)) {
            list["access"] = json!(if team.full_access() {
                "full"
            } else {
                "limited"
            });
        }
        return Ok(list);
    }
    if matches!(req.action, Action::Board) {
        let mut reply = board::off(meta);
        board::add_window(&mut reply, caller, meta);
        return Ok(reply);
    }
    if !manage
        || meta.orchestration.is_some()
        || req.activation_epoch != 0
        || !matches!(req.action, Action::Settings | Action::SaveSettings { .. })
    {
        return Err("orchestration_disabled".into());
    }
    let path = path()?;
    let mut stored = team_store::load(&path)?;
    if let Action::SaveSettings { team } = &req.action {
        if team.revision != stored.revision || team.access.is_none() {
            return Err("stale_context".into());
        }
        stored.access = team.access;
        stored = coordinator_bot::save_settings(app, caller, &req.space_id, &path, stored)?;
    }
    Ok(json!({"team":Team{access:stored.access,revision:stored.revision,..Team::default()}}))
}

pub(super) fn manage(app: &AppHandle, caller: &Caller, req: &Request) -> bool {
    match caller {
        Caller::Desktop(_) => true,
        Caller::Browser(scope) => browser_manage(
            &app.state::<WebRemoteState>().devices(),
            scope,
            &req.space_id,
        ),
    }
}

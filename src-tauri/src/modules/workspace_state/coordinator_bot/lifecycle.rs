use super::super::{session_ending, worker_host::Caller, Session};
use super::*;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default)]
pub(crate) struct Running(Mutex<HashMap<SpaceKey, (TurnKey, Caller, bool)>>);

pub(super) fn begin(
    app: &AppHandle,
    key: &TurnKey,
    caller: &Caller,
    automatic: bool,
) -> Result<(), String> {
    if session_ending() {
        return Err("host shutting down".into());
    }
    let state = app.state::<Running>();
    let mut map = state.0.lock().map_err(|_| "chat unavailable")?;
    if map.contains_key(&key.space) {
        return Err("turn_busy".into());
    }
    let caller = match caller {
        Caller::Desktop(label) => Caller::Desktop(label.clone()),
        Caller::Browser(scope) => Caller::Browser(scope.clone()),
    };
    map.insert(key.space.clone(), (key.clone(), caller, automatic));
    Ok(())
}

#[cfg(unix)]
pub(super) fn caller(app: &AppHandle, key: &TurnKey) -> Option<Caller> {
    let running = app.state::<Running>();
    let map = running.0.lock().ok()?;
    let (current, caller, _) = map.get(&key.space)?;
    (current == key).then(|| caller.clone())
}

pub(super) fn end(app: &AppHandle, key: &TurnKey) -> Result<(), String> {
    app.state::<Running>()
        .0
        .lock()
        .map_err(|_| "chat unavailable")?
        .retain(|_, (current, _, _)| current != key);
    grant::revoke(app, key)
}

// The bridge already holds the session lock. Never take a writer lock here.
pub(crate) fn current_turn(
    app: &AppHandle,
    session: &Session,
    space: &SpaceKey,
) -> Option<(TurnKey, u64)> {
    if session_ending() {
        return None;
    }
    let state = app.try_state::<Running>()?;
    let active = state.0.lock().ok()?;
    let (key, caller, automatic) = active.get(space)?;
    let (meta, root) = local_root(&session.model, &space.id).ok()?;
    let pref = meta.orchestration.unwrap_or_default();
    if (meta.orchestration.is_some() && !pref.enabled)
        || u64::from(pref.activation_epoch) != key.activation
        || root != space.root
    {
        return None;
    }
    let epoch = match caller {
        Caller::Desktop(label) if meta.window() == label => 0,
        Caller::Browser(scope) if scope.space_ids.contains(&space.id) => {
            let rights = app
                .state::<WebRemoteState>()
                .devices()
                .orchestration_grant(&scope.device_id, scope.grant_epoch, &space.id)?;
            if !can_run_tools(&rights, *automatic) {
                return None;
            }
            scope.grant_epoch
        }
        _ => return None,
    };
    Some((key.clone(), epoch))
}

fn can_run_tools(rights: &OrchestrationGrant, automatic: bool) -> bool {
    rights.view && rights.assign && (!automatic || rights.manage)
}

#[test]
fn view_only_cannot_use_turn_tools_including_mind_maps() {
    let view = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    assert!(!can_run_tools(&view, false));
    assert!(!can_run_tools(&view, true));
}

/// Picks up what the Coordinator still owes, in one Space or in all. A Space that
/// is switched on again starts here, because nobody may open its chat.
pub(in super::super) fn recover(app: &AppHandle, only: Option<&str>) {
    let service = app.state::<WorkspaceService>();
    let Ok(spaces) = service.with_session(|s| {
        Ok(s.model
            .spaces()
            .iter()
            .filter(|space| only.is_none_or(|id| space.meta.id == id))
            .filter_map(|space| {
                let (meta, root) = local_root(&s.model, &space.meta.id).ok()?;
                Some(Context {
                    workspace: s.path.clone(),
                    space: SpaceKey {
                        id: meta.id.clone(),
                        root,
                    },
                    activation: u64::from(meta.orchestration.unwrap_or_default().activation_epoch),
                    caller: Caller::Desktop(meta.window().to_owned()),
                })
            })
            .collect::<Vec<_>>())
    }) else {
        return;
    };
    for context in spaces {
        let kept = journal::directory(&context.workspace, &context.space).is_ok_and(|d| d.is_dir());
        if !kept {
            if super::super::worker_host::next_move::ask_orphans(app, &context).is_err() {
                log::debug!("No open tasks to account for");
            }
        } else if runner::recover(app, context).is_err() {
            log::warn!("Coordinator recovery deferred");
        }
    }
}

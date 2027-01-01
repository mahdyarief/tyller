//! Only a fresh probe followed by a matching admission can mint this permit.
use super::super::*;
use super::Frame;
use crate::modules::workspace_state::task_list;
#[cfg(unix)]
use crate::modules::workspace_state::{team_store, usage};

#[derive(Clone, Debug, PartialEq)]
pub struct Verified(u32, u64);

impl Verified {
    pub fn matches(&self, id: u32, revision: u64) -> bool {
        (self.0, self.1) == (id, revision)
    }
}

pub(in super::super::super) struct Close(Frame, Result<super::git::Version, String>);
pub(in super::super::super) struct Snapshot(pub(in super::super) Frame);

#[cfg(unix)]
pub(in super::super::super) fn prepare_done(
    s: &Session,
    app: &AppHandle,
    owner: Owner,
    args: &Value,
) -> Result<Option<Snapshot>, String> {
    let Owner::Bot(key, epoch) = owner else {
        return Err("permission_denied".into());
    };
    let (meta, root) = usage::local_root(&s.model, &key.id)?;
    let pref = meta.orchestration.unwrap_or_default();
    let team = team_store::load(&team_store::path(&s.path, &key.id, &root)?)?;
    if !team.mcp || !pref.enabled || root != key.root || u64::from(pref.activation_epoch) != epoch {
        return Err("stale_context".into());
    }
    let state = app.state::<Mutex<Workers>>();
    let mut host = state.lock().map_err(|_| "unavailable")?;
    host.ensure_tasklist(&key.id, task_list::tasklist_path(&s.path, &key.id, &root)?);
    let id = u32::try_from(args["task"].as_u64().ok_or("invalid_params")?)
        .map_err(|_| "invalid_params")?;
    let frame = Frame::get(&host.tasklists, &key.id, &root, epoch, &team, id)
        .filter(|f| f.scope.task == id);
    if frame
        .as_ref()
        .is_some_and(|f| Some(f.revision) != args["revision"].as_u64())
    {
        return Err("stale_context".into());
    }
    Ok(frame.map(Snapshot))
}

impl Snapshot {
    pub fn probe(self, registry: &workspace::WorkspaceRegistry) -> Close {
        let result = self.0.close(registry);
        Close(self.0, result)
    }
}

impl Close {
    /// Keep the original version guard as well as rechecking the actual
    /// checkout. A changed index or ref cannot be redeemed by a later read.
    pub(in super::super::super) fn recheck(
        probe: &mut Option<Self>,
        registry: &workspace::WorkspaceRegistry,
    ) -> Result<(), String> {
        let Some(Self(frame, Ok(version))) = probe else {
            return Ok(());
        };
        version
            .confirm(registry)
            .map_err(|p| super::lifecycle::failure(super::Retry::Git(p)))?;
        frame.close(registry)?;
        Ok(())
    }

    pub(in super::super) fn confirm(
        self,
        lists: &mut tasks::TaskLists,
        meta: &SpaceMeta,
        team: &Team,
        registry: &workspace::WorkspaceRegistry,
    ) -> Result<Verified, String> {
        let saved = self.0;
        let epoch = meta
            .orchestration
            .unwrap_or_default()
            .activation_epoch
            .into();
        let id = saved.scope.task;
        let now = Frame::get(
            lists,
            &meta.id,
            meta.root.as_deref().ok_or("no_context")?,
            epoch,
            team,
            id,
        );
        if now.as_ref() != Some(&saved) {
            return Err("stale_context".into());
        }
        let checked = self.1.and_then(|version| {
            version
                .confirm(registry)
                .map_err(|p| super::lifecycle::failure(super::Retry::Git(p)))
        });
        if let Err(reason) = checked {
            use task_list::flow::Phase;
            if saved.flow.current_check(Phase::Review).is_some()
                && saved.flow.current_check(Phase::Test).is_some()
            {
                let mut data = saved.data().clone();
                data.invalidate();
                saved.save(lists, data);
            }
            return Err(reason);
        }
        Ok(Verified(id, saved.revision))
    }
}

/// Failed verification can retire stale checks. Flush after releasing all locks.
pub(in super::super::super) fn flush_refusal(app: &AppHandle, reason: &str) {
    if reason.starts_with("candidate_required:") {
        tasks::flush_tasks(app.state::<Mutex<Workers>>().inner());
        panel_topic::sync(app, None);
    }
}

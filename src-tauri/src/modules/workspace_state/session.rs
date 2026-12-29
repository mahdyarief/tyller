//! The stamp of the workspace and its published topics.

use super::*;

impl Session {
    pub(super) fn publish(&mut self, stream: &StateStream, ids: &[String]) -> bool {
        let mut view = self.model.view();
        view.stamp = Some(self.stamp.clone());
        let mut panes = Vec::new();
        for space in self.model.spaces().iter() {
            for tab in &space.tabs {
                let TabKind::Terminal(terminal) = &tab.kind else {
                    continue;
                };
                collect_pane_projections(
                    space.meta.id.as_str(),
                    tab.id,
                    &terminal.tree,
                    &mut panes,
                );
            }
        }
        view.panes = panes;
        let mut updates = vec![("workspace".into(), Some(serde_json::json!(view)))];
        updates.extend(ids.iter().map(|id| {
            (
                format!("space:{id}"),
                self.model
                    .space_view(id)
                    .map(|view| serde_json::json!(view)),
            )
        }));

        // A deleted Space has no panel left to tell the bell that it is gone.
        for id in ids.iter().filter(|id| self.model.space_view(id).is_none()) {
            stream.work_feed().touched(&format!("workers:{id}"));
        }
        stream.replace_topics(updates)
    }
}

impl Session {
    pub(super) fn commit_publish(
        &mut self,
        stream: &StateStream,
        ids: &[String],
        before: &[u8],
    ) -> Result<bool, String> {
        let changed = view_bytes(&self.model) != before;
        if !changed {
            return Ok(false);
        }
        // overflow check before mutation of stamp: bumped() errors on max
        let _next = self
            .stamp
            .bumped()
            .map_err(|e| LifecycleError::invalid(e.message).to_string())?;
        bump_stamp(self)?;
        self.publish(stream, ids);
        Ok(true)
    }

    pub(super) fn commit_orchestration(
        &mut self,
        stream: &StateStream,
        ids: &[String],
        before: &[u8],
    ) -> Result<bool, String> {
        // Only toggles preserve the terminal's spawn context. Every other
        // change invalidates this range via bump_stamp.
        let earliest = self.pty_base.as_ref().unwrap_or(&self.stamp).clone();
        let changed = self.commit_publish(stream, ids, before)?;
        if changed {
            self.pty_base = Some(earliest);
        }
        Ok(changed)
    }
}

impl WorkspaceService {
    pub(crate) fn subscribe_invalidation(&self) -> watch::Receiver<u64> {
        self.0.invalidation.subscribe()
    }

    pub(crate) fn notify_invalidated(&self) {
        self.0.invalidation.send_modify(|version| *version += 1);
    }

    pub(super) fn with_session<T>(
        &self,
        action: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut slot = self.0.session.lock().unwrap();
        action(slot.as_mut().ok_or("workspace has not booted")?)
    }

    pub(super) fn with_session_access<T>(
        &self,
        action: impl FnOnce(&mut Session) -> Result<T, AccessError>,
    ) -> Result<T, AccessError> {
        let mut slot = self.0.session.lock().unwrap();
        let session = slot
            .as_mut()
            .ok_or_else(|| AccessError::workspace_unavailable("workspace has not booted"))?;
        action(session)
    }
}

/// Canonical bytes of exactly what `publish` would emit (workspace view
/// without stamp, pane projections, every space view),
/// so split/resize/cwd-only changes are not missed by the stamp gate.
/// Delta topics are derived from this at publish time; comparing here
/// keeps overflow pre-check before any mutation.
pub(super) fn view_bytes(model: &Workspace) -> Vec<u8> {
    let mut view = model.view();
    view.stamp = None;
    let mut panes = Vec::new();
    for space in model.spaces().iter() {
        for tab in &space.tabs {
            let TabKind::Terminal(terminal) = &tab.kind else {
                continue;
            };
            collect_pane_projections(space.meta.id.as_str(), tab.id, &terminal.tree, &mut panes);
        }
    }
    view.panes = panes;
    let spaces: Vec<_> = model.spaces().iter().map(|s| s.meta.id.as_str()).collect();
    serde_json::to_vec(&(
        view,
        spaces
            .iter()
            .map(|id| model.space_view(id))
            .collect::<Vec<_>>(),
    ))
    .unwrap_or_default()
}

pub(super) fn new_boot_id() -> BootId {
    // No uuid dependency in the app crate: process-unique boot stamp.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    BootId(format!("boot-{}-{nanos}", std::process::id()))
}

pub(super) fn check_base(stamp: &Stamp, base: &Stamp) -> Result<(), String> {
    if stamp == base {
        return Ok(());
    }
    let current = serde_json::to_string(stamp).unwrap_or_default();
    Err(format!(
        "RevisionConflict: stale base; current stamp is {current}"
    ))
}

pub(super) fn bump_stamp(session: &mut Session) -> Result<(), String> {
    session.stamp = session
        .stamp
        .bumped()
        .map_err(|e| LifecycleError::invalid(e.message).to_string())?;
    session.pty_base = None;
    Ok(())
}

/// True when `base` is the current stamp, or lies in the canonical
/// [pty_base, current] range within the same boot.
pub(super) fn accepts_pty_base(session: &Session, base: &Stamp) -> bool {
    if session.stamp == *base {
        return true;
    }
    let Some(pty_base) = &session.pty_base else {
        return false;
    };
    if pty_base.boot_id != session.stamp.boot_id || base.boot_id != session.stamp.boot_id {
        return false;
    }
    let Ok(base_rev) = base.parse_rev() else {
        return false;
    };
    let Ok(low) = pty_base.parse_rev() else {
        return false;
    };
    let Ok(high) = session.stamp.parse_rev() else {
        return false;
    };
    low <= base_rev && base_rev <= high
}

pub(super) fn parse_stamp(error: &str) -> Option<Stamp> {
    let start = error.find('{')?;
    serde_json::from_str(&error[start..]).ok()
}

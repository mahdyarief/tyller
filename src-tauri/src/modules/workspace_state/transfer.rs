//! Showing a Space in another window.

use super::*;

impl WorkspaceService {
    pub(crate) fn remote_transfer(
        &self,
        app: &AppHandle,
        scope: &AccessScope,
        id: &str,
        label: &str,
        base: &Stamp,
    ) -> Result<(), AccessError> {
        self.with_session_access(|s| {
            if !scope.space_ids.contains(id) {
                return Err(AccessError::denied("space not granted"));
            }
            if &s.stamp != base {
                return Err(AccessError::stale_revision("Workspace changed."));
            }
            self.transfer(app, s, id, label, false)
                .map(|_| ())
                .map_err(|e| AccessError::invalid_request(&e))
        })
    }

    pub(super) fn transfer(
        &self,
        app: &AppHandle,
        s: &mut Session,
        id: &str,
        label: &str,
        activate: bool,
    ) -> Result<u32, String> {
        let before = view_bytes(&s.model);
        let (ids, stayed) = s
            .model
            .transfer_space(id, label, activate, now())
            .map_err(|e| format!("{e:?}"))?;
        if stayed > 0 {
            if let Some(fallback) = s
                .model
                .spaces()
                .iter()
                .find(|s| Some(&s.meta.id) == ids.get(1))
            {
                move_pane_records(app, fallback, id, None);
            }
        }
        if s.commit_publish(&app.state::<StateStream>(), &ids, &before)? {
            self.changed(s);
        }
        Ok(stayed)
    }

    /// Resets every space shown in `label` back to main.
    pub(crate) fn reset_space_views_of(&self, app: &AppHandle, label: &str) {
        let ids = self
            .with_session(|session| {
                session.pending_plans.remove(label);
                let ids = session.model.reset_space_views_of(label);
                if !ids.is_empty() {
                    bump_stamp(session).ok();
                    session.publish(&app.state::<StateStream>(), &ids);
                    self.changed(session);
                }
                Ok(ids)
            })
            .unwrap_or_default();
        let _ = ids;
    }
}

pub(super) fn move_pane_records<R: tauri::Runtime>(
    app: &AppHandle<R>,
    space: &tyller_state::workspace::Space,
    from: &str,
    tab_id: Option<u32>,
) {
    let ptys = app.state::<PtyState>();
    let mut panes = Vec::new();
    for tab in &space.tabs {
        if let TabKind::Terminal(term) = &tab.kind {
            if tab_id.map_or(term.private, |id| tab.id == id) {
                collect_pane_projections(&space.meta.id, tab.id, &term.tree, &mut panes);
            }
        }
    }
    for target in panes.into_iter().filter_map(|pane| pane.target) {
        ptys.move_pane(from, &target);
    }
}

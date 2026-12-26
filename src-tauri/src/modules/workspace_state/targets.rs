//! The live terminal behind each pane.

use super::*;

impl WorkspaceService {
    /// Project every durable pane to its current target status. `new`
    /// permits spawn; a partially-hinted legacy leaf is `disconnected`
    /// until a live backend verifies it via `record_target`.
    pub(crate) fn pane_snapshot(&self) -> Result<(Stamp, Vec<PaneProjection>), LifecycleError> {
        self.project_panes(None)
    }

    pub(crate) fn pane_snapshot_for_open(
        &self,
        base: &Stamp,
    ) -> Result<(Stamp, Vec<PaneProjection>), LifecycleError> {
        self.project_panes(Some(base))
    }

    fn project_panes(
        &self,
        open_base: Option<&Stamp>,
    ) -> Result<(Stamp, Vec<PaneProjection>), LifecycleError> {
        self.with_session(|session| {
            if open_base.is_some_and(|base| !accepts_pty_base(session, base)) {
                return Ok(Err(LifecycleError::conflict(session.stamp.clone())));
            }
            session
                .model
                .ensure_pane_ids()
                .map_err(|e| format!("{e:?}"))?;
            let mut projections = Vec::new();
            for space in session.model.spaces() {
                for tab in &space.tabs {
                    let TabKind::Terminal(terminal) = &tab.kind else {
                        continue;
                    };
                    collect_pane_projections(
                        space.meta.id.as_str(),
                        tab.id,
                        &terminal.tree,
                        &mut projections,
                    );
                }
            }
            Ok(Ok((session.stamp.clone(), projections)))
        })
        .map_err(LifecycleError::invalid)?
    }

    /// Record the live target for a pane after spawn/attach. Rejects
    /// replacing a different live target; no host IO happens under the
    /// workspace lock. Returns the new stamp (bumped once on change).
    pub(crate) fn record_target(
        &self,
        app: &AppHandle,
        base: Stamp,
        target: Target,
    ) -> Result<Stamp, LifecycleError> {
        let space_id = target.pane.space_id.0.clone();
        let out = self.with_session(|session| {
            match bind_target(session, &base, &target)? {
                TargetWrite::Changed => {
                    let _next = session
                        .stamp
                        .bumped()
                        .map_err(|e| LifecycleError::invalid(e.message).to_string())?;
                    bump_stamp(session)?;
                    // Publish before returning so projections never lag the
                    // mutation, then schedule persistence via changed().
                    session.publish(&app.state::<StateStream>(), std::slice::from_ref(&space_id));
                    self.changed(session);
                    Ok(session.stamp.clone())
                }
                TargetWrite::Unchanged => Ok(session.stamp.clone()),
                TargetWrite::NotFound => Err(format!(
                    "unknown pane {} in space {}",
                    target.pane.pane_id.0, target.pane.space_id.0
                )),
                TargetWrite::Conflict => {
                    let err = LifecycleError::stale(format!(
                        "pane {} already has a different live target",
                        target.pane.pane_id.0
                    ));
                    Err(err.to_string())
                }
            }
        });
        out.map_err(|e| {
            if e.starts_with("RevisionConflict") {
                LifecycleError::conflict(parse_stamp(&e).unwrap_or_else(|| base.clone()))
            } else {
                LifecycleError::invalid(e)
            }
        })
    }

    /// Forgets a pane's target whose shell is gone, so the pane is `New` and
    /// opens a fresh shell.
    pub(crate) fn clear_target(&self, app: &AppHandle, target: &Target) -> Result<(), String> {
        let space_id = target.pane.space_id.0.clone();
        self.with_session(|session| {
            let mut cleared = false;
            for space in session.model.spaces_mut() {
                if space.meta.id != space_id {
                    continue;
                }
                for tab in &mut space.tabs {
                    if let TabKind::Terminal(terminal) = &mut tab.kind {
                        cleared |= clear_target_into(&mut terminal.tree, target);
                    }
                }
            }
            if cleared {
                bump_stamp(session)?;
                session.publish(&app.state::<StateStream>(), std::slice::from_ref(&space_id));
                self.changed(session);
            }
            Ok(())
        })
    }
}

fn clear_target_into(node: &mut tyller_state::workspace::PaneNode, target: &Target) -> bool {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            if pane_id.as_ref() != Some(&target.pane.pane_id) || *pty_id != Some(target.pty_id) {
                return false;
            }
            *host_id = None;
            *session_id = None;
            *pty_instance = None;
            *pty_id = None;
            true
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => children
            .iter_mut()
            .any(|child| clear_target_into(child, target)),
    }
}

pub(super) fn collect_pane_projections(
    space_id: &str,
    tab_id: TabId,
    node: &tyller_state::workspace::PaneNode,
    out: &mut Vec<PaneProjection>,
) {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            id,
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let Some(pane_id) = pane_id else { return };
            let pane = PaneKey {
                space_id: DurableSpaceId(space_id.to_owned()),
                pane_id: pane_id.clone(),
            };
            let target = match (host_id, session_id, pty_instance, pty_id) {
                (Some(h), Some(s), Some(p), Some(id)) => Some(Target {
                    pane: pane.clone(),
                    host_id: h.clone(),
                    session_id: s.clone(),
                    pty_instance: p.clone(),
                    pty_id: *id,
                }),
                _ => None,
            };
            let status = if target.is_some() {
                PaneStatus::Available
            } else if host_id.is_some()
                || session_id.is_some()
                || pty_instance.is_some()
                || pty_id.is_some()
            {
                PaneStatus::Disconnected
            } else {
                PaneStatus::New
            };
            out.push(PaneProjection {
                pane,
                tab_id,
                leaf_id: *id,
                target,
                status,
            });
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                collect_pane_projections(space_id, tab_id, child, out);
            }
        }
    }
}

pub(super) enum TargetWrite {
    Changed,
    Unchanged,
    NotFound,
    Conflict,
}

/// The shell starts without the lock, so a tab switch or a rename may come in
/// between. Only the pane itself decides whether the shell still belongs there.
pub(super) fn bind_target(
    session: &mut Session,
    base: &Stamp,
    target: &Target,
) -> Result<TargetWrite, String> {
    if session.stamp.boot_id != base.boot_id {
        check_base(&session.stamp, base)?;
    }
    Ok(write_target(&mut session.model, target))
}

pub(super) fn write_target(model: &mut Workspace, target: &Target) -> TargetWrite {
    for space in model.spaces_mut() {
        if space.meta.id != target.pane.space_id.0 {
            continue;
        }
        for tab in &mut space.tabs {
            let TabKind::Terminal(terminal) = &mut tab.kind else {
                continue;
            };
            match write_target_into(&mut terminal.tree, target) {
                TargetWrite::NotFound => continue,
                other => return other,
            }
        }
        return TargetWrite::NotFound;
    }
    TargetWrite::NotFound
}

fn write_target_into(node: &mut tyller_state::workspace::PaneNode, target: &Target) -> TargetWrite {
    match node {
        tyller_state::workspace::PaneNode::Leaf {
            pane_id,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            if pane_id.as_ref() != Some(&target.pane.pane_id) {
                return TargetWrite::NotFound;
            }
            let existing = match (&*host_id, &*session_id, &*pty_instance, &*pty_id) {
                (Some(h), Some(s), Some(p), Some(id)) => Some(Target {
                    pane: target.pane.clone(),
                    host_id: h.clone(),
                    session_id: s.clone(),
                    pty_instance: p.clone(),
                    pty_id: *id,
                }),
                _ => None,
            };
            if let Some(existing) = &existing {
                if existing == target {
                    return TargetWrite::Unchanged;
                }
                return TargetWrite::Conflict;
            }
            *host_id = Some(target.host_id.clone());
            *session_id = Some(target.session_id.clone());
            *pty_instance = Some(target.pty_instance.clone());
            *pty_id = Some(target.pty_id);
            TargetWrite::Changed
        }
        tyller_state::workspace::PaneNode::Split { children, .. } => {
            for child in children {
                match write_target_into(child, target) {
                    TargetWrite::NotFound => continue,
                    other => return other,
                }
            }
            TargetWrite::NotFound
        }
    }
}

impl WorkspaceService {
    /// Collect paths under the session lock, then let the caller resolve aliases
    /// after releasing it. Include inactive Spaces and cold tabs.
    pub(crate) fn local_tab_paths(&self) -> Result<Vec<PathBuf>, String> {
        self.with_session(|session| {
            let mut paths = Vec::new();
            for space in session.model.spaces() {
                if !space.meta.env.is_local() {
                    continue;
                }
                let root = space.meta.root.as_deref().map(Path::new);
                if let Some(root) = root {
                    paths.push(root.to_owned());
                }
                let mut record = |path: &str| {
                    paths.push(root.unwrap_or(Path::new("")).join(path));
                };
                for tab in &space.tabs {
                    match &tab.kind {
                        TabKind::Terminal(t) => {
                            for id in t.tree.leaf_ids() {
                                if let Some(cwd) = t.tree.leaf_cwd(id) {
                                    record(cwd);
                                }
                            }
                        }
                        TabKind::Editor { path, .. } | TabKind::Markdown { path, .. } => {
                            record(path)
                        }
                        TabKind::GitDiff { repo_root, .. }
                        | TabKind::GitHistory { repo_root }
                        | TabKind::GitCommitFile { repo_root, .. }
                        | TabKind::Review { repo_root } => record(repo_root),
                        TabKind::Preview { .. } => {}
                    }
                }
            }
            Ok(paths)
        })
    }
}

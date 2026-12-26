//! Taking back a terminal that no pane shows.

use super::*;

/// Who is reattaching a detached shell: a desktop window or a granted browser.
#[derive(Clone, Copy)]
pub(crate) enum ReattachOrigin<'a> {
    Window(&'a str),
    Browser {
        space_id: &'a str,
        space_ids: &'a std::collections::BTreeSet<String>,
    },
}

#[derive(Debug)]
pub(super) struct ReattachModelStep {
    pub(super) tab_id: u32,
    pub(super) space_id: String,
    pub(super) leaf_id: u32,
    pub(super) blocks: bool,
    pub(super) target: Target,
}

/// Opens or focuses the tab for a reattached shell and returns it with its Space.
#[allow(clippy::too_many_arguments)]
pub(super) fn reattach_model_step(
    model: &mut Workspace,
    origin: ReattachOrigin<'_>,
    saved: Option<&HostedLeaf>,
    app_id: u32,
    instance: &str,
    window_exists: impl Fn(&str) -> bool,
    now: f64,
) -> Result<ReattachModelStep, String> {
    if let Some(leaf) = saved {
        let space_id = leaf.target.pane.space_id.0.clone();
        let space = model
            .spaces()
            .iter()
            .find(|space| space.meta.id == space_id)
            .ok_or("saved terminal space no longer exists")?;
        let space_window = space.meta.terminal_window().to_owned();
        match origin {
            ReattachOrigin::Window(caller) => {
                if !window_exists(&space_window) {
                    return Err("the original terminal window is unavailable".into());
                }
                if caller != "settings" && caller != space_window {
                    return Err(
                        "the original terminal belongs to a different workspace window".into(),
                    );
                }
            }
            ReattachOrigin::Browser { space_ids, .. } => {
                if !space_ids.contains(&space_id) {
                    return Err("terminal belongs to a space not granted to this device".into());
                }
                if !space.meta.env.is_local() {
                    return Err("a terminal of this computer opens only in a local space".into());
                }
            }
        }
        match origin {
            ReattachOrigin::Window(_) => {
                model
                    .apply_in_window(
                        &space_window,
                        WorkspaceCommand::SwitchSpace {
                            space_id: space_id.clone(),
                        },
                        now,
                    )
                    .map_err(|error| format!("{error:?}"))?;
                model
                    .apply_in_window(
                        &space_window,
                        WorkspaceCommand::FocusTab {
                            tab_id: leaf.tab_id,
                        },
                        now,
                    )
                    .map_err(|error| format!("{error:?}"))?;
            }
            ReattachOrigin::Browser { .. } => {
                model
                    .apply_for_browser(
                        WorkspaceCommand::FocusTab {
                            tab_id: leaf.tab_id,
                        },
                        now,
                    )
                    .map_err(|error| format!("{error:?}"))?;
            }
        }
        return Ok(ReattachModelStep {
            tab_id: leaf.tab_id,
            space_id,
            leaf_id: leaf.leaf_id,
            blocks: leaf.blocks,
            target: leaf.target.clone(),
        });
    }

    let space = match origin {
        ReattachOrigin::Window(caller) => {
            if let Some(space_id) = crate::space_id_from_label(caller) {
                model
                    .spaces()
                    .iter()
                    .find(|space| space.meta.id == space_id)
            } else if caller == "main" {
                model
                    .active_id()
                    .and_then(|id| {
                        model.spaces().iter().find(|space| {
                            space.meta.id == id && space.meta.terminal_window() == "main"
                        })
                    })
                    .or_else(|| {
                        model
                            .spaces()
                            .iter()
                            .find(|space| space.meta.terminal_window() == "main")
                    })
            } else {
                model
                    .active_id()
                    .and_then(|id| model.spaces().iter().find(|space| space.meta.id == id))
            }
            .filter(|space| window_exists(space.meta.terminal_window()))
            .or_else(|| {
                model
                    .spaces()
                    .iter()
                    .find(|space| space.meta.terminal_window() == "main" && window_exists("main"))
            })
            .ok_or("no local workspace space is available to reattach this terminal")?
        }
        ReattachOrigin::Browser {
            space_id,
            space_ids,
        } => {
            if !space_ids.contains(space_id) {
                return Err("space not granted".into());
            }
            model
                .spaces()
                .iter()
                .find(|space| space.meta.id == space_id)
                .ok_or("no local workspace space is available to reattach this terminal")?
        }
    };
    let space_id = space.meta.id.clone();
    let root = space.meta.root.clone();
    let space_window = space.meta.terminal_window().to_owned();
    let local = space.meta.env.is_local();
    if let ReattachOrigin::Browser { .. } = origin {
        if !local {
            return Err("a terminal of this computer opens only in a local space".into());
        }
    }
    if let ReattachOrigin::Window(caller) = origin {
        if caller != "settings" && caller != space_window {
            return Err("the selected workspace belongs to a different window".into());
        }
    }
    let open = WorkspaceCommand::OpenTab {
        space_id: space_id.clone(),
        activate: true,
        tab: OpenTab::Terminal {
            cwd: root,
            blocks: false,
            private: false,
            shell: None,
        },
    };
    let opened = match origin {
        ReattachOrigin::Window(_) => model.apply_in_window(&space_window, open, now),
        ReattachOrigin::Browser { .. } => model.apply_for_browser(open, now),
    };
    let tab_id = opened
        .map_err(|error| format!("{error:?}"))?
        .ok_or("workspace did not create a terminal tab")?;
    let mut panes = Vec::new();
    for tab in model
        .spaces()
        .iter()
        .flat_map(|space| &space.tabs)
        .filter(|tab| tab.id == tab_id)
    {
        if let TabKind::Terminal(terminal) = &tab.kind {
            collect_pane_projections(&space_id, tab_id, &terminal.tree, &mut panes);
        }
    }
    let pane = panes
        .into_iter()
        .next()
        .ok_or("new terminal tab has no pane")?;
    let target = Target {
        pane: pane.pane,
        host_id: HostId(HOSTED_HOST.to_owned()),
        session_id: SessionId(format!("host-{app_id}")),
        pty_instance: tyller_state::workspace::PtyInstanceId(instance.to_owned()),
        pty_id: app_id,
    };
    match write_target(model, &target) {
        TargetWrite::Changed | TargetWrite::Unchanged => {}
        _ => return Err("new terminal pane could not claim the detached session".into()),
    }
    Ok(ReattachModelStep {
        tab_id,
        space_id,
        leaf_id: pane.leaf_id,
        blocks: false,
        target,
    })
}

impl WorkspaceService {
    /// Claims a host terminal and binds it to an existing original pane when
    /// one remains, otherwise creates a normal workspace tab targeting that
    /// same PTY. The workspace mutation is rolled back if the exclusive host
    /// attach fails, so no replacement shell is ever created.
    pub(crate) fn reattach_detached(
        &self,
        app: &AppHandle,
        ptys: &PtyState,
        caller: &str,
        wire_id: u64,
        started_ms: u64,
        instance: &str,
    ) -> Result<u32, String> {
        self.reattach_detached_inner(
            app,
            ptys,
            ReattachOrigin::Window(caller),
            wire_id,
            started_ms,
            instance,
        )
        .map(|(tab_id, _)| tab_id)
    }

    /// Browser reattach: the page's space and any saved pane space must be
    /// granted to the device, and the shell opens in the page's space.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reattach_detached_for_scope(
        &self,
        app: &AppHandle,
        ptys: &PtyState,
        scope: &AccessScope,
        space_id: &str,
        wire_id: u64,
        started_ms: u64,
        instance: &str,
    ) -> Result<(u32, String), String> {
        if !scope.space_ids.contains(space_id) {
            return Err("space not granted".into());
        }
        self.reattach_detached_inner(
            app,
            ptys,
            ReattachOrigin::Browser {
                space_id,
                space_ids: &scope.space_ids,
            },
            wire_id,
            started_ms,
            instance,
        )
    }

    fn reattach_detached_inner(
        &self,
        app: &AppHandle,
        ptys: &PtyState,
        origin: ReattachOrigin<'_>,
        wire_id: u64,
        started_ms: u64,
        instance: &str,
    ) -> Result<(u32, String), String> {
        let app_id = crate::modules::pty::hosted_ids::app_id(wire_id)?;
        let service = self.clone();
        self.with_session(|session| {
            let original = session.model.clone();
            let existing: Vec<_> = hosted_leaves(&session.model)
                .into_iter()
                .filter(|leaf| leaf.target.pty_id == app_id)
                .collect();
            if existing.len() > 1 {
                return Err("terminal ownership is ambiguous across workspace panes".into());
            }
            let saved = existing.into_iter().next();
            if let Some(leaf) = &saved {
                if leaf.private {
                    return Err(
                        "private terminal sessions cannot be listed or reattached here".into(),
                    );
                }
                if leaf.target.pty_instance.as_str() != instance {
                    return Err("saved pane belongs to a different terminal host instance".into());
                }
            }
            let ReattachModelStep {
                tab_id,
                space_id: holding_space,
                leaf_id,
                blocks,
                target,
            } = reattach_model_step(
                &mut session.model,
                origin,
                saved.as_ref(),
                app_id,
                instance,
                |label| app.get_webview_window(label).is_some(),
                now(),
            )?;

            if let Err(error) = crate::modules::pty::hosted_client::attach_detached(
                ptys,
                app,
                "main",
                app_id,
                (Some(leaf_id), Some(tab_id)),
                blocks,
                (started_ms, instance),
            ) {
                session.model = original;
                return Err(error);
            }
            if let Err(error) = ptys.record_workspace_target(target.clone()) {
                ptys.forget_hosted_attachment(app_id, &target);
                session.model = original;
                return Err(error);
            }
            let before = view_bytes(&original);
            if let Err(error) = session.commit_publish(
                &app.state::<StateStream>(),
                std::slice::from_ref(&target.pane.space_id.0),
                &before,
            ) {
                ptys.forget_hosted_attachment(app_id, &target);
                session.model = original;
                return Err(error);
            }
            service.changed(session);
            Ok((tab_id, holding_space))
        })
    }
}

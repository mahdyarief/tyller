//! Prepare a background tab without exposing it to a renderer before PTY admission.
use super::*;

pub(super) struct StagedTab {
    pub model: Workspace,
    pub tab: TabId,
    pub leaf: u32,
    pub root: PathBuf,
}

/// The folder a worker starts in, checked for a local Space.
fn worker_root<'a>(model: &'a Workspace, space_id: &str) -> Result<&'a str, String> {
    let meta = &model
        .spaces()
        .iter()
        .find(|s| s.meta.id == space_id)
        .ok_or("unknown workspace")?
        .meta;
    if !meta.env.is_local() || model.is_remote_preserved(space_id) {
        return Err("worker requires a local workspace".into());
    }
    meta.root
        .as_deref()
        .filter(|p| Path::new(p).is_absolute())
        .ok_or_else(|| "worker requires an absolute workspace root".into())
}

/// The next task of a worker goes on in the tab it already has.
pub(super) fn again(
    original: &Workspace,
    space_id: &str,
    tab: TabId,
    leaf: u32,
) -> Result<StagedTab, String> {
    let root = worker_root(original, space_id)?.into();
    let (terminal, meta) = terminal_leaf(original, tab, leaf).ok_or("missing worker tab")?;
    if terminal.private || meta.id != space_id {
        return Err("worker tab is not in the target workspace".into());
    }
    Ok(StagedTab {
        model: original.clone(),
        tab,
        leaf,
        root,
    })
}

impl StagedTab {
    /// A new process never gets the pane of the old one: its view, its rights
    /// and its session stay behind.
    pub(super) fn renew(&mut self) -> Result<(), String> {
        let cwd = Some(self.root.to_string_lossy().into_owned());
        self.leaf = self
            .model
            .renew_leaf(self.tab, self.leaf, cwd)
            .map_err(|e| format!("{e:?}"))?;
        let mut tabs = self
            .model
            .spaces_mut()
            .iter_mut()
            .flat_map(|s| s.tabs.iter_mut());
        tabs.find(|t| t.id == self.tab)
            .ok_or("missing worker tab")?
            .cold = false;
        Ok(())
    }
}

/// The tab of a new worker, in the main tab of `agent`, its provider id. With
/// `None`, for the coordinator, it is a main tab of its own.
pub(super) fn stage(
    original: &Workspace,
    space_id: &str,
    title: &str,
    agent: Option<&str>,
) -> Result<StagedTab, String> {
    let cwd = worker_root(original, space_id)?;
    stage_at(original, space_id, title, agent, cwd)
}

pub(super) fn stage_at(
    original: &Workspace,
    space_id: &str,
    title: &str,
    agent: Option<&str>,
    cwd: &str,
) -> Result<StagedTab, String> {
    worker_root(original, space_id)?;
    let mut staged = stage_local(original, space_id, Some(title), cwd, false)?;
    staged
        .model
        .place_agent_tab(staged.tab, agent)
        .map_err(|e| format!("{e:?}"))?;
    Ok(staged)
}

pub(super) struct ContinueDeps<'a> {
    pub check_grant: &'a dyn Fn() -> Result<(), String>,
    pub authorized: &'a dyn Fn(&Path) -> bool,
    pub spawn: &'a dyn Fn(&str, TabId, u32) -> Result<u32, String>,
    pub record_target: &'a dyn Fn(&Target) -> Result<(), String>,
    pub rollback: &'a dyn Fn(u32, Option<&Target>),
}

/// Stage, start, bind and publish as one step: the page never sees a tab
/// without its terminal, and a failure keeps the old model.
pub(super) fn admit_continued(
    session: &mut Session,
    stream: &StateStream,
    request: &ContinuedTerminal<'_>,
    deps: ContinueDeps<'_>,
) -> Result<(TabId, u32), String> {
    let ContinuedTerminal {
        space_id,
        cwd,
        granted_root,
        identity,
    } = *request;
    let meta = session
        .model
        .spaces()
        .iter()
        .map(|space| &space.meta)
        .find(|meta| meta.id == space_id)
        .ok_or("Space no longer exists.")?;
    if !meta.env.is_local() || session.model.is_remote_preserved(space_id) {
        return Err("Continuing a session requires a local Space.".into());
    }
    (deps.check_grant)()?;
    if cwd.canonicalize().ok().as_deref() != Some(cwd) {
        return Err("The session folder has changed.".into());
    }
    if let Some(root) = granted_root {
        if meta.root.as_deref() != Some(fs::to_canon(root).as_str())
            || root.canonicalize().ok().as_deref() != Some(root)
            || !cwd.starts_with(root)
            || !(deps.authorized)(cwd)
        {
            return Err("Session access has changed.".into());
        }
    }
    let title = match identity.agent.as_str() {
        "claude" => "Claude Code",
        "codex" => "Codex",
        _ => return Err("Unsupported agent.".into()),
    };
    let window = meta.terminal_window().to_owned();
    let private = granted_root.is_none();
    let staged = stage_local(
        &session.model,
        space_id,
        Some(title),
        &fs::to_canon(cwd),
        private,
    )?;
    publish(session, stream, (space_id, &window), staged, deps)
}

/// A shell in the root of a Space, in a tab like one the person opened.
pub(super) fn admit_shell(
    session: &mut Session,
    stream: &StateStream,
    space_id: &str,
    deps: ContinueDeps<'_>,
) -> Result<(TabId, u32), String> {
    (deps.check_grant)()?;
    let cwd = worker_root(&session.model, space_id)?.to_owned();
    if !(deps.authorized)(Path::new(&cwd)) {
        return Err("workspace root is no longer authorized".into());
    }
    let meta = session.model.spaces().iter().map(|space| &space.meta);
    let window = meta
        .filter(|meta| meta.id == space_id)
        .map(|meta| meta.terminal_window().to_owned())
        .next()
        .ok_or("Space no longer exists.")?;
    let staged = stage_local(&session.model, space_id, None, &cwd, false)?;
    publish(session, stream, (space_id, &window), staged, deps)
}

fn publish(
    session: &mut Session,
    stream: &StateStream,
    (space_id, window): (&str, &str),
    mut staged: StagedTab,
    deps: ContinueDeps<'_>,
) -> Result<(TabId, u32), String> {
    // A revision that cannot grow must fail before a process starts.
    session.stamp.bumped().map_err(|e| e.to_string())?;
    let pty = (deps.spawn)(window, staged.tab, staged.leaf)?;
    let bound = (deps.check_grant)().and_then(|()| {
        let target = bind(&mut staged, space_id, pty)?;
        (deps.record_target)(&target)?;
        Ok(target)
    });
    let target = match bound {
        Ok(target) => target,
        Err(error) => {
            (deps.rollback)(pty, None);
            return Err(error);
        }
    };
    let before = view_bytes(&session.model);
    let tab = staged.tab;
    let original = std::mem::replace(&mut session.model, staged.model);
    if let Err(error) = session.commit_publish(stream, &[space_id.to_owned()], &before) {
        session.model = original;
        (deps.rollback)(pty, Some(&target));
        return Err(error);
    }
    Ok((tab, pty))
}

fn stage_local(
    original: &Workspace,
    space_id: &str,
    title: Option<&str>,
    cwd: &str,
    private: bool,
) -> Result<StagedTab, String> {
    let odd = |t: &str| t.trim().is_empty() || t.len() > 128 || t.chars().any(char::is_control);
    if title.is_some_and(odd) {
        return Err("invalid worker name".into());
    }
    let mut model = original.clone();
    let tab = model
        .apply(
            WorkspaceCommand::OpenTab {
                space_id: space_id.to_owned(),
                activate: false,
                tab: OpenTab::Terminal {
                    cwd: Some(cwd.to_owned()),
                    blocks: false,
                    private,
                    shell: None,
                },
            },
            now(),
        )
        .map_err(|e| format!("{e:?}"))?
        .ok_or("no worker tab")?;
    if let Some(title) = title {
        let title = title.to_owned();
        model
            .apply(WorkspaceCommand::RenameTab { tab_id: tab, title }, now())
            .map_err(|e| format!("{e:?}"))?;
    }
    let target = model
        .spaces_mut()
        .iter_mut()
        .find(|s| s.meta.id == space_id)
        .and_then(|s| s.tabs.iter_mut().find(|t| t.id == tab))
        .ok_or("missing worker tab")?;
    let TabKind::Terminal(terminal) = &target.kind else {
        return Err("not a terminal".into());
    };
    let leaf = terminal.active_leaf_id;
    target.cold = false;
    Ok(StagedTab {
        model,
        tab,
        leaf,
        root: cwd.into(),
    })
}

/// Bind the spawned local PTY to the staged tab before the model is published,
/// so renderers never observe the pane as `New` and spawn a duplicate shell.
pub(super) fn bind(staged: &mut StagedTab, space_id: &str, pty: u32) -> Result<Target, String> {
    let mut panes = Vec::new();
    {
        let space = staged
            .model
            .spaces()
            .iter()
            .find(|s| s.meta.id == space_id)
            .ok_or("unknown workspace")?;
        let tab = space
            .tabs
            .iter()
            .find(|t| t.id == staged.tab)
            .ok_or("worker tab is not in the target workspace")?;
        let TabKind::Terminal(terminal) = &tab.kind else {
            return Err("not a terminal".into());
        };
        collect_pane_projections(space_id, staged.tab, &terminal.tree, &mut panes);
    }
    let pane = panes
        .iter()
        .find(|p| p.leaf_id == staged.leaf)
        .ok_or("worker leaf is missing from the staged tab")?;
    if pane.tab_id != staged.tab || pane.pane.space_id.0 != space_id {
        return Err("worker leaf does not belong to the target workspace tab".into());
    }
    if matches!(pane.status, PaneStatus::Disconnected) {
        return Err("worker pane has a partial terminal target".into());
    }
    let target = Target {
        pane: pane.pane.clone(),
        host_id: HostId("local".into()),
        session_id: SessionId(format!("sess-{pty}")),
        pty_instance: tyller_state::workspace::PtyInstanceId(format!("local-{pty}")),
        pty_id: pty,
    };
    match write_target(&mut staged.model, &target) {
        TargetWrite::Changed | TargetWrite::Unchanged => Ok(target),
        TargetWrite::Conflict => Err("worker pane is already bound to a different terminal".into()),
        TargetWrite::NotFound => Err("worker leaf is not writable".into()),
    }
}

#[test]
fn checkout_changes_with_the_pane_but_the_space_root_stays() {
    let mut model = Workspace::new();
    let root = std::env::current_dir().unwrap();
    let path = root.to_string_lossy().into_owned();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "A".into(),
                root: Some(path.clone()),
                env: WorkspaceEnv::default(),
            },
            1.,
        )
        .unwrap();
    let space = model.active_id().unwrap().to_owned();
    let mut old = stage_at(
        &model,
        &space,
        "worker",
        Some("codex"),
        &format!("{path}/first"),
    )
    .unwrap();
    bind(&mut old, &space, 42).unwrap();
    let mut next = again(&old.model, &space, old.tab, old.leaf).unwrap();
    next.root = root.join("second");
    next.renew().unwrap();
    bind(&mut next, &space, 43).unwrap();
    let (terminal, meta) = terminal_leaf(&next.model, old.tab, next.leaf).unwrap();
    assert_eq!(meta.root.as_ref(), Some(&path));
    assert_ne!(old.leaf, next.leaf);
    assert!(
        matches!(&terminal.tree,tyller_state::workspace::PaneNode::Leaf{cwd:Some(cwd),..} if cwd == &next.root.to_string_lossy())
    );
}

#[cfg(test)]
mod tests;

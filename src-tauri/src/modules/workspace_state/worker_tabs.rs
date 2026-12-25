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
    Ok(StagedTab { model: original.clone(), tab, leaf, root })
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
        let mut tabs = self.model.spaces_mut().iter_mut().flat_map(|s| s.tabs.iter_mut());
        tabs.find(|t| t.id == self.tab).ok_or("missing worker tab")?.cold = false;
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
    let mut staged = stage_local(original, space_id, title, cwd, false)?;
    staged.model.place_agent_tab(staged.tab, agent).map_err(|e| format!("{e:?}"))?;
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
    let ContinuedTerminal { space_id, cwd, granted_root, identity } = *request;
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
    let mut staged = stage_local(&session.model, space_id, title, &fs::to_canon(cwd), private)?;
    // A revision that cannot grow must fail before a process starts.
    session.stamp.bumped().map_err(|e| e.to_string())?;
    let pty = (deps.spawn)(&window, staged.tab, staged.leaf)?;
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
    title: &str,
    cwd: &str,
    private: bool,
) -> Result<StagedTab, String> {
    if title.trim().is_empty() || title.len() > 128 || title.chars().any(char::is_control) {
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
    model
        .apply(
            WorkspaceCommand::RenameTab {
                tab_id: tab,
                title: title.to_owned(),
            },
            now(),
        )
        .map_err(|e| format!("{e:?}"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn local_workspace() -> (Workspace, String, PathBuf) {
        let mut model = Workspace::new();
        let root = std::env::current_dir().unwrap();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: Some(root.to_string_lossy().into_owned()),
                    env: WorkspaceEnv::default(),
                },
                1.,
            )
            .unwrap();
        let space = model.active_id().unwrap().to_owned();
        (model, space, root)
    }

    #[test]
    fn background_workers_are_distinct_even_with_equal_titles() {
        let (model, space, root) = local_workspace();
        let active = model.spaces()[0].active_tab_id;
        let first = stage(&model, &space, "research", Some("codex")).unwrap();
        let second = stage(&first.model, &space, "research", Some("codex")).unwrap();
        assert_eq!(model.spaces()[0].tabs.len(), 1);
        assert_eq!(second.model.spaces()[0].tabs.len(), 3);
        assert_eq!(second.model.spaces()[0].active_tab_id, active);
        assert_eq!(second.model.active_id(), Some(space.as_str()));
        assert_eq!(second.root, root);
        assert_ne!(first.tab, second.tab);
        assert_ne!(first.leaf, second.leaf);
        assert!(terminal_leaf(&second.model, first.tab, first.leaf).is_some());
        assert!(terminal_leaf(&second.model, first.tab, second.leaf).is_none());
        assert!(stage(&model, "missing", "test", None).is_err());
        assert!(stage(&model, &space, "\n", None).is_err());
    }

    /// The titles of every main tab, in the order of the strip.
    fn strip(model: &Workspace) -> Vec<Vec<String>> {
        let space = &model.spaces()[0];
        let mut mains: Vec<Vec<TabId>> = Vec::new();
        for tab in &space.tabs {
            let members = space.main_tab_members(tab.id);
            if !mains.contains(&members) {
                mains.push(members);
            }
        }
        let title = |id| space.tabs.iter().find(|tab| tab.id == id).unwrap().title.clone();
        mains.into_iter().map(|ids| ids.into_iter().map(title).collect()).collect()
    }

    fn reload(model: &Workspace) -> Workspace {
        persistence::load_workspace(&persistence::save_workspace(model).unwrap()).unwrap()
    }

    fn close(model: &mut Workspace, tab_id: TabId) {
        let policy = ClosePolicy { confirm_running_terminal: false };
        let plan = model.close_plan(CloseTarget::Tab { tab_id }, policy, |_| false).unwrap();
        model.apply_close(plan, policy, |_| false).unwrap();
    }

    #[test]
    fn workers_of_one_provider_share_a_main_tab_and_the_coordinator_has_its_own() {
        let (mut model, space, _) = local_workspace();
        let person = model.spaces()[0].active_tab_id;
        let own = "person".to_owned();
        let rename = WorkspaceCommand::RenameTab { tab_id: person.unwrap(), title: own.clone() };
        model.apply(rename, 2.).unwrap();
        let start = |model: &mut Workspace, title: &str, agent: Option<&str>| {
            let staged = stage(model, &space, title, agent).unwrap();
            *model = staged.model;
            staged.tab
        };
        start(&mut model, "coordinator", None);
        start(&mut model, "one", Some("opencode"));
        // A start that fails after its tab was prepared leaves nothing.
        let before = view_bytes(&model);
        drop(stage(&model, &space, "failed", Some("codex")).unwrap());
        assert_eq!(view_bytes(&model), before);
        let codex = start(&mut model, "review", Some("codex"));
        start(&mut model, "two", Some("opencode"));
        // An owner's command that runs opencode has an id, and a main tab, of its own.
        start(&mut model, "mine", Some("custom-1"));
        let shown = |rows: &[&[&str]]| -> Vec<Vec<String>> {
            let rows = rows.iter().map(|row| row.iter().map(|t| t.to_string()).collect());
            std::iter::once(vec![own.clone()]).chain(rows).collect()
        };
        let all = shown(&[&["coordinator"], &["one", "two"], &["review"], &["mine"]]);
        assert_eq!(strip(&model), all);
        assert_eq!(model.spaces()[0].active_tab_id, person, "nothing comes to the front");

        // The runs are gone after a restart, the main tabs of the agents are not.
        let mut again = reload(&model);
        assert_eq!(strip(&again), all);
        start(&mut again, "three", Some("opencode"));
        assert_eq!(strip(&again)[2], ["one", "two", "three"]);

        // It goes with its last tab, and the next worker makes a new one at the end.
        close(&mut model, codex);
        assert_eq!(strip(&model), shown(&[&["coordinator"], &["one", "two"], &["mine"]]));
        start(&mut model, "next", Some("codex"));
        let after = shown(&[&["coordinator"], &["one", "two"], &["mine"], &["next"]]);
        assert_eq!(strip(&model), after);
        assert_eq!(strip(&reload(&model)), after);
    }

    #[test]
    fn a_start_joins_neither_the_main_tab_in_use_nor_a_page_s() {
        let (mut model, space, _) = local_workspace();
        let person = model.spaces()[0].tabs[0].id;
        let first = stage(&model, &space, "one", Some("codex")).unwrap();
        model = first.model;
        // The person looks at the codex tab; the coordinator still stands alone.
        model.apply(WorkspaceCommand::FocusTab { tab_id: first.tab }, 2.).unwrap();
        model = stage(&model, &space, "coordinator", None).unwrap().model;
        model.spaces_mut()[0].use_card_of(person);
        model = stage(&model, &space, "two", Some("codex")).unwrap().model;
        let strip = strip(&model);
        assert_eq!(strip.len(), 3);
        assert_eq!(strip[1..], [vec!["one".to_owned(), "two".into()], vec!["coordinator".into()]]);
        assert_eq!(model.spaces()[0].active_tab_id, Some(first.tab));
    }

    #[test]
    fn the_next_task_gets_a_new_pane_in_the_same_tab() {
        let (model, space, root) = local_workspace();
        let mut first = stage(&model, &space, "worker", Some("codex")).unwrap();
        bind(&mut first, &space, 42).unwrap();
        let mut next = again(&first.model, &space, first.tab, first.leaf).unwrap();
        assert_eq!((next.tab, next.leaf, &next.root), (first.tab, first.leaf, &root));
        next.renew().unwrap();
        assert_ne!(next.leaf, first.leaf);
        bind(&mut next, &space, 43).unwrap();
        let tabs = |m: &Workspace| {
            m.spaces()[0].tabs.iter().map(|t| (t.id, t.title.clone())).collect::<Vec<_>>()
        };
        assert_eq!(tabs(&next.model), tabs(&first.model), "no tab comes or goes");
        assert_eq!(strip(&next.model), strip(&first.model), "in the same main tab");
        assert!(terminal_leaf(&next.model, first.tab, first.leaf).is_none());
        let (terminal, _) = terminal_leaf(&next.model, next.tab, next.leaf).unwrap();
        assert_eq!(terminal.active_leaf_id, next.leaf);
        assert!(again(&next.model, &space, first.tab, first.leaf).is_err());
        assert!(again(&first.model, "other", first.tab, first.leaf).is_err());
    }

    #[test]
    fn bind_projects_local_target_and_rebinds_idempotently() {
        let (model, space, _) = local_workspace();
        let mut staged = stage(&model, &space, "worker", Some("codex")).unwrap();
        let target = bind(&mut staged, &space, 42).unwrap();
        assert_eq!(bind(&mut staged, &space, 42).unwrap(), target);
        assert!(bind(&mut staged, &space, 43).is_err());
        let tab = staged
            .model
            .spaces()
            .iter()
            .flat_map(|s| &s.tabs)
            .find(|t| t.id == staged.tab)
            .unwrap();
        let TabKind::Terminal(terminal) = &tab.kind else {
            panic!("worker tab is not terminal");
        };
        let mut panes = Vec::new();
        collect_pane_projections(&space, staged.tab, &terminal.tree, &mut panes);
        assert_eq!(panes.len(), 1);
        let proj = &panes[0];
        assert_eq!(proj.leaf_id, staged.leaf);
        assert_eq!(proj.tab_id, staged.tab);
        assert_eq!(proj.pane.space_id, DurableSpaceId(space.clone()));
        assert_eq!(proj.status, PaneStatus::Available);
        assert_eq!(proj.target.as_ref(), Some(&target));
        assert_eq!(target.pane, proj.pane);
        assert_eq!(target.host_id, HostId("local".into()));
        assert_eq!(target.session_id, SessionId("sess-42".into()));
        assert_eq!(
            target.pty_instance,
            tyller_state::workspace::PtyInstanceId("local-42".into())
        );
        assert_eq!(target.pty_id, 42);

    }

    #[test]
    fn bind_rejects_missing_space_tab_and_leaf() {
        let (model, space, _) = local_workspace();
        let mut staged = stage(&model, &space, "worker", Some("codex")).unwrap();
        assert!(bind(&mut staged, "missing", 7).is_err());
        let leaf = staged.leaf;
        staged.leaf = leaf.wrapping_add(9999);
        assert!(bind(&mut staged, &space, 7).is_err());
        staged.leaf = leaf;
        staged.tab = staged.tab.wrapping_add(9999);
        assert!(bind(&mut staged, &space, 7).is_err());
    }

    const ID: &str = "made-up-session-id";

    fn continuing(root: Option<&str>) -> Session {
        let mut model = Workspace::new();
        let command = WorkspaceCommand::CreateSpace {
            name: "A".into(),
            root: root.map(str::to_owned),
            env: WorkspaceEnv::default(),
        };
        model.apply(command, 1.).unwrap();
        Session {
            model,
            path: "unused".into(),
            pending_plans: Default::default(),
            generation: 1,
            saved: 0,
            deadline: Instant::now(),
            scheduled: false,
            stamp: Stamp::new(BootId("test-boot".into())),
            pty_base: None,
        }
    }

    /// What a run did: its result, and the terminals it took back.
    fn run(
        session: &mut Session,
        stream: &StateStream,
        cwd: &Path,
        granted_root: Option<&Path>,
        grants: &[bool],
        spawn: Result<u32, String>,
        record: Result<(), String>,
    ) -> (Result<(TabId, u32), String>, Vec<u32>) {
        let identity = tyller_state::workspace::AgentSessionRef {
            agent: "claude".into(),
            session_id: ID.into(),
        };
        let space = session.model.active_id().unwrap().to_owned();
        let request =
            ContinuedTerminal { space_id: &space, cwd, granted_root, identity: &identity };
        let checks = std::cell::Cell::new(0);
        let taken_back = std::cell::RefCell::new(Vec::new());
        let result = admit_continued(
            session,
            stream,
            &request,
            ContinueDeps {
                check_grant: &|| {
                    let at = checks.replace(checks.get() + 1);
                    if grants[at] { Ok(()) } else { Err("revoked".into()) }
                },
                authorized: &|_| true,
                spawn: &|_, _, _| spawn.clone(),
                record_target: &|_| record.clone(),
                rollback: &|pty, _| taken_back.borrow_mut().push(pty),
            },
        );
        (result, taken_back.into_inner())
    }

    #[test]
    fn a_continued_session_is_published_with_its_terminal_and_without_its_id() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for granted in [Some(root.as_path()), None] {
            let mut session = continuing(Some(&fs::to_canon(&root)));
            let stream = StateStream::default();
            let (result, taken_back) =
                run(&mut session, &stream, &root, granted, &[true, true], Ok(42), Ok(()));
            let (tab, pty) = result.unwrap();
            assert_eq!((pty, taken_back), (42, vec![]));
            let shown = session.model.spaces()[0].tabs.iter().find(|t| t.id == tab).unwrap();
            assert_eq!(shown.title, "Claude Code");
            let TabKind::Terminal(terminal) = &shown.kind else { panic!("terminal") };
            assert_eq!(terminal.private, granted.is_none());
            assert!(leaf_ref_in(&session.model, pty).is_none());

            let space = session.model.active_id().unwrap();
            let page = format!(
                "{}{}",
                stream.topic_value("workspace").unwrap(),
                stream.topic_value(&format!("space:{space}")).unwrap()
            );
            assert!(page.contains("local-42"), "the page gets the tab with its terminal");
            let saved = persistence::save_workspace(&session.model).unwrap();
            let saved = String::from_utf8(saved).unwrap();
            assert!(saved.contains("Claude Code"));
            assert!(!page.contains(ID) && !saved.contains(ID));
        }
    }

    #[test]
    fn a_failed_continue_leaves_no_tab_and_no_terminal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let ok = || Ok(());
        let no = |why: &str| why.to_owned();
        let cases = [
            ("spawn", vec![true, true], Err(no("spawn")), ok(), vec![]),
            ("record", vec![true, true], Ok(42), Err(no("record")), vec![42]),
            ("revoked", vec![false], Ok(42), ok(), vec![]),
            ("revoked", vec![true, false], Ok(42), ok(), vec![42]),
        ];
        for (why, grants, spawn, record, expected) in cases {
            let mut session = continuing(Some(&fs::to_canon(&root)));
            let (before, stamp) = (view_bytes(&session.model), session.stamp.clone());
            let stream = StateStream::default();
            let (result, taken_back) =
                run(&mut session, &stream, &root, Some(&root), &grants, spawn, record);
            assert_eq!(result.unwrap_err(), why);
            assert_eq!(taken_back, expected);
            assert_eq!(view_bytes(&session.model), before);
            assert_eq!(session.stamp, stamp);
            assert!(stream.topic_value("workspace").is_none(), "nothing was published");
        }
    }

    #[test]
    fn a_continue_outside_the_granted_root_starts_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (root, other) = (base.join("project"), base.join("project-other"));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&other).unwrap();
        let mut session = continuing(Some(&fs::to_canon(&root)));
        let stream = StateStream::default();
        let mut refused = |cwd: &Path, granted: &Path| {
            let spawn = Err("started".into());
            let run = run(&mut session, &stream, cwd, Some(granted), &[true, true], spawn, Ok(()));
            assert_eq!(run.0.unwrap_err(), "Session access has changed.");
        };
        refused(&other, &root);
        // The Space was given another folder since the list was made.
        refused(&other, &other);
    }
}

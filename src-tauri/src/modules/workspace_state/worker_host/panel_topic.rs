//! `workers:<spaceId>`: tells an open panel that its list has changed.
//!
//! The value is only `{ activationEpoch, revision, waiting }`. The revision
//! comes from comparing what the panel would list, so no call site has to
//! announce it. `waiting` counts the open decisions of the Space; a closed
//! panel asks how many of them are its own.
use super::*;

/// Orders publications; the workers lock is never held while publishing.
static PUBLISH: Mutex<()> = Mutex::new(());

pub(super) struct Panel {
    epoch: u64,
    revision: u64,
    listed: String,
    waiting: usize,
}

impl Panel {
    /// Nothing is published until there was something to list.
    fn value(&self) -> Option<Value> {
        (self.revision > 0)
            .then(|| json!({"activationEpoch":self.epoch,"revision":self.revision,"waiting":self.waiting}))
    }
}

impl Workers {
    /// Everything the panel lists for one Space, as one comparable value.
    fn listed(
        &self,
        space: &str,
        last_provider: Option<&str>,
        approval: &str,
        can_start: bool,
        can_set_approval: bool,
    ) -> Result<String, String> {
        let now = clock();
        let coordinator_pty = self
            .coordinators
            .get(space)
            .filter(|c| c.live)
            .map(|c| c.pty);
        let mut runs: Vec<_> = self
            .live
            .iter()
            .filter(|(_, r)| r.space == space && !r.hidden)
            .map(|(id, r)| {
                let mail = r.inbox.list(id).map_or(0, |m| m.len());
                let file = r.artifact.as_ref().and_then(|a| a.path.as_ref());
                let child = r.coordinator.is_some() && coordinator_pty == r.coordinator;
                (
                    id,
                    &r.name,
                    r.revision,
                    r.task_revision,
                    run_status(r),
                    (&r.report, file),
                    mail,
                    child,
                    (r.paste_state, r.is_free()),
                    r.reach(&self.contacts, now),
                )
            })
            .collect();
        runs.sort();
        let can_allow = self
            .coordinators
            .get(space)
            .is_some_and(|c| c.live && c.allow.is_some());
        let finished: Vec<_> = self
            .tasks
            .finished(space)
            .iter()
            .map(|t| {
                (
                    t.task_id.as_str(),
                    t.state.as_str(),
                    t.ended_at,
                    self.finished_reach.get(&t.task_id).copied(),
                )
            })
            .collect();
        let tasks = self.tasklists.listed(space);
        fingerprint((
            runs,
            finished,
            tasks,
            self.coordinators
                .get(space)
                .map(|c| (c.listed(), c.reach(&self.contacts, now, true))),
            last_provider,
            approval,
            can_start,
            can_set_approval,
            can_allow,
        ))
    }

    fn note(
        &mut self,
        space: &str,
        epoch: u64,
        last_provider: Option<&str>,
        approval: &str,
        can_start: bool,
        can_set_approval: bool,
    ) -> Result<(), String> {
        let listed = self.listed(space, last_provider, approval, can_start, can_set_approval)?;
        let empty =
            Workers::default().listed(space, last_provider, approval, can_start, can_set_approval)?;
        let waiting = self.waiting(space, None);
        let panel = self.panels.entry(space.to_owned()).or_insert(Panel {
            epoch,
            revision: 0,
            listed: empty,
            waiting,
        });
        if panel.listed != listed {
            panel.listed = listed;
            panel.revision += 1;
        }
        panel.epoch = epoch;
        panel.waiting = waiting;
        Ok(())
    }

    /// The expiry to sleep until, unless an earlier or equal one is planned.
    fn plan_wake(&mut self) -> Option<u64> {
        let now = clock();
        let earliest = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let next = self
            .panels
            .keys()
            .filter_map(|space| {
                let coord = self.coordinators.get(space).and_then(|c| {
                    earliest(
                        earliest(c.next_expiry(), c.wake_at(now)),
                        c.reach_wake(&self.contacts, now),
                    )
                });
                let runs = self
                    .live
                    .values()
                    .filter(|r| r.space == *space && !r.hidden)
                    .filter_map(|r| r.reach_wake(&self.contacts, now))
                    .min();
                earliest(coord, runs)
            })
            .min()?;
        if self.wake.is_some_and(|planned| planned <= next) {
            return None;
        }
        self.wake = Some(next);
        self.wake
    }

    /// Bring every known Space up to date. A Space that is off or gone loses
    /// its entry, so its topic loses its value.
    fn sync_panels(
        &mut self,
        model: &Workspace,
        boot: &str,
        opened: Option<&str>,
        workspace_path: Option<&std::path::Path>,
        mut refresh: impl FnMut(&mut Self, &HostView<'_>),
    ) -> Vec<(String, Option<Value>)> {
        let mut ids: Vec<String> = self.panels.keys().cloned().collect();
        ids.extend(opened.filter(|id| !self.panels.contains_key(*id)).map(Into::into));
        ids.into_iter()
            .map(|id| {
                let space = model.spaces().iter().find(|s| s.meta.id == id);
                let pref = space.and_then(|s| s.meta.orchestration).filter(|pref| pref.enabled);
                let scope = SpaceScope::new(boot, &id, "host");
                if let (Some(pref), Ok(scope)) = (pref, scope) {
                    let epoch = u64::from(pref.activation_epoch);
                    let view = HostView {
                        scope: &scope,
                        enabled: true,
                        activation_epoch: epoch,
                        permissions: Permissions::none(),
                        now_ms: clock(),
                    };
                    refresh(self, &view);
                    let team = workspace_path.and_then(|path| {
                        let root = space
                            .and_then(|s| s.meta.root.clone())
                            .unwrap_or_default();
                        let path = super::super::team_store::path(path, &id, &root).ok()?;
                        super::super::team_store::load(&path).ok()
                    });
                    let last_provider = team
                        .as_ref()
                        .and_then(|t| t.coordinator.as_ref())
                        .and_then(|c| c.provider.clone());
                    let approval = team
                        .as_ref()
                        .map(|t| t.approval_mode().as_str())
                        .unwrap_or("ask")
                        .to_owned();
                    let can_start = view.permissions.allows(Permission::Approve);
                    let can_set_approval = view.permissions.allows(Permission::Assign)
                        && view.permissions.allows(Permission::Approve);
                    let _ = self.note(
                        &id,
                        epoch,
                        last_provider.as_deref(),
                        &approval,
                        can_start,
                        can_set_approval,
                    );
                } else {
                    self.panels.remove(&id);
                    self.coordinators.remove(&id);
                    self.exited.retain(|p| p.space != id);
                    if space.is_some() {
                        self.coordinator_ended(&id, clock());
                    } else {
                        self.tasks.forget(&id);
                        self.tasklists.forget(&id);
                    }
                }
                let value = self.panels.get(&id).and_then(Panel::value);
                (topic(&id), value)
            })
            .collect()
    }
}

fn topic(space: &str) -> String {
    format!("workers:{space}")
}

/// Publish what changed. `opened` is a Space that somebody just asked about.
pub(super) fn sync(app: &AppHandle, opened: Option<&str>) {
    publish(app, opened, false);
}

/// The state part of one publication: tasks, live runs, panels and revisions.
pub(super) struct Synced {
    pub updates: Vec<(String, Option<Value>)>,
    pub active: bool,
    pub wake: Option<u64>,
}

/// Updates every known Space from the current state; used by `publish` and by
/// tests that run the real list and revision path without an app.
pub(super) fn sync_host(
    host: &mut Workers,
    model: &Workspace,
    boot: &str,
    opened: Option<&str>,
    workspace_path: Option<&std::path::Path>,
    mut refresh: impl FnMut(&mut Workers, &HostView<'_>),
) -> Synced {
    if let Some(path) = workspace_path {
        for space in model.spaces() {
            let id = space.meta.id.as_str();
            if host.panels.contains_key(id) || opened == Some(id) {
                if let Ok(tasks_path) = super::super::team_store::tasks_path(
                    path,
                    id,
                    space.meta.root.as_deref().unwrap_or_default(),
                ) {
                    host.tasks.ensure(id, tasks_path);
                }
                if let Ok(list_path) = super::super::task_list::tasklist_path(
                    path,
                    id,
                    space.meta.root.as_deref().unwrap_or_default(),
                ) {
                    host.ensure_tasklist(id, list_path);
                }
            }
        }
    }
    let updates = host.sync_panels(model, boot, opened, workspace_path, |host, view| {
        refresh(host, view);
    });
    let active = !host.panels.is_empty();
    let wake = host.plan_wake();
    Synced { updates, active, wake }
}

/// Closes the tabs of workers that were stopped after their report. A tab that
/// is the last of its Space stays.
fn close_ended(app: &AppHandle, s: &mut Session, tabs: Vec<u32>) -> Result<(), String> {
    if tabs.is_empty() {
        return Ok(());
    }
    let before = view_bytes(&s.model);
    let spaces = close_tabs(&mut s.model, tabs);
    if s.commit_publish(&app.state::<StateStream>(), &spaces, &before)? {
        app.state::<WorkspaceService>().changed(s);
    }
    Ok(())
}

fn close_tabs(model: &mut Workspace, tabs: Vec<u32>) -> Vec<String> {
    // The processes are gone already: nothing is left to confirm.
    let policy = ClosePolicy { confirm_running_terminal: false };
    let mut spaces = Vec::new();
    for tab_id in tabs {
        let closed = model
            .close_plan(CloseTarget::Tab { tab_id }, policy, |_| false)
            .and_then(|plan| model.apply_close(plan, policy, |_| false));
        if let Ok(closed) = closed {
            spaces.extend(closed.affected_space_ids);
        }
    }
    spaces
}

/// Returns whether any Space still needs watching. Only the watcher itself
/// may clear `watching`, so there is never a second one.
fn publish(app: &AppHandle, opened: Option<&str>, watcher: bool) -> bool {
    let _order = PUBLISH.lock().unwrap_or_else(|e| e.into_inner());
    let state = app.state::<Mutex<Workers>>();
    let synced = app.state::<WorkspaceService>().with_session(|s| {
        let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
        let synced = sync_host(
            &mut host,
            &s.model,
            s.stamp.boot_id.as_str(),
            opened,
            Some(&s.path),
            |host, view| host.refresh(app, view, &s.model),
        );
        let active = synced.active;
        let start = active && !host.watching;
        if active || watcher {
            host.watching = active;
        }
        let closing = host.tasks.sweep_ended(&s.model);
        drop(host);
        close_ended(app, s, closing)?;
        Ok((synced.updates, active, start, synced.wake))
    });
    tasks::flush_tasks(state.inner());
    let Ok((updates, active, start, wake)) = synced else {
        return false;
    };
    let stream = app.state::<StateStream>();
    for (topic, value) in updates {
        if stream.replace_topics([(topic.clone(), value)]) {
            stream.touch_remote_topic(&topic);
        }
    }
    if start {
        watch(app.clone());
    }
    if let Some(at) = wake {
        expire_at(app.clone(), at);
    }
    active
}

/// Sleeps once until a waiting decision expires, so it is not counted for ever.
fn expire_at(app: AppHandle, at: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(at.saturating_sub(clock()))).await;
        let _ = fs::blocking(move || {
            if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
                host.wake = host.wake.filter(|planned| *planned != at);
            }
            sync(&app, None);
            Ok(())
        })
        .await;
    });
}

/// Worker exits, tab changes and the off switch happen without a worker
/// request. This sleeps on the existing change signals and ends with the last
/// Space that has orchestration on.
fn watch(app: AppHandle) {
    let mut workspace = app.state::<WorkspaceService>().subscribe_invalidation();
    let mut pty = app.state::<PtyState>().subscribe_invalidation();
    tauri::async_runtime::spawn(async move {
        loop {
            let changed = tokio::select! {
                changed = workspace.changed() => changed,
                changed = pty.changed() => changed,
            };
            let app = app.clone();
            let active = fs::blocking(move || Ok(publish(&app, None, true))).await;
            if changed.is_err() || active != Ok(true) {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::tests::live;
    use super::*;
    use tyller_state::workspace::pane::{PaneAction, SplitDir};
    use tyller_state::workspace::PaneNode;

    fn space(model: &mut Workspace, name: &str) -> String {
        let (name, root) = (name.into(), None);
        let env = WorkspaceEnv::default();
        model.apply(WorkspaceCommand::CreateSpace { name, root, env }, 1.).unwrap();
        model.active_id().unwrap().to_owned()
    }

    fn toggle(model: &mut Workspace, id: &str, enabled: bool) {
        let meta = &model.spaces().iter().find(|s| s.meta.id == id).unwrap().meta;
        let now = meta.orchestration.unwrap_or_default();
        let command = WorkspaceCommand::SetOrchestration {
            space_id: id.into(),
            enabled,
            expected_revision: now.revision,
            activation_epoch: now.activation_epoch,
        };
        model.apply(command, 2.).unwrap();
    }

    fn sync(host: &mut Workers, model: &Workspace, opened: &str) -> Option<Value> {
        let updates = host.sync_panels(model, "boot", Some(opened), None, |_, _| {});
        updates.into_iter().find(|(t, _)| *t == topic(opened)).unwrap().1
    }

    fn sync_path(
        host: &mut Workers,
        model: &Workspace,
        opened: &str,
        path: &std::path::Path,
    ) -> Option<Value> {
        let updates =
            host.sync_panels(model, "boot", Some(opened), Some(path), |_, _| {});
        updates.into_iter().find(|(t, _)| *t == topic(opened)).unwrap().1
    }

    fn rebind(model: &mut Workspace, tab: u32, pty: u32) {
        let tabs = model.spaces_mut().iter_mut().flat_map(|s| &mut s.tabs);
        for tab in tabs.filter(|t| t.id == tab) {
            if let TabKind::Terminal(terminal) = &mut tab.kind {
                if let PaneNode::Leaf { pty_id, .. } = &mut terminal.tree {
                    *pty_id = Some(pty);
                }
            }
        }
    }

    fn bound_workers() -> (Workers, Workspace, SpaceScope, [String; 2]) {
        let (host, mut model, scope, ids) = super::super::tests::two_live_workers();
        for run in host.live.values() {
            rebind(&mut model, run.tab, run.pty);
        }
        (host, model, scope, ids)
    }

    /// One worker leaves; says whether its tab is open after the sweep and what
    /// the web is told about it.
    fn leave(
        state: Option<&'static str>,
        change: impl FnOnce(&mut Live),
        edit: impl FnOnce(&mut Workspace, u32, u32),
    ) -> (bool, Option<Value>, Workers) {
        let (mut host, mut model, scope, [a, _]) = bound_workers();
        let view = super::super::tests::host_view(&scope);
        let run = host.live.get_mut(&a).unwrap();
        change(run);
        let (tab, pane) = (run.tab, run.pane);
        edit(&mut model, tab, pane);
        assert!(host.keeps_exited(&model, pane) || terminal_leaf(&model, tab, pane).is_none());
        host.leave(&a, state);
        let closing = host.tasks.sweep_ended(&model);
        close_tabs(&mut model, closing);
        host.tasks.sweep_ended(&model);
        let told = host.snapshot(&view)["ended"].as_array().unwrap().first().cloned();
        let open = model.space_for_tab(tab).is_some();
        assert_eq!(host.keeps_exited(&model, pane), told.is_some());
        (open, told, host)
    }

    fn done(run: &mut Live) {
        run.set_report_state("finished", None, Some("done"));
    }

    #[test]
    fn a_worker_stopped_after_its_report_closes_its_tab_and_keeps_its_result() {
        for state in ["stopped", tasks::STOPPED_BY_PERSON] {
            let (open, told, host) = leave(Some(state), done, |_, _, _| {});
            assert!(!open && told.is_none(), "{state}");
            let space = host.live.values().next().unwrap().space.clone();
            let finished = &host.tasks.finished(&space)[0];
            assert_eq!(finished.report.as_deref(), Some("finished"));
        }
    }

    #[test]
    fn a_worker_without_a_result_or_that_ended_itself_keeps_its_tab_and_says_why() {
        let half = |run: &mut Live| run.set_report_state("half", None, None);
        type Change = fn(&mut Live);
        let cases: [(Option<&'static str>, Change, &str, bool); 7] = [
            (Some("stopped"), |_| {}, "coordinator", false),
            (Some("stopped"), half, "coordinator", false),
            (Some(tasks::STOPPED_BY_PERSON), |_| {}, "person", false),
            (Some("done"), |_| {}, "followup", false),
            // Its next task goes on in that tab.
            (Some("done"), done, "followup", true),
            (None, |_| {}, "itself", false),
            (None, done, "itself", true),
        ];
        for (state, change, by, reported) in cases {
            let (open, told, _) = leave(state, change, |_, _, _| {});
            let told = told.expect(by);
            assert!(open, "{by}");
            assert_eq!((&told["by"], &told["reported"]), (&json!(by), &json!(reported)));
        }
    }

    #[test]
    fn a_tab_the_person_uses_is_never_closed() {
        let taken = |run: &mut Live| {
            done(run);
            run.taken_over = true;
        };
        let freebuff = |run: &mut Live| {
            done(run);
            run.provider = "freebuff".into();
        };
        assert!(leave(Some("stopped"), taken, |_, _, _| {}).0);
        assert!(leave(Some("stopped"), freebuff, |_, _, _| {}).0);
        // Another pane beside the worker's.
        let (open, told, _) = leave(Some("stopped"), done, |model, tab, pane| {
            let leaf = PaneAction::Focus { leaf_id: pane };
            model.apply_pane(tab, leaf).unwrap();
            model.apply_pane(tab, PaneAction::Split { direction: SplitDir::Row }).unwrap();
        });
        assert!(open && told.is_some());
        // Another terminal in the worker's pane: nothing of the worker is said.
        let (mut host, mut model, _, [a, _]) = bound_workers();
        let (tab, pane) = (host.live[&a].tab, host.live[&a].pane);
        done(host.live.get_mut(&a).unwrap());
        host.leave(&a, Some("stopped"));
        rebind(&mut model, tab, 77);
        assert!(host.tasks.sweep_ended(&model).is_empty());
        assert!(!host.keeps_exited(&model, pane));
    }

    #[test]
    fn a_closed_active_tab_hands_over_to_its_neighbour_and_the_last_tab_stays() {
        let (mut host, mut model, _, [a, b]) = bound_workers();
        let tabs = [host.live[&a].tab, host.live[&b].tab];
        let first = model.spaces()[0].tabs[0].id;
        model.apply(WorkspaceCommand::FocusTab { tab_id: tabs[0] }, 3.).unwrap();
        for id in [&a, &b] {
            done(host.live.get_mut(id).unwrap());
            host.leave(id, Some("stopped"));
        }
        let closing = host.tasks.sweep_ended(&model);
        assert_eq!(closing, tabs);
        close_tabs(&mut model, closing);
        assert_eq!(model.spaces()[0].active_tab_id, Some(first));
        close_tabs(&mut model, vec![first]);
        assert_eq!(model.spaces()[0].tabs.len(), 1);
    }

    #[test]
    fn only_a_stop_by_the_coordinator_is_marked_in_tasks() {
        use super::super::tests::{host_view, two_live_workers};
        for (state, by) in [("stopped", json!("coordinator")), (tasks::STOPPED_BY_PERSON, Value::Null)] {
            let (mut host, _, scope, [a, _]) = two_live_workers();
            host.leave(&a, Some(state));
            let row = host.snapshot(&host_view(&scope))["finished"][0].clone();
            assert_eq!((&row["state"], &row["stoppedBy"]), (&json!("stopped"), &by));
        }
    }

    #[test]
    fn coordinator_state_last_provider_and_child_move_the_revision() {
        use super::super::super::team_store;
        use super::super::super::worker_roles::{CoordinatorSettings, Team};
        use delegation::tests::coordinator;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        let team_path = team_store::path(&workspace, &a, "").unwrap();
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        assert_eq!(sync_path(&mut host, &model, &a, &workspace), None);
        team_store::save(
            &team_path,
            Team {
                mcp: true,
                coordinator: Some(CoordinatorSettings {
                    provider: Some("claude".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let first = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(first["revision"], 1, "lastProvider alone is listed content");
        host.coordinators.insert(a.clone(), coordinator(5, true, 2));
        let second = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(second["revision"], 2);
        let run = Live { coordinator: Some(2), ..live(&a) };
        host.live.insert("child".into(), run);
        let third = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(third["revision"], 3, "child changes the listed content");
        host.coordinators.get_mut(&a).unwrap().live = false;
        let fourth = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(fourth["revision"], 4, "coordinator state and child follow live");
        host.coordinators.get_mut(&a).unwrap().name = "renamed".into();
        assert_eq!(sync_path(&mut host, &model, &a, &workspace).unwrap()["revision"], 5);
    }

    #[test]
    fn the_process_end_moves_the_revision() {
        use crate::modules::pty::worker::Ended;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.talk = crate::modules::workspace_state::worker_host::continuation::Talk::new(
            "",
            Ended::fake(false),
        );
        host.coordinators.insert(a.clone(), c);
        let first = sync_path(&mut host, &model, &a, &workspace).unwrap();
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.talk = crate::modules::workspace_state::worker_host::continuation::Talk::new(
            "",
            Ended::fake(true),
        );
        host.coordinators.insert(a.clone(), c);
        let second = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(
            second["revision"].as_u64().unwrap(),
            first["revision"].as_u64().unwrap() + 1,
            "the ended process must move the topic revision"
        );
    }

    #[test]
    fn approval_and_allowance_state_move_the_revision() {
        use super::super::super::worker_roles::{Approval, CoordinatorSettings, Team};
        use super::super::super::team_store;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let team_path = team_store::path(&workspace, &a, "").unwrap();
        let mut host = Workers::default();
        assert_eq!(sync_path(&mut host, &model, &a, &workspace), None);
        team_store::save(
            &team_path,
            Team {
                mcp: true,
                coordinator: Some(CoordinatorSettings {
                    provider: Some("claude".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let first = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(first["revision"], 1);
        team_store::set_approval(&team_path, Approval::Always).unwrap();
        let second = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(second["revision"], 2, "approval is listed content");
        team_store::set_approval(&team_path, Approval::Ask).unwrap();
        let third = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(third["revision"], 3);
        host.coordinators.insert(a.clone(), delegation::tests::coordinator(5, true, 2));
        let fourth = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(fourth["revision"], 4);
        let allow = |used| allow::Allowance {
            id: 1,
            providers: vec![("claude".into(), "fp".into())],
            team_revision: 1,
            root: String::new(),
            at_once: 3,
            total: 10,
            used,
            active: 0,
            caller: allow::CallerProof::Desktop("main".into()),
            session: "s".into(),
            rights: full_permissions(),
        };
        host.coordinators.get_mut(&a).unwrap().allow = Some(allow(0));
        let fifth = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(fifth["revision"], 5, "allowed is listed content");
        host.coordinators.get_mut(&a).unwrap().allow = Some(allow(1));
        let sixth = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(sixth["revision"], 6, "used is listed content");
    }

    fn full_permissions() -> Permissions {
        Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve)
            .allow(Permission::Takeover)
            .allow(Permission::Stop)
    }

    #[test]
    fn revision_rises_once_per_listed_change_and_carries_nothing_else() {
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        assert_eq!(sync(&mut host, &model, &a), None);

        host.live.insert("run".into(), live(&a));
        let first = sync(&mut host, &model, &a).unwrap();
        assert_eq!(first, json!({"activationEpoch":1,"revision":1,"waiting":0}));
        assert_eq!(sync(&mut host, &model, &a), Some(first));

        type Edit = fn(&mut Live);
        let edits: [Edit; 6] = [
            |r| r.paste_state = Some("pasted"),
            |r| r.set_report("half", None),
            |r| r.set_report("done", None),
            |r| r.complete = true,
            |r| r.name = "renamed".into(),
            |r| r.hidden = true,
        ];
        for (edit, revision) in edits.into_iter().zip(2..) {
            edit(host.live.get_mut("run").unwrap());
            assert_eq!(sync(&mut host, &model, &a).unwrap()["revision"], revision);
        }
    }

    #[test]
    fn a_waiting_decision_is_counted_until_it_expires() {
        use delegation::tests::{coordinator, role_less_team, stop_for};
        let mut model = Workspace::new();
        let (a, b) = (space(&mut model, "A"), space(&mut model, "B"));
        toggle(&mut model, &a, true);
        toggle(&mut model, &b, true);
        let mut host = Workers::default();
        host.coordinators.insert(a.clone(), coordinator(1, true, 2));
        assert_eq!(sync(&mut host, &model, &a).unwrap()["waiting"], 0);
        assert_eq!(host.plan_wake(), None);

        let now = clock();
        let proposed = host.tasklists.create(&a, "Proposed", "", now).unwrap();
        let c = host.coordinators.get_mut(&a).unwrap();
        let settings = super::super::super::worker_request::tests::settings("--safe");
        c.propose(
            &json!({"name":"one","provider":"claude","brief":"test","requestId":"one","task":proposed.id}),
            &role_less_team(),
            &settings,
        )
        .unwrap();
        let value = sync(&mut host, &model, &a).unwrap();
        assert_eq!(value, json!({"activationEpoch":1,"revision":2,"waiting":1}));
        assert_eq!(sync(&mut host, &model, &b), None);
        let proposal = host.plan_wake().unwrap();
        assert!(proposal >= now + delegation::PROPOSAL_TTL_MS);
        assert_eq!(host.plan_wake(), None, "one sleeper per expiry");

        // A stop request expires sooner, so it plans its own wake.
        let stopping = host.tasklists.create(&a, "Stopping", "", now).unwrap();
        host.tasklists
            .start_run(&a, Some(stopping.id), "run", "Stopping", false, now)
            .unwrap();
        let run = Live { coordinator: Some(2), ..live(&a) };
        let stop = stop_for("run", &run, now + 60_000);
        host.live.insert("run".into(), run);
        host.coordinators.get_mut(&a).unwrap().stops.insert("s".into(), stop);
        assert_eq!(sync(&mut host, &model, &a).unwrap()["waiting"], 2);
        assert_eq!(host.plan_wake(), Some(now + 60_000));

        for (at, waiting, revision) in [(now + 60_000, 1, 4), (proposal, 0, 5)] {
            host.coordinators.get_mut(&a).unwrap().expire(at);
            let value = sync(&mut host, &model, &a).unwrap();
            assert_eq!((&value["waiting"], &value["revision"]), (&json!(waiting), &json!(revision)));
        }
    }

    #[test]
    fn a_started_agent_is_waiting_then_missing_at_45s_with_one_topic_wake() {
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        let now = clock();
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.reach_tools = true;
        c.started_at = now.saturating_sub(44_000);
        let deadline = c.started_at + REACH_WAIT_MS;
        host.coordinators.insert(a.clone(), c);
        let reach = |host: &Workers| host.coordinators[&a].reach(&host.contacts, clock(), true);
        let waiting = sync(&mut host, &model, &a).unwrap();
        let planned = host.plan_wake().expect("wake at 45 s");
        assert!(planned <= deadline, "{planned} <= {deadline}");
        assert_eq!(host.plan_wake(), None, "one sleeper per 45 s");
        assert_eq!(reach(&host), Some("waiting"));

        let now = clock();
        host.coordinators.get_mut(&a).unwrap().started_at = now.saturating_sub(REACH_WAIT_MS + 1_000);
        let missing = sync(&mut host, &model, &a).unwrap();
        assert_eq!(
            missing["revision"].as_u64().unwrap(),
            waiting["revision"].as_u64().unwrap() + 1,
            "waiting to missing moves the topic"
        );
        assert_eq!(host.plan_wake(), None, "no further 45 s wake");
        assert_eq!(reach(&host), Some("missing"));

        host.contacts.insert(2, clock());
        let connected = sync(&mut host, &model, &a).unwrap();
        assert_eq!(
            connected["revision"].as_u64().unwrap(),
            missing["revision"].as_u64().unwrap() + 1,
            "first contact moves the topic"
        );
        assert_eq!(reach(&host), Some("connected"));
    }

    #[test]
    fn an_ended_coordinator_terminal_polls_until_the_process_group_ends() {
        use crate::modules::pty::worker::Ended;
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        let (ended, flag) = Ended::fake_flag();
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.live = true;
        c.talk = continuation::Talk::new("", ended);
        let now = clock();
        c.observe_terminal(true, now);
        host.coordinators.insert(a.clone(), c);
        let running = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(host.plan_wake(), None, "a running coordinator plans no wake");

        {
            let c = host.coordinators.get_mut(&a).unwrap();
            c.live = false;
            c.observe_terminal(false, now);
            assert_eq!(c.wake_at(now), Some(now + 5_000));
            assert_eq!(c.wake_at(now + 5_000), Some(now + 10_000), "every five seconds");
            assert_eq!(c.wake_at(now + 599_000), Some(now + 600_000), "capped at ten minutes");
            assert_eq!(c.wake_at(now + 600_000), None, "at most ten minutes");
        }
        let gone = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert!(gone["revision"].as_u64().unwrap() > running["revision"].as_u64().unwrap());
        let planned = host.plan_wake().unwrap();
        assert!(planned <= now + 5_000, "the topic wakes while the terminal stays gone");
        assert_eq!(host.plan_wake(), None, "one sleeper per wake");

        // The first wake happens before the group is gone; polling continues.
        host.wake = None;
        let c = host.coordinators.get_mut(&a).unwrap();
        c.observe_terminal(false, now + 5_000);
        let still = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert_eq!(still["revision"], gone["revision"]);
        assert!(host.plan_wake().is_some(), "still waiting after the first poll");

        // When it is gone, the next wake publishes the ended state.
        flag.store(true, Ordering::Release);
        host.wake = None;
        let c = host.coordinators.get_mut(&a).unwrap();
        c.observe_terminal(false, clock());
        assert!(c.talk.ended());
        assert!(c.ending_since.is_none());
        let ended_state = sync_path(&mut host, &model, &a, &workspace).unwrap();
        assert!(
            ended_state["revision"].as_u64().unwrap() > gone["revision"].as_u64().unwrap(),
            "the ended state moves the topic revision"
        );
        assert_eq!(host.plan_wake(), None, "no timer after it ended");
    }

    #[cfg(unix)]
    #[test]
    fn a_coordinator_that_ends_by_itself_with_a_helper_wakes_when_its_group_ends() {
        use crate::modules::pty::worker::Ended;
        use std::os::unix::process::CommandExt;
        use std::sync::atomic::AtomicBool;
        let mut launcher = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 0.6 >/dev/null 2>&1 & echo $!"])
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = launcher.id();
        let mut helper = String::new();
        std::io::Read::read_to_string(launcher.stdout.as_mut().unwrap(), &mut helper).unwrap();
        launcher.wait().unwrap();
        let ended = Ended::with_pid(Arc::new(AtomicBool::new(true)), pid);
        let started = clock();
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.live = false;
        c.talk = continuation::Talk::new("", ended);
        c.observe_terminal(false, started);
        assert!(!c.talk.ended(), "the helper in the group still runs");
        assert_eq!(c.wake_at(started), Some(started + 5_000));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !c.talk.ended() {
            assert!(std::time::Instant::now() < deadline, "helper did not end");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        c.observe_terminal(false, clock());
        assert!(c.ending_since.is_none());
        assert_eq!(c.wake_at(clock()), None);
    }

    #[test]
    fn another_space_does_not_move_the_revision_and_off_has_no_value() {
        let mut model = Workspace::new();
        let (a, b) = (space(&mut model, "A"), space(&mut model, "B"));
        toggle(&mut model, &a, true);
        toggle(&mut model, &b, true);
        let mut host = Workers::default();
        host.live.insert("run".into(), live(&a));
        assert_eq!(sync(&mut host, &model, &a).unwrap()["revision"], 1);
        assert_eq!(sync(&mut host, &model, &b), None);

        toggle(&mut model, &a, false);
        assert_eq!(sync(&mut host, &model, &a), None);
        assert!(!host.panels.contains_key(&a) && host.panels.contains_key(&b));
        toggle(&mut model, &a, true);
        // Off and on each start a new epoch.
        assert_eq!(sync(&mut host, &model, &a).unwrap()["activationEpoch"], 3);
    }

    #[cfg(unix)]
    fn sync_pty(
        host: &mut Workers,
        model: &Workspace,
        pty: &PtyState,
        opened: &str,
    ) -> Option<Value> {
        sync_host(host, model, "boot", Some(opened), None, |host, view| {
            host.refresh_runs(pty, view, model)
        })
        .updates
        .into_iter()
        .find(|(t, _)| *t == topic(opened))
        .and_then(|(_, value)| value)
    }

    #[test]
    fn finished_task_changes_move_the_revision_and_nothing_else_does() {
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        host.live.insert("run".into(), live(&a));
        let first = sync(&mut host, &model, &a).unwrap();
        assert_eq!(first["revision"], 1);
        assert_eq!(sync(&mut host, &model, &a), Some(first), "nothing changed");

        let run = live(&a);
        let task = |id: &str, state: &str, ended_at| tasks::Task::finished(id, &run, state, ended_at);
        host.tasks.finish(&a, task("one", "failed", 10));
        let added = sync(&mut host, &model, &a).unwrap();
        assert_eq!(added["revision"], 2, "a finished task added is listed");
        assert_eq!(sync(&mut host, &model, &a), Some(added.clone()));

        host.tasks.finish(&a, task("one", "done", 10));
        let changed = sync(&mut host, &model, &a).unwrap();
        assert_eq!(changed["revision"], 3, "a finished task changed is listed");
        assert_eq!(sync(&mut host, &model, &a), Some(changed));

        for i in 0..48u64 {
            host.tasks.finish(&a, task(&format!("t{i:02}"), "done", 100 + i));
        }
        let filled = sync(&mut host, &model, &a).unwrap();
        assert_eq!(filled["revision"], 4);
        assert_eq!(host.tasks.finished(&a).len(), 49);
        host.tasks.finish(&a, task("t48", "done", 200));
        let at_limit = sync(&mut host, &model, &a).unwrap();
        assert_eq!(at_limit["revision"], 5);
        assert_eq!(host.tasks.finished(&a).len(), 50);
        host.tasks.finish(&a, task("t49", "done", 300));
        let dropped = sync(&mut host, &model, &a).unwrap();
        assert_eq!(dropped["revision"], 6, "a task dropped by the limit is listed");
        let finished = host.tasks.finished(&a);
        assert_eq!(finished.len(), 50);
        assert!(finished.iter().all(|t| t.task_id != "one"), "the oldest task was dropped");

        assert!(host.tasks.clear(&a));
        let cleared = sync(&mut host, &model, &a).unwrap();
        assert_eq!(cleared["revision"], 7, "a cleared list is listed");
        assert!(host.tasks.finished(&a).is_empty());
        assert_eq!(sync(&mut host, &model, &a), Some(cleared), "nothing changed");
    }

    #[test]
    fn task_list_changes_move_the_revision_and_waiting_count() {
        use super::super::super::task_list::{Change, Status};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut model = Workspace::new();
        let a = space(&mut model, "A");
        toggle(&mut model, &a, true);
        let mut host = Workers::default();
        host.ensure_tasklist(
            &a,
            super::super::super::task_list::tasklist_path(&path, &a, "").unwrap(),
        );
        assert!(sync_path(&mut host, &model, &a, &path).is_none());
        let task = host.tasklists.create(&a, "First", "", 10).unwrap();
        let added = sync_path(&mut host, &model, &a, &path).unwrap();
        assert_eq!(added["revision"], json!(1));
        assert_eq!(sync_path(&mut host, &model, &a, &path), Some(added.clone()));
        host.tasklists
            .update_person(
                &a,
                task.id,
                1,
                Change {
                    status: Some(Status::NeedsYou),
                    note: Some("Which?".into()),
                    ..Default::default()
                },
                20,
            )
            .unwrap();
        let needs = sync_path(&mut host, &model, &a, &path).unwrap();
        assert!(needs["revision"].as_u64().unwrap() > added["revision"].as_u64().unwrap());
        assert_eq!(needs["waiting"], json!(1));
    }

    #[cfg(unix)]
    fn staged_space(
        model: &mut Workspace,
        name: &str,
    ) -> (String, u32, u32, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: name.into(),
                    root: Some(root.to_string_lossy().into_owned()),
                    env: WorkspaceEnv::default(),
                },
                1.,
            )
            .unwrap();
        let id = model.active_id().unwrap().to_owned();
        toggle(model, &id, true);
        let staged = super::super::worker_tabs::stage(model, &id, "one", Some("codex")).unwrap();
        let (tab, pane) = (staged.tab, staged.leaf);
        *model = staged.model;
        (id, tab, pane, dir)
    }

    #[cfg(unix)]
    fn worker_with(space: &str, tab: u32, pane: u32, pty: u32, report: &str) -> Live {
        let mut run = live(space);
        run.epoch = 1;
        run.tab = tab;
        run.pane = pane;
        run.pty = pty;
        run.report = Some(report.into());
        run
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_worker_that_ends_by_itself_moves_the_revision_through_the_wake() {
        use crate::modules::pty::worker::spawn_probe;
        use portable_pty::CommandBuilder;
        let mut model = Workspace::new();
        let (a, tab, pane, _dir) = staged_space(&mut model, "A");
        let pty = PtyState::default();
        let mut invalidation = pty.subscribe_invalidation();
        let _ = *invalidation.borrow_and_update();
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "sleep 0.4; exit 0"]);
        let pty_id = 41;
        let ended = spawn_probe(&pty, pty_id, pane, command);
        let mut host = Workers::default();
        let mut run = worker_with(&a, tab, pane, pty_id, "parser done");
        run.talk = continuation::Talk::new("", ended);
        host.live.insert("run".into(), run);
        let baseline = sync_pty(&mut host, &model, &pty, &a).unwrap();
        assert_eq!(baseline["revision"], 1);
        assert!(host.live.contains_key("run"));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let changed = loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "no wake when the process ended");
            tokio::time::timeout(remaining, invalidation.changed())
                .await
                .expect("the ended process must wake the topic")
                .expect("invalidation stays open");
            let value = sync_pty(&mut host, &model, &pty, &a).unwrap();
            if !host.live.contains_key("run") {
                break value;
            }
        };
        assert_eq!(changed["revision"], 2);
        assert_eq!(changed["waiting"], 0);
        assert_eq!(changed.as_object().unwrap().len(), 3, "nothing of the task is in the value");
        let finished = host.tasks.finished(&a);
        assert_eq!(finished.len(), 1);
        assert_eq!(
            (finished[0].task_id.as_str(), finished[0].state.as_str()),
            ("run", "done")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_worker_with_a_helper_moves_the_revision_when_its_group_ends() {
        use crate::modules::pty::worker::spawn_probe;
        use portable_pty::CommandBuilder;
        let mut model = Workspace::new();
        let (a, tab, pane, _dir) = staged_space(&mut model, "A");
        let pty = PtyState::default();
        let mut invalidation = pty.subscribe_invalidation();
        let _ = *invalidation.borrow_and_update();
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "sleep 0.5 </dev/null >/dev/null 2>&1 & exit 0"]);
        let pty_id = 42;
        let ended = spawn_probe(&pty, pty_id, pane, command);
        let mut host = Workers::default();
        let mut run = worker_with(&a, tab, pane, pty_id, "parser done");
        run.talk = continuation::Talk::new("", ended);
        host.live.insert("run".into(), run);
        assert_eq!(sync_pty(&mut host, &model, &pty, &a).unwrap()["revision"], 1);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let changed = loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "the helper's end must wake the topic");
            tokio::time::timeout(remaining, invalidation.changed())
                .await
                .expect("the group end must wake the topic")
                .expect("invalidation stays open");
            let value = sync_pty(&mut host, &model, &pty, &a).unwrap();
            if !host.live.contains_key("run") {
                break value;
            }
        };
        assert_eq!(changed["revision"], 2);
        assert_eq!(
            host.tasks.finished(&a)[0].state,
            "done",
            "the ended task is listed once the group is gone"
        );
    }
}

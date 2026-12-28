use super::super::coordinator_bot::grant::ReadTool;
use super::*;

fn visible(run: &Live, owner: &Owner) -> bool {
    matches!(owner,Owner::Bot(key,activation) if key.id==run.space && *activation==run.epoch)
        && run.coordinator.as_ref() == Some(owner)
        && !run.hidden
        && !run.manual
        && !run.taken_over
}

fn agents<'a>(
    runs: impl Iterator<Item = (&'a String, &'a Live)>,
    owner: &Owner,
    name: Option<&str>,
) -> Result<Value, String> {
    let mut rows=runs.filter(|(_,r)|visible(r,owner) && name.is_none_or(|n|n==r.name))
        .map(|(id,r)|{let mut row=json!({"runId":id,"name":r.name,"title":r.title,"status":run_status(r),
            "revision":r.task_revision,"report":r.report,"complete":r.complete,"reportState":r.report_state,"provider":r.provider,"model":r.model,"free":r.is_free()}); r.show_question(&mut row,true); r.add_wait(&mut row); row});
    if name.is_some() {
        let row = rows.next().ok_or("not_found")?;
        if rows.next().is_some() {
            return Err("ambiguous_name".into());
        }
        return Ok(row);
    }
    Ok(Value::Array(rows.collect()))
}

// The journal outlives the proposal board. A pending receipt cannot recreate a review.
#[cfg(unix)]
pub(in super::super) fn refresh_proposal(
    app: &AppHandle,
    owner: &Owner,
    result: &Value,
) -> Result<Value, String> {
    let Owner::Bot(key, _) = owner else {
        return Err("permission_denied".into());
    };
    let registry = app.state::<Mutex<Workers>>();
    let host = registry.lock().map_err(|_| "unavailable")?;
    Ok(match host.bots.get(&key.id).filter(|b| &b.owner == owner) {
        Some(board) => board.refresh_receipt(result),
        None => json!({"proposalId":result["proposalId"],"status":"expired"}),
    })
}

pub(in super::super) fn bot_read(
    app: &AppHandle,
    session: &Session,
    owner: Owner,
    tool: ReadTool,
    args: &Value,
) -> Result<Value, String> {
    let Owner::Bot(key, _) = &owner else {
        return Err("not granted".into());
    };
    let registry = app.state::<Mutex<Workers>>();
    let host = registry.lock().map_err(|_| "unavailable")?;
    if tool == ReadTool::TaskList {
        let path = super::super::task_list::tasklist_path(&session.path, &key.id, &key.root)?;
        return host.tasklists.bot_tasks(&key.id, &path);
    }
    let state = app.state::<PtyState>();
    let runs = host.live.iter().filter(|(_, r)| {
        visible(r, &owner)
            && terminal_leaf(&session.model, r.tab, r.pane).is_some_and(|(t, m)| {
                !t.private
                    && m.id == key.id
                    && m.root.as_ref() == Some(&key.root)
                    && state
                        .pane_target(r.pane, Some(r.pty))
                        .is_some_and(|p| p.owner.as_ref() == m.terminal_window())
            })
    });
    let name = match tool {
        ReadTool::AgentStatus => Some(args["name"].as_str().ok_or("invalid_params")?),
        _ => None,
    };
    agents(runs, &owner, name)
}

impl Workers {
    pub(super) fn bot_events(
        &mut self,
        s: &Session,
    ) -> Vec<super::super::coordinator_bot::events::Batch> {
        let mut batches = vec![];
        for (id, b) in &mut self.bots {
            let Ok((meta, root)) = super::super::usage::local_root(&s.model, id) else {
                continue;
            };
            let pref = meta.orchestration.unwrap_or_default();
            if !pref.enabled || !b.current(id, &root, u64::from(pref.activation_epoch)) {
                continue;
            }
            for t in self.tasklists.tasks(id) {
                b.events
                    .changed(t.id, t.revision, t.status.as_str(), &t.title);
            }
            if let Some(batch) = b.events.take(&s.path, &b.owner) {
                batches.push(batch)
            }
        }
        batches
    }
}

#[cfg(all(test, target_os = "linux"))]
impl Workers {
    pub(crate) fn install_test_worker(&mut self, owner: Owner) {
        let mut run = super::tests::live("s");
        run.epoch = 1;
        run.coordinator = Some(owner.clone());
        self.live.insert("worker-1".into(), run);
        self.bots
            .insert("s".into(), delegation::Board::new(owner, 1));
    }
    pub(crate) fn test_agents(&self, owner: &Owner) -> Value {
        agents(self.live.iter(), owner, None).unwrap()
    }
    pub(crate) fn test_report(
        &mut self,
        path: &std::path::Path,
        message: &str,
    ) -> super::super::coordinator_bot::events::Batch {
        let board = self.bots.get_mut("s").unwrap();
        assert!(visible(&self.live["worker-1"], &board.owner));
        board.events.push("worker-1", Some(5), message.into());
        board.events.take(path, &board.owner).unwrap()
    }
}

pub(in super::super) fn answer_task(
    app: &AppHandle,
    c: &super::super::coordinator_bot::Context,
    id: u32,
    revision: u64,
    text: &str,
    close: bool,
    prepare: &mut dyn FnMut(&super::super::task_list::Task) -> Result<(), String>,
) -> Result<(), String> {
    use super::super::task_list;
    let order = tasks::lock_flush();
    app.state::<WorkspaceService>().with_session(|s| {
        let (meta, root) = super::super::usage::local_root(&s.model, &c.space.id)?;
        let pref = meta.orchestration.unwrap_or_default();
        if s.path != c.workspace
            || !pref.enabled
            || root != c.space.root
            || u64::from(pref.activation_epoch) != c.activation
        {
            return Err("stale_context".into());
        }
        if !c.caller.context(app, meta)?.1.allows(Permission::Assign) {
            return Err("not granted".into());
        }
        let path = task_list::tasklist_path(&s.path, &meta.id, &root)?;
        let registry = app.state::<Mutex<Workers>>();
        let mut host = registry.lock().map_err(|_| "unavailable")?;
        host.ensure_tasklist(&meta.id, path.clone());
        let (mut list, _) = host
            .tasklists
            .list_and_dirty(&meta.id)
            .ok_or("unavailable")?;
        let now = clock();
        let task = task_list::answer(&mut list, id, revision, text, close, now)?;
        let bytes = task_list::encode_list(&list).map_err(|e| e.to_string())?;
        prepare(&task)?;
        if !tasks::flush(vec![(path, bytes)]).is_empty() {
            return Err("Could not save your answer.".into());
        }
        host.tasklists.restore(&meta.id, list, false);
        if close {
            host.close_task_side_effects(&meta.id, id, now)
        }
        Ok(())
    })?;
    drop(order);
    panel_topic::sync(app, None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::workspace_state::coordinator_bot::SpaceKey;
    #[test]
    fn status_never_adopts_terminal_or_other_space() {
        let key = SpaceKey {
            id: "s".into(),
            root: "/root".into(),
        };
        let owner = Owner::Bot(key.clone(), 5);
        let mut runs = HashMap::new();
        for (id, scope) in [
            ("terminal", Owner::Terminal(5)),
            (
                "other",
                Owner::Bot(
                    SpaceKey {
                        id: "x".into(),
                        ..key.clone()
                    },
                    5,
                ),
            ),
            ("old", Owner::Bot(key.clone(), 4)),
            (
                "root",
                Owner::Bot(
                    SpaceKey {
                        root: "/other".into(),
                        ..key
                    },
                    5,
                ),
            ),
            ("ours", owner.clone()),
        ] {
            let mut run = super::super::tests::live("s");
            run.coordinator = Some(scope);
            runs.insert(id.to_string(), run);
        }
        assert_eq!(
            agents(runs.iter(), &owner, Some("tab")).unwrap()["runId"],
            "ours"
        );
        assert_eq!(
            agents(runs.iter(), &owner, None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        runs.get_mut("ours").unwrap().taken_over = true;
        assert!(agents(runs.iter(), &owner, Some("tab")).is_err());
    }

    #[test]
    fn task_reads_never_quarantine_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.json");
        let lists = tasks::TaskLists::default();
        assert_eq!(lists.bot_tasks("s", &path).unwrap(), json!({"tasks":[]}));
        std::fs::write(&path, b"bad").unwrap();
        assert!(lists.bot_tasks("s", &path).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"bad");
    }
}

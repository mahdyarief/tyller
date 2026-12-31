//! Reading the terminals, and what the panel shows of them.

use super::*;

impl Workers {
    pub(super) fn refresh(&mut self, app: &AppHandle, view: &HostView, model: &Workspace) {
        if let Some(state) = app.try_state::<crate::modules::control::ControlState>() {
            self.contacts = state.contacts();
        }
        let ended = match self.coordinators.get_mut(&view.scope.space_id) {
            Some(c) => {
                let was_live = c.live;
                c.refresh(app, model, view);
                was_live && !c.live
            }
            None => false,
        };
        self.refresh_runs(&app.state::<PtyState>(), view, model);
        self.watch_pastes(app);
        if ended {
            if let Some(c) = self.coordinators.get_mut(&view.scope.space_id) {
                c.cancel_proposals();
            }
            self.coordinator_ended(&view.scope.space_id, clock());
        }
        self.follow_proposals(&view.scope.space_id, clock());
        self.forget_exited(&view.scope.space_id, view.activation_epoch);
    }

    pub(super) fn keeps_exited(&self, model: &Workspace, pane: u32) -> bool {
        let shown = |tab, pty| {
            terminal_leaf(model, tab, pane)
                .is_some_and(|(t, _)| continuation::shows(&t.tree, pane, pty))
        };
        self.live
            .values()
            .any(|r| r.pane == pane && shown(r.tab, r.pty))
            || self
                .tasks
                .ended_tabs()
                .iter()
                .any(|e| e.pane == pane && shown(e.tab, e.pty))
    }

    pub(super) fn refresh_runs(&mut self, state: &PtyState, view: &HostView, model: &Workspace) {
        let mut gone = Vec::new();
        for (id, run) in &mut self.live {
            if run.space != view.scope.space_id {
                continue;
            }
            let target = state.pane_target(run.pane, Some(run.pty));
            if run.talk.ended() || target.is_none() {
                if let Some(session) = state.session_handle(run.pty) {
                    run.hands.typed_at = session.typed_at();
                }
                let _ = self.registry.record_exit(view, id, &run.pty.to_string());
                gone.push(id.clone());
            } else if let Some(target) = target {
                run.look(state);
                let last = target.link.last_output();
                if run.observe_output(last, view.now_ms) {
                    target.link.wake_on_output(state, last);
                }
                run.follow_tab(model, view.activation_epoch);
                run.hands.bound = run.report_state.as_deref() == Some("failed")
                    && terminal_leaf(model, run.tab, run.pane)
                        .is_some_and(|(t, _)| continuation::shows(&t.tree, run.pane, run.pty));
            }
        }
        for id in gone {
            self.retire(&id);
        }
        self.tickets.retain(|_, v| v.deadline >= view.now_ms);
    }

    /// Decisions that wait in one Space: all of them, or only what the given
    /// session may decide.
    pub(super) fn waiting(&self, space: &str, viewer: Option<(&str, Permissions)>) -> usize {
        let now = clock();
        let may = |p| viewer.is_none_or(|(_, permissions)| permissions.allows(p));
        let (may_assign, may_approve, may_stop) = (
            may(Permission::Assign),
            may(Permission::Approve),
            may(Permission::Stop),
        );
        let c = self.coordinators.get(space).filter(|c| c.live);
        let session = viewer.map(|(session, _)| session);
        let mut counted = std::collections::HashSet::new();
        for task in self
            .tasklists
            .tasks(space)
            .iter()
            .filter(|task| !task.status.is_closed())
        {
            let asks = task.status == task_list::Status::NeedsYou && task.snoozed(now).is_none();
            let needs = asks && may_assign
                || tasks::reasons(task, space, &self.live, session, c, None, now)
                    .iter()
                    .any(|reason| match reason {
                        task_list::Reason::Approval => may_assign && may_approve,
                        task_list::Reason::Question | task_list::Reason::Brief => may_assign,
                        task_list::Reason::Stop => may_stop,
                    });
            if needs {
                counted.insert(task.id);
            }
        }
        // A finished worker keeps its terminal while its task is closed, and the
        // coordinator can still ask to stop it.
        let finished: std::collections::HashSet<_> = c
            .filter(|_| may_stop)
            .into_iter()
            .flat_map(|c| c.stops.values().map(move |stop| (c, stop)))
            .filter(|(c, stop)| {
                stop.until > now
                    && self.live.get(&stop.run).is_some_and(|run| {
                        run.space == space
                            && stop.matches(run, session.unwrap_or(&run.owner_session), c.pty)
                    })
                    && !self
                        .tasklists
                        .tasks(space)
                        .iter()
                        .any(|task| !task.status.is_closed() && task.runs.contains(&stop.run))
            })
            .map(|(_, stop)| &stop.run)
            .collect();
        if may_assign && may_approve {
            if let Some(b) = self.bots.get(space) {
                counted.extend(
                    b.proposals
                        .values()
                        .filter(|p| p.until > now)
                        .filter_map(|p| p.member.as_ref()?.task),
                );
            }
        }
        counted.len() + finished.len()
    }

    /// Only an explicit takeover can be returned, and only to the coordinator
    /// that owned the run, still bound under the same activation.
    pub(super) fn returnable(&self, run_id: &str, run: &Live, epoch: u64) -> bool {
        run.manual
            && !run.hidden
            && run.epoch == epoch
            && self.registry.human_controlled(run_id)
            && self
                .coordinators
                .get(&run.space)
                .is_some_and(|c| c.live && run.coordinator == Some(Owner::Terminal(c.pty)))
    }

    /// Whether a live coordinator of its Space directs this run.
    pub(super) fn directed(&self, run: &Live) -> bool {
        self.bots.get(&run.space).is_some_and(|b| {
            Some(&b.owner) == run.coordinator.as_ref() && !run.manual && !run.taken_over
        }) || run.coordinator.is_some()
            && self
                .coordinators
                .get(&run.space)
                .is_some_and(|c| c.live && Some(Owner::Terminal(c.pty)) == run.coordinator)
    }

    /// The proposals of the Coordinator chat under this activation.
    pub(super) fn chat_board(&self, space: &str, epoch: u64) -> Option<&delegation::Board> {
        self.bots.get(space).filter(
            |b| matches!(&b.owner, Owner::Bot(key, activation) if key.id == space && *activation == epoch),
        )
    }

    /// One row per task, in the order of the list.
    pub(super) fn task_rows(&self, view: &HostView, now: u64) -> Vec<Value> {
        let tasks = self.tasklists.tasks(&view.scope.space_id).iter();
        tasks.map(|task| self.task_row(view, task, now)).collect()
    }

    pub(super) fn task_row(&self, view: &HostView, task: &task_list::Task, now: u64) -> Value {
        let space = view.scope.space_id.as_str();
        let reason = tasks::reasons(
            task,
            space,
            &self.live,
            Some(&view.scope.session_id),
            self.coordinators.get(space),
            self.chat_board(space, view.activation_epoch),
            now,
        )
        .into_iter()
        .next();
        let attention = reason
            .as_ref()
            .map(|reason| reason.as_str())
            .or_else(|| self.attention(task, space));
        let mut row = tasks::task_json(task, reason, false);
        if let Some(attention) = attention {
            row["attention"] = json!(attention);
        }
        let list = self.tasklists.tasks(space);
        let leader = delegation::parts::leads(&self.live, list, task);
        if let Some(leader) = leader.and_then(|id| self.live.get(&id)) {
            row["reportsTo"] = json!(leader.name);
        }
        if let Some(at) = self.tasklists.turn_at(space, task.id) {
            row["turnAt"] = json!(at);
        }
        placement::task(&mut row, &task.runs, &self.live, self.tasks.finished(space));
        row
    }

    pub(super) fn snapshot(&self, view: &HostView) -> Value {
        let now = clock();
        let mut runs = Vec::new();
        for (id, run) in &self.live {
            if run.hidden || run.space != view.scope.space_id {
                continue;
            }
            let child = self.directed(run);
            let mut row = json!({"runId":id,"tabId":run.tab,"tabName":run.name,"revision":run.revision,
                "title":run.title,"startedAt":run.started_at,"updatedAt":run.updated_at,
                "provider":run.provider,"report":run.report,"complete":run.complete,
                "role":run.role,"status":run_status(run),"child":child,
                "canTakeover":!run.manual && view.permissions.allows(Permission::Takeover),
                "canReturn":view.permissions.allows(Permission::Takeover)
                    && self.returnable(id, run, view.activation_epoch),
                "canStop":!run.manual && view.permissions.allows(Permission::Stop),
                "canSend":!run.manual && !run.complete && view.permissions.allows(Permission::Assign),
                "messages":run.inbox.list(id).map(|m| m.into_iter().map(|e| json!({"sender":e.sender,
                    "text":e.text,"artifact":e.result.and_then(|r|r.path)})).collect::<Vec<_>>())
                    .unwrap_or_default()});
            if let Some(since) = run.quiet_since() {
                row["quietSince"] = json!(since);
            }
            placement::add(&mut row, run);
            run.show_question(&mut row, child);
            if run.to_coordinator(child) {
                row["status"] = json!("reported");
                row["canSend"] = json!(false);
            }
            row["conversation"] = json!(conversation(run.continued));
            if let Some(id) = &run.retry_of {
                row["retryOf"] = json!(id);
            }
            if self.retry_task(view, id, run).is_some() {
                row["canRetry"] = json!(true);
            }
            if run.has_reported() {
                row["settled"] = json!(true);
            }
            if run.is_free() {
                row["free"] = json!(true);
            }
            if run.can_mark_reported() && view.permissions.allows(Permission::Assign) {
                row["canReport"] = json!(true);
            }
            if let Some(reach) = run.reach(&self.contacts, now) {
                row["reach"] = json!(reach);
            }
            if let Some(model) = &run.model {
                row["model"] = json!(model);
            }
            if let Some(account) = run.talk.account() {
                row["account"] = json!(account.label);
            }
            if let Some(result) = &run.artifact {
                row["artifact"] = json!(result.path);
            }
            // The brief can hold team instructions; only who may assign reads it.
            if matches!(run_status(run), "waiting_paste" | "running")
                && view.permissions.allows(Permission::Assign)
            {
                if let Some(brief) = run.paste.as_ref().or(run.handed.as_ref()) {
                    row["brief"] = json!(brief);
                }
                if let Some(state) = run.paste_state {
                    row["pasteState"] = json!(state);
                }
            }
            if view.permissions.allows(Permission::Assign) && !run.to_coordinator(child) {
                run.add_wait(&mut row);
            }
            runs.push(row);
        }
        runs.sort_by_key(|r| r["tabId"].as_u64());
        let finished: Vec<_> = self
            .tasks
            .finished(&view.scope.space_id)
            .iter()
            .map(|task| {
                let mut value = task.json();
                if let Some(reach) = self.finished_reach.get(&task.task_id) {
                    value["reach"] = json!(reach);
                }
                if self.tasks.stopped_by_coordinator(&task.task_id) {
                    value["stoppedBy"] = json!("coordinator");
                }
                value
            })
            .collect();
        let tasks = self.task_rows(view, now);
        let ended: Vec<_> = self
            .tasks
            .ended_tabs()
            .iter()
            .filter(|e| e.space == view.scope.space_id)
            .map(tasks::EndedTab::json)
            .collect();
        json!({"runs":runs,"finished":finished,"tasks":tasks,"ended":ended,
            "canSetStatus":view.permissions.allows(Permission::Assign),
            "canClear":view.permissions.allows(Permission::Assign)})
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RunWait {
    reason: &'static str,
    source: &'static str,
    pub(super) observed_at: u64,
}

impl RunWait {
    pub(super) fn pending(&self) -> bool {
        self.reason != "clear"
    }

    pub(super) fn observed(result: TypeBrief, observed_at: u64) -> Option<Self> {
        let (reason, source) = match result {
            TypeBrief::Trust => ("trust", "prompt"),
            TypeBrief::SignIn => ("sign_in", "prompt"),
            TypeBrief::Question => ("input", "prompt"),
            TypeBrief::AfterPrompt(reason) => (reason, "prompt"),
            TypeBrief::Timeout => ("timeout", "readiness"),
            TypeBrief::NotReady | TypeBrief::Pasted => ("unknown", "readiness"),
            TypeBrief::Sent => ("clear", "readiness"),
            TypeBrief::Stopped | TypeBrief::Typed => return None,
        };
        Some(Self {
            reason,
            source,
            observed_at,
        })
    }
}

impl Live {
    pub(super) fn add_wait(&self, row: &mut Value) {
        if self.manual || self.hidden || self.complete {
            return;
        }
        if self.report_state.as_deref() == Some("question") {
            row["wait"] = json!(RunWait {
                reason: "input",
                source: "report",
                observed_at: self.hands.reported_at,
            });
        } else if let Some(wait) = &self.wait {
            row["wait"] = json!(wait);
        }
    }
}

#[cfg(test)]
#[test]
fn conversation_is_per_run_and_scoped_to_the_space() {
    use super::tests::{host_view, start_run};
    let mut workers = Workers::default();
    start_run(&mut workers, "space", "here", 1);
    start_run(&mut workers, "other", "there", 2);
    let scope = SpaceScope::new("boot", "space", "s").unwrap();
    let view = host_view(&scope);
    let snapshot = workers.snapshot(&view);
    let rows = snapshot["runs"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["runId"], "here");
    assert_eq!(rows[0]["conversation"], "new");
    workers.live.get_mut("here").unwrap().continued = true;
    assert_eq!(
        workers.snapshot(&view)["runs"][0]["conversation"],
        "continues"
    );
}

use super::*;

impl Workers {
    pub(in super::super) fn retry_task(
        &self,
        view: &HostView,
        id: &str,
        run: &Live,
    ) -> Option<u32> {
        let space = &view.scope.space_id;
        if !view.enabled
            || ![Permission::Assign, Permission::Approve, Permission::Stop]
                .iter()
                .all(|p| view.permissions.allows(*p))
            || run.space != *space
            || run.epoch != view.activation_epoch
            || run.manual
            || run.hidden
            || run.taken_over
            || run.is_freebuff()
            || run.report_state.as_deref() != Some("failed")
            || !run.hands.bound
            || run.hands.idle_at == 0
            || run.hands.idle_at < run.hands.reported_at
            || run.hands.typed_at > run.hands.reported_at
            || run.talk.ended()
            || !run.talk.has_session()
            || !self
                .coordinators
                .get(space)
                .is_some_and(|c| c.live && Some(Owner::Terminal(c.pty)) == run.coordinator)
        {
            return None;
        }
        let task = self
            .tasklists
            .task(space, self.tasklists.run_task(space, id)?)?;
        if task.runs.iter().filter(|other| *other != id).any(|other| {
            self.live.get(other).is_some_and(|r| {
                !r.complete && !matches!(r.report_state.as_deref(), Some("failed" | "done"))
            })
        }) {
            return None;
        }
        task_list::retry_target(task, id).then_some(task.id)
    }

    pub(in super::super) fn check_retry(
        &self,
        view: &HostView,
        members: &[Member],
        seat: Option<&Past>,
        automatic: bool,
        claimed: bool,
    ) -> Result<(), String> {
        let Some(id) = members.iter().find_map(|m| m.retry_of.as_deref()) else {
            return Ok(());
        };
        let [member] = members else {
            return Err("invalid_params".into());
        };
        let past = seat.filter(|p| p.run == id).ok_or("stale_context")?;
        let task = member
            .task
            .and_then(|n| self.tasklists.task(&view.scope.space_id, n))
            .ok_or("stale_context")?;
        if automatic
            || member.origin.as_deref() != Some(id)
            || !task_list::retry_target(task, id)
            || member.provider != past.provider
            || member.tab_name != past.name
            || !view.permissions.allows(Permission::Stop)
            || (!claimed
                && self
                    .live
                    .get(id)
                    .and_then(|run| self.retry_task(view, id, run))
                    != member.task)
        {
            return Err("stale_context".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::delegation::tests::coordinator;
    use super::super::super::tasks::Task;
    use super::super::super::tests::{host_view, live, two_live_workers};
    use super::*;

    #[test]
    fn retry_requires_idle_bound_worker_and_one_current_failed_attempt() {
        let (mut workers, _, scope, [id, _]) = two_live_workers();
        let space = &scope.space_id;
        let mut view = host_view(&scope);
        workers
            .coordinators
            .insert(space.clone(), coordinator(5, true, 2));
        let task = workers
            .tasklists
            .start_run(space, None, &id, "Fix", true, 1)
            .unwrap();
        let run = workers.live.get_mut(&id).unwrap();
        run.coordinator = Some(Owner::Terminal(2));
        run.talk = Talk::new("/root", Ended::fake(false));
        run.talk.seen("s-1");
        run.set_report_state("failed check", None, Some("failed"));
        run.hands.bound = true;
        run.hands.event(HookKind::Stop, clock());
        let seat = Past::of(&id, run).unwrap();
        let members = [Member {
            origin: Some(id.clone()),
            retry_of: Some(id.clone()),
            task: Some(task),
            tab_name: run.name.clone(),
            provider: run.provider.clone(),
            ..Default::default()
        }];
        assert_eq!(workers.retry_task(&view, &id, &workers.live[&id]), None);
        view.permissions = view.permissions.allow(Permission::Stop);
        let check = |w: &Workers| w.check_retry(&view, &members, Some(&seat), false, false);
        assert_eq!(check(&workers), Ok(()));
        assert!(workers
            .check_retry(&view, &members, None, false, false)
            .is_err());
        assert!(workers
            .check_retry(&view, &members, Some(&seat), true, false)
            .is_err());
        let original = workers.live[&id].hands;
        for change in [HookKind::Prompt, HookKind::SessionEnd] {
            workers
                .live
                .get_mut(&id)
                .unwrap()
                .hands
                .event(change, clock());
            assert!(check(&workers).is_err());
        }
        workers.live.get_mut(&id).unwrap().hands = original;
        workers.live.get_mut(&id).unwrap().taken_over = true;
        assert!(check(&workers).is_err());
        workers.live.get_mut(&id).unwrap().taken_over = false;
        workers.live.get_mut(&id).unwrap().seen_freebuff = true;
        assert!(check(&workers).is_err());
        workers.live.get_mut(&id).unwrap().seen_freebuff = false;
        assert!(check(&workers).is_ok());
        let (_, ended) = workers.vacate(&view, &id, |_| Ok(())).unwrap();
        assert!(!ended.wait(std::time::Duration::ZERO));
        assert!(check(&workers).is_err());
        let failed = &workers.tasks.finished(space)[0];
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.report.as_deref(), Some("failed check"));
        workers
            .tasklists
            .start_run(space, Some(task), "next", "Fix", true, 2)
            .unwrap();
        assert!(workers
            .check_retry(&view, &members, Some(&seat), false, true)
            .is_err());
        let late = task_list::WorkerEvent::ReportedDone { run: id.clone() };
        assert!(!workers
            .tasklists
            .run_event(space, &id, "Fix", late, false, 3));
        assert_eq!(
            workers.tasklists.task(space, task).unwrap().runs,
            [id, "next".into()]
        );
    }

    #[test]
    fn old_history_and_retry_survive_restart_without_relaunch() {
        let mut run = live("space");
        let old = Task::finished("first", &run, "failed", 1).json();
        assert!(old.get("retryOf").is_none());
        run.retry_of = Some("first".into());
        let new = Task::running("second", &run).json();
        assert_eq!(new["retryOf"], "first");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.json");
        std::fs::write(&path, json!({"tasks":[old,new]}).to_string()).unwrap();
        let mut workers = Workers::default();
        workers.tasks.ensure("space", path);
        let history = workers.tasks.finished("space");
        assert_eq!(history.len(), 2);
        assert_eq!(
            history
                .iter()
                .filter(|t| t.retry_of.as_deref() == Some("first") && t.state == "unknown")
                .count(),
            1
        );
        assert!(workers.live.is_empty());
    }
}

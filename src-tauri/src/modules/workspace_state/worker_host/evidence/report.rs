//! A terminal can report only for its own current attempt.
use super::super::*;
use super::{Combined, Frame};
use crate::modules::workspace_state::{task_list::flow::Phase, team_store, usage};

#[derive(PartialEq)]
pub(in super::super) struct Report {
    frame: Frame,
    run: String,
    revision: u32,
    checkout: placement::Summary,
}
pub(in super::super) type PreparedReport = Option<(Report, Combined, Result<(), String>)>;

pub(in super::super) fn guard_report<T>(
    app: &AppHandle,
    (pane, pty): (u32, u32),
    op: &str,
    args: &Value,
    attempt: impl FnMut(&mut super::pulls::Gate, &mut PreparedReport) -> Result<T, String>,
) -> Result<T, String> {
    let report = prepare_report(app, pane, pty, op, args)?;
    super::pulls::guard(
        app,
        report,
        |proof, registry| Report::recheck(proof, registry, args),
        attempt,
    )
}

fn prepare_report(
    app: &AppHandle,
    pane: u32,
    pty: u32,
    op: &str,
    args: &Value,
) -> Result<PreparedReport, String> {
    if op != "task_report" || args["state"] != "done" {
        return Ok(None);
    }
    let snapshot = app.state::<WorkspaceService>().with_session(|s| {
        let ctx = resolve_control_context(&s.model, Some(pane))
            .filter(|c| c.source == "caller")
            .ok_or("no_context")?;
        let (meta, root) = usage::local_root(&s.model, &ctx.space_id)?;
        let (tab, _) =
            terminal_leaf(&s.model, ctx.tab_id.ok_or("no_context")?, pane).ok_or("no_context")?;
        let team = team_store::load(&team_store::path(&s.path, &meta.id, &root)?)?;
        if tab.private
            || !team.mcp
            || !meta.orchestration.unwrap_or_default().enabled
            || app
                .state::<PtyState>()
                .pane_target(pane, Some(pty))
                .is_none_or(|p| p.owner.as_ref() != meta.terminal_window())
        {
            return Err("permission_denied".into());
        }
        let state = app.state::<Mutex<Workers>>();
        let host = state.lock().map_err(|_| "unavailable")?;
        let (id, run) = host
            .live
            .iter()
            .find(|(_, r)| {
                r.pane == pane
                    && r.pty == pty
                    && r.space == meta.id
                    && !r.hidden
                    && !r.manual
                    && !r.complete
            })
            .ok_or("no_context")?;
        Report::read(&host.tasklists, meta, &team, id, run)
    })?;
    let Some(saved) = snapshot else {
        return Ok(None);
    };
    saved.probe(&app.state::<workspace::WorkspaceRegistry>(), args)
}

impl Report {
    /// A terminal may accept a part directly after a pull read. Require
    /// the same source and result as before the wait.
    fn recheck(
        prepared: &mut PreparedReport,
        registry: &workspace::WorkspaceRegistry,
        args: &Value,
    ) -> Result<(), String> {
        let Some((saved, next, Ok(()))) = prepared else {
            return Ok(());
        };
        let (fresh, result) = saved
            .frame
            .report(registry, &saved.run, &saved.checkout, args)?;
        result?;
        if fresh != *next {
            return Err("stale_context".into());
        }
        Ok(())
    }

    pub fn probe(
        self,
        registry: &workspace::WorkspaceRegistry,
        args: &Value,
    ) -> Result<PreparedReport, String> {
        let (next, result) = self
            .frame
            .report(registry, &self.run, &self.checkout, args)?;
        Ok(Some((self, next, result)))
    }

    pub fn read(
        lists: &tasks::TaskLists,
        meta: &SpaceMeta,
        team: &Team,
        id: &str,
        run: &Live,
    ) -> Result<Option<Self>, String> {
        let Some(task) = lists.run_task(&meta.id, id) else {
            return Ok(None);
        };
        let epoch = meta
            .orchestration
            .unwrap_or_default()
            .activation_epoch
            .into();
        let Some(frame) = Frame::get(
            lists,
            &meta.id,
            meta.root.as_deref().ok_or("no_context")?,
            epoch,
            team,
            task,
        ) else {
            return Ok(None);
        };
        let job = frame
            .flow
            .jobs
            .iter()
            .find(|j| j.run == id)
            .ok_or("stale_context")?;
        if job.phase == Phase::Execute && task == frame.scope.task {
            return Ok(None);
        }
        if run.epoch != epoch
            || run.taken_over
            || lists
                .task(&meta.id, task)
                .and_then(|t| t.current_run())
                .is_none_or(|r| r != id)
        {
            return Err("stale_context".into());
        }
        let checkout = run.talk.checkout.clone().ok_or("stale_context")?;
        if checkout.task != Some(task) {
            return Err("stale_context".into());
        }
        Ok(Some(Self {
            frame,
            run: id.to_owned(),
            revision: run.task_revision,
            checkout,
        }))
    }

    pub fn confirm(
        now: Option<Self>,
        prepared: PreparedReport,
        lists: &mut tasks::TaskLists,
    ) -> Result<Option<(Frame, Combined)>, String> {
        if now.as_ref() != prepared.as_ref().map(|(r, _, _)| r) {
            return Err("stale_context".into());
        }
        let Some((saved, next, result)) = prepared else {
            return Ok(None);
        };
        if let Err(reason) = result {
            saved.frame.save(lists, next);
            return Err(reason);
        }
        if saved.frame.data().acknowledged(&saved.run) {
            return Ok(None);
        }
        Ok(Some((saved.frame, next)))
    }
}

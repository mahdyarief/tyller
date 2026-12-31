//! Stopping a worker stops the workers of its parts: nobody would use what they
//! find. What a part already reported stays for the Coordinator to check.

use super::*;

const STOPPED: &str = "Stopped together with the task it is a part of";

impl Workers {
    /// The one way an agent's stop ends a worker. `end` hangs its terminal up.
    pub(in super::super::super) fn stop_worker(
        &mut self,
        (boot, space): (&str, &str),
        run_id: &str,
        end: impl Fn(u32) -> Result<(), String>,
    ) -> Result<(), String> {
        let run = self.live.get(run_id).ok_or("not_found")?;
        let (pty, provider, epoch) = (run.pty, run.provider.clone(), run.epoch);
        end(pty)?;
        let scope = SpaceScope::new(boot, space, "worker").map_err(failure)?;
        let view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: epoch,
            permissions: Permissions::none(),
            now_ms: clock(),
        };
        let task = self.tasklists.run_task(space, run_id);
        let _ = self.registry.record_exit(&view, run_id, &pty.to_string());
        continuation::leave_run_bare(
            &mut self.live,
            &mut self.tasks,
            &mut self.exited,
            &mut self.tasklists,
            run_id,
            Some("stopped"),
            true,
        );
        if let Some(task) = task {
            self.stop_parts(&view, task, "stopped", |run| end(run.pty));
        }
        allow::log_auto_stop(space, &provider);
        Ok(())
    }
    /// The open parts below this task, the deepest first.
    fn below(&self, space: &str, task: u32, found: &mut Vec<u32>) {
        let parts: Vec<u32> = open_parts(self.tasklists.tasks(space), task)
            .map(|t| t.id)
            .collect();
        for id in parts {
            self.below(space, id, found);
            found.push(id);
        }
    }

    /// `end` closes one terminal. A part whose worker cannot be stopped goes on
    /// and reports to the Coordinator.
    pub(in super::super::super) fn stop_parts(
        &mut self,
        view: &HostView,
        task: u32,
        state: &'static str,
        mut end: impl FnMut(&Live) -> Result<(), String>,
    ) {
        let space = view.scope.space_id.as_str();
        let mut parts = Vec::new();
        self.below(space, task, &mut parts);
        for id in parts {
            let runs = self
                .tasklists
                .task(space, id)
                .map(|t| t.runs.clone())
                .unwrap_or_default();
            let mut kept = false;
            for run_id in runs {
                let Some(run) = self.live.get(&run_id) else {
                    continue;
                };
                // A person in the terminal, or a result that waits for its check.
                if run.manual || run.taken_over || run.has_reported() || end(run).is_err() {
                    kept = true;
                    continue;
                }
                let pty = run.pty.to_string();
                let _ = self.registry.record_exit(view, &run_id, &pty);
                self.leave(&run_id, Some(state));
            }
            let reported = self.tasklists.task(space, id).is_some_and(|t| t.reported());
            if !kept && !reported && self.tasklists.drop_part(space, id, STOPPED, clock()) {
                self.close_task_side_effects(space, id, clock());
            }
        }
    }
}

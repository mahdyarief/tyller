//! What only the host knows when a worker starts, for its brief.

use super::super::task_list::Task as ListTask;
use super::*;
use crate::modules::agent_adapters::reach::{Split, Start};
use tyller_state::settings::Settings;

const MAX_LAST: usize = 240;

/// The run that starts, and where.
pub(super) struct Starting<'a> {
    pub space: &'a str,
    pub epoch: u64,
    pub task: u32,
    pub run: &'a str,
    /// The run whose worker goes on with this one.
    pub origin: Option<&'a str>,
    pub checkout: Option<placement::Summary>,
    pub continues: bool,
}

impl Workers {
    pub(super) fn start_facts(
        &self,
        at: Starting<'_>,
        settings: &Settings,
        sub_levels: u32,
    ) -> Start {
        let finished = self.tasks.finished(at.space);
        start_facts(
            at,
            &self.live,
            finished,
            &self.tasklists,
            settings,
            sub_levels,
        )
    }
}

pub(super) fn start_facts(
    at: Starting<'_>,
    live: &HashMap<String, Live>,
    finished: &[tasks::Task],
    lists: &tasks::TaskLists,
    settings: &Settings,
    sub_levels: u32,
) -> Start {
    let own = [at.run, at.origin.unwrap_or_default()];
    let beside = delegation::beside(live, lists, settings, (at.space, at.epoch), &own);
    let runs = lists.task(at.space, at.task).map(|t| t.runs.as_slice());
    let mut earlier = runs.unwrap_or_default().iter().filter(|r| *r != at.run);
    let said = |id: &String| {
        let past = finished.iter().find(|t| t.task_id == *id);
        let report = match live.get(id) {
            Some(run) => run.report.as_deref(),
            None => past?.report.as_deref(),
        };
        Some(super::task_list::one_line(report?, MAX_LAST))
    };
    let last = (!at.continues)
        .then(|| earlier.clone().rev().find_map(said))
        .flatten();
    let checkout = at.checkout;
    let verification = super::task_list::flow::root(lists.tasks(at.space), at.task)
        .filter(|t| t.phased())
        .and_then(|root| {
            let flow = root.flow.as_ref()?;
            if root.id != at.task {
                checkout.as_ref()?.branch.as_ref()?;
                if flow.non_code() {
                    return Some("Report the findings and leave the assigned worktree unchanged.".into());
                }
                return Some("Commit the changes for this part in the assigned worktree. Leave it clean before reporting done.".into());
            }
            let checks = "On done, a reviewer includes reviewResult (--review-result) passed, failed or unchecked. A tester includes actual passed and total (--passed and --total), including failures. Use 0 of 0 if untested.";
            if let Some(data) = &flow.combined {
                return Some(format!("Combined result. Required part commits: {}. For execute, integrate in this worktree only and commit the result. For review or test leave the checkout unchanged. {checks}", data.sources()));
            }
            flow.test_policy.map(|_| checks.into())
        });
    Start {
        task: Some(at.task),
        verification,
        run: earlier.by_ref().count() + 1,
        last,
        continues: at.continues,
        folder: checkout.as_ref().map(|c| c.path.clone()),
        branch: checkout.and_then(|c| c.branch.zip(c.base)),
        beside,
        split: split(at.space, at.task, sub_levels, live, lists),
    }
}

/// Where the worker of this task stands, and the parts it takes over.
fn split(
    space: &str,
    id: u32,
    sub_levels: u32,
    live: &HashMap<String, Live>,
    lists: &tasks::TaskLists,
) -> Split {
    let tasks = lists.tasks(space);
    let task = lists.task(space, id);
    let leader = task.and_then(|t| delegation::parts::leads(live, tasks, t));
    let leader = leader.and_then(|run| live.get(&run)).map(|r| &r.name);
    Split {
        level: super::task_list::level(tasks, id),
        levels: sub_levels + 1,
        parent: leader.cloned().zip(task.and_then(ListTask::split_from)),
        open: super::task_list::open_parts(tasks, id)
            .map(|t| format!("#{} {} ({})", t.id, t.title, t.status.as_str()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::live;
    use super::*;

    #[test]
    fn the_facts_come_from_the_task_its_runs_and_the_checkout() {
        let mut host = Workers::default();
        let lists = &mut host.tasklists;
        let task = lists.create("s", "Fix", "", 1).unwrap().id;
        for run in ["first", "second"] {
            lists
                .start_run("s", Some(task), run, "Fix", false, 2)
                .unwrap();
        }
        let mut old = live("s");
        old.set_report_state("Half\ndone", None, Some("failed"));
        host.live.insert("first".into(), old);
        let facts = |run, continues| {
            let at = Starting {
                space: "s",
                epoch: 5,
                task,
                run,
                origin: None,
                checkout: None,
                continues,
            };
            host.start_facts(at, &Settings::default(), 3)
        };
        let next = facts("third", false);
        assert_eq!((next.task, next.run), (Some(task), 3));
        assert_eq!(next.last.as_deref(), Some("Half done"));
        // The prompt of a run that already counts is made once more.
        assert_eq!(facts("second", false).run, 2);
        let same = facts("third", true);
        assert!(same.continues && same.last.is_none(), "it said that itself");
        let mut lists = tasks::TaskLists::default();
        let new = lists.create("s", "New", "", 1).unwrap().id;
        let at = Starting {
            space: "s",
            epoch: 5,
            task: new,
            run: "one",
            origin: None,
            checkout: None,
            continues: false,
        };
        let first = start_facts(at, &HashMap::new(), &[], &lists, &Settings::default(), 0);
        assert_eq!((first.run, first.last), (1, None));
    }
}

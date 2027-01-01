//! What a task goes through: its kind, its plan, which worker did which phase, and
//! the closing summary. A phase moves by what happened, never by a claim.

use super::*;

mod approval;
mod checks;
mod merge;
mod verification;

pub(super) use approval::{answered, restore_approval};
pub use checks::{record_report, CheckResult};
pub use merge::merge;
pub use verification::{TestOutcome, TestPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Feature,
    Fix,
    RiskyFix,
    Question,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Plan,
    Execute,
    Review,
    Test,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub work: String,
    pub worker: String,
    pub files: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub goal: String,
    pub parts: Vec<Part>,
    pub verify: String,
    /// Only while the owner decides about plans: whether this one was approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<bool>,
}

impl Plan {
    fn same(&self, other: &Self) -> bool {
        (&self.goal, &self.parts, &self.verify) == (&other.goal, &other.parts, &other.verify)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Open,
    Done,
    Ended,
}

/// One worker in one phase.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub run: String,
    pub worker: String,
    pub phase: Phase,
    pub state: JobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<CheckResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub done: String,
    /// One line per part of the plan, in its order.
    pub parts: Vec<String>,
    pub files: Vec<String>,
    pub passed: u32,
    pub total: u32,
    pub unchecked: String,
    /// The worker whose test report this is. Without one the Coordinator ran the tests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_outcome: Option<TestOutcome>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combined: Option<Box<super::super::worker_host::evidence::Combined>>,
    #[serde(
        default,
        rename = "testPolicy",
        skip_serializing_if = "Option::is_none"
    )]
    pub test_policy: Option<TestPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<Job>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
    #[serde(
        default,
        rename = "approvalRevision",
        skip_serializing_if = "Option::is_none"
    )]
    approval_revision: Option<u64>,
    #[serde(
        default,
        rename = "checksFrom",
        skip_serializing_if = "Option::is_none"
    )]
    checks_from: Option<usize>,
}

/// Refusals whose text tells the agent what to do next.
pub const CODES: [&str; 15] = [
    "candidate_required",
    "steps_open",
    "criteria_changed",
    "phase_open",
    "plan_changed",
    "test_policy",
    "tests_missing",
    "tests_failed",
    "plan_not_used",
    "summary_not_used",
    "kind_fixed",
    "kind_missing",
    "plan_missing",
    "plan_not_approved",
    "own_work",
];
pub(super) const SUMMARY: &str =
    "Send summary with done: done, parts, files, passed, total and unchecked";
const MAX_JOBS: usize = 32;

fn error(code: &'static str, message: String) -> TaskError {
    TaskError::new(code, message)
}

impl Flow {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            combined: None,
            test_policy: (kind != Kind::Question).then_some(TestPolicy::MustPass),
            plan: None,
            jobs: Vec::new(),
            summary: None,
            approval_revision: None,
            checks_from: None,
        }
    }

    /// The phases of this kind of work, in order. A question has none.
    fn phases(&self) -> Vec<Phase> {
        use Phase::*;
        match self.kind {
            Kind::Feature => vec![Plan, Execute, Review, Test],
            Kind::RiskyFix => vec![Execute, Review, Test],
            // A reviewer that was started anyway is part of it.
            Kind::Fix if self.combined.is_some() || self.of(Review).next().is_some() => {
                vec![Execute, Review, Test]
            }
            Kind::Fix => vec![Execute, Test],
            Kind::Question => Vec::new(),
        }
    }

    fn of(&self, phase: Phase) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(move |job| job.phase == phase)
    }

    /// Keep the runs for history, authorship and follow-ups. Checks must start again.
    pub fn invalidate_checks(&mut self) {
        self.checks_from = Some(self.jobs.len());
        self.summary = None;
    }

    pub fn tester(&self) -> Option<&str> {
        self.current_check(Phase::Test)
            .map(|job| job.worker.as_str())
    }

    pub fn missing_parts(&self) -> bool {
        let planned = self.plan.as_ref().map_or(1, |plan| plan.parts.len());
        self.combined
            .as_ref()
            .is_some_and(|data| !data.ready(planned))
    }

    pub fn awaiting_integration(&self) -> bool {
        let Some(data) = self.combined.as_ref() else {
            return false;
        };
        !self.missing_parts()
            && self
                .of(Phase::Execute)
                .all(|job| job.state != JobState::Open)
            // An invalidated check returns to Review.
            && self.jobs.last().is_some_and(|job| {
                job.phase == Phase::Execute && data.awaiting_integration(&job.run)
            })
    }

    fn executed(&self) -> bool {
        let settled = self
            .of(Phase::Execute)
            .all(|job| job.state != JobState::Open)
            && self
                .of(Phase::Execute)
                .last()
                .is_some_and(|job| job.state == JobState::Done);
        // A new plan keeps job history, but only current part runs can supply it.
        if self.combined.is_some() {
            return settled && !self.missing_parts() && !self.awaiting_integration();
        }
        let named = self.plan.iter().flat_map(|plan| &plan.parts);
        let begun = named
            .map(|part| &part.worker)
            .all(|name| self.of(Phase::Execute).any(|job| job.worker == *name));
        // A plan can name a worker that got another name, so going on counts too.
        settled
            && (begun
                || self
                    .jobs
                    .last()
                    .is_some_and(|job| job.phase != Phase::Execute))
    }

    fn finished(&self, phase: Phase) -> bool {
        match phase {
            Phase::Plan => self
                .plan
                .as_ref()
                .is_some_and(|plan| plan.approved != Some(false)),
            // Without any worker it was the Coordinator's own work.
            Phase::Execute => {
                self.executed() || self.summary.is_some() && self.of(phase).next().is_none()
            }
            Phase::Review => self.current_check(phase).is_some(),
            Phase::Test => {
                self.tester().is_some() || (!self.needs_tester() && self.summary.is_some())
            }
        }
    }

    /// Every phase with whether it is over, and the first one that is not.
    pub fn progress(&self) -> (Vec<(Phase, bool)>, Option<Phase>) {
        let mut now = None;
        let steps = self.phases().into_iter().map(|phase| {
            if now.is_none() && !self.finished(phase) {
                now = Some(phase);
            }
            (phase, now.is_none())
        });
        (steps.collect(), now)
    }
}

impl Task {
    /// It goes through phases, so it closes with a summary.
    pub fn phased(&self) -> bool {
        self.flow
            .as_ref()
            .is_some_and(|flow| !flow.phases().is_empty())
    }
}

/// The task whose phases a worker of `id` moves: itself, or the open one it is part of.
pub(in super::super) fn root(tasks: &[Task], id: u32) -> Option<&Task> {
    let task = tasks.iter().find(|task| task.id == id)?;
    if task.flow.is_some() {
        return Some(task);
    }
    // A part is always newer than its parent, so this ends.
    let parent = task.parent_task.filter(|parent| *parent < id)?;
    root(tasks, parent).filter(|task| !task.status.is_closed())
}

impl Flow {
    /// What this worker does without being told: what it did here last.
    pub(in super::super) fn phase_of(&self, worker: &str, asked: Option<Phase>) -> Phase {
        let last = self.jobs.iter().rev().find(|job| job.worker == worker);
        asked
            .or(last.map(|job| job.phase))
            .unwrap_or(Phase::Execute)
    }
}

/// The run that a review goes on with when it names this worker. A finding goes back
/// to who made it, and `None` is a worker that did nothing here yet, found by name.
pub fn meant(tasks: &[Task], id: u32, worker: &str, reviewed: &str) -> Option<String> {
    let jobs = root(tasks, id).and_then(|task| Some(&task.flow.as_ref()?.jobs));
    let found = jobs.and_then(|jobs| Some((jobs, jobs.iter().find(|job| job.run == reviewed)?)));
    match found {
        Some((jobs, found)) if found.worker != worker => {
            let own = jobs.iter().rev().find(|job| job.worker == worker);
            own.map(|job| job.run.clone())
        }
        _ => Some(reviewed.to_owned()),
    }
}

/// The workers that made the change this task is about.
pub fn authors(tasks: &[Task], id: u32) -> Vec<&str> {
    let flow = root(tasks, id).and_then(|task| task.flow.as_ref());
    let made = flow.into_iter().flat_map(|flow| flow.of(Phase::Execute));
    made.map(|job| job.worker.as_str()).collect()
}

/// The task that this closed part belonged to, when no other part of it is open. The
/// turn that closed the part goes on with it, so its next phase needs no turn more.
pub fn after_part(tasks: &[Task], id: u32) -> Option<u32> {
    let part = tasks.iter().find(|task| task.id == id)?;
    let parent = part.parent_task.filter(|_| part.status == Status::Done)?;
    let phased = |task: &Task| task.id == parent && task.phased() && !task.status.is_closed();
    let open = |task: &Task| task.parent_task == Some(parent) && !task.status.is_closed();
    (tasks.iter().any(phased) && !tasks.iter().any(open)).then_some(parent)
}

/// Made before kinds and plans, or part of such a task.
fn from_before(list: &TaskList, id: u32) -> bool {
    let parent = || list.task(id)?.parent_task.filter(|parent| *parent < id);
    list.kinds_from.is_none_or(|first| id < first)
        || parent().is_some_and(|parent| from_before(list, parent))
}

/// Whether the Coordinator may start this worker on this task now.
pub fn may_start(
    list: &TaskList,
    id: u32,
    worker: &str,
    phase: Option<Phase>,
    plan_first: bool,
) -> Result<(), TaskError> {
    let Some((task, flow)) =
        root(&list.tasks, id).and_then(|task| Some((task, task.flow.as_ref()?)))
    else {
        // Work from before kinds, or that the owner started, goes on as it was.
        let started = list.task(id).is_some_and(|task| !task.runs.is_empty());
        return (started || from_before(list, id)).then_some(()).ok_or_else(|| {
            error("kind_missing", format!("Nothing started. Say what kind of work this is: feature (also an improvement), fix, risky_fix or question. For task #{id} save kind with task_update, and for a feature its plan too. For new work without a task send kind here"))
        });
    };
    if flow.phases().is_empty() {
        return Ok(());
    }
    let id = task.id;
    if flow.kind != Kind::Feature || flow.plan.is_none() {
        return match flow.kind {
            Kind::Feature => Err(error("plan_missing", format!("Nothing started. Task #{id} is a feature, so its plan comes first. Save plan with task_create or task_update: goal, parts (work, worker, files) and verify, with doneMeans on the task. Then start its workers with that task number"))),
            _ => own_work(flow, worker, phase),
        };
    }
    if flow.needs_approval(plan_first) {
        let next = if task.pending() {
            "The owner has not answered yet. End the turn, their answer wakes you"
        } else {
            "Save the plan again with task_update, changed as the owner asked, and Tyller asks them"
        };
        return Err(error("plan_not_approved", format!("Nothing started. In this Space the owner approves the plan of task #{id} first. {next}")));
    }
    own_work(flow, worker, phase)
}

fn own_work(flow: &Flow, worker: &str, asked: Option<Phase>) -> Result<(), TaskError> {
    let phase = flow.phase_of(worker, asked);
    let author = flow.of(Phase::Execute).any(|job| job.worker == worker);
    if author && matches!(phase, Phase::Review | Phase::Test) {
        return Err(error("own_work", format!("Nothing started. {worker} did part of this work, so another worker has to check it. Start one with agent_spawn, newWorker true, the same task and phase")));
    }
    Ok(())
}

/// A worker started on `id`.
pub fn begin(list: &mut TaskList, id: u32, run: &str, worker: &str, phase: Option<Phase>) {
    // Who works on a split part does what the worker above it does.
    let lead = list
        .task(id)
        .filter(|task| task.by_worker)
        .and_then(|task| list.task(task.parent_task?));
    let lead = lead.and_then(|task| task.current_run().cloned());
    let Some(id) = root(&list.tasks, id).map(|root| root.id) else {
        return;
    };
    let lead = lead.and_then(|run| {
        list.task(id)?
            .flow
            .as_ref()?
            .jobs
            .iter()
            .find(|job| job.run == run)
    });
    let phase = phase.or(lead.map(|job| job.phase));
    let task = list.tasks.iter_mut().find(|task| task.id == id);
    let Some(flow) = task.and_then(|task| task.flow.as_mut()) else {
        return;
    };
    let phase = flow.phase_of(worker, phase);
    flow.summary = None;
    flow.jobs.push(Job {
        result: None,
        run: run.to_owned(),
        worker: worker.to_owned(),
        phase,
        state: JobState::Open,
    });
    // A check that overlapped a writer cannot cover that writer's final result.
    let writing = flow
        .of(Phase::Execute)
        .any(|job| job.state == JobState::Open);
    if writing {
        flow.invalidate_checks();
    }
    let extra = flow.jobs.len().saturating_sub(MAX_JOBS);
    flow.checks_from = flow.checks_from.map(|index| index.saturating_sub(extra));
    flow.jobs.drain(..extra);
}

/// A worker reported or is gone. What it reported before stays.
pub fn settle(list: &mut TaskList, event: &WorkerEvent) -> bool {
    let (run, state) = match event {
        WorkerEvent::ReportedDone { run } => (run, JobState::Done),
        WorkerEvent::Failed { run, .. }
        | WorkerEvent::Ended { run, .. }
        | WorkerEvent::Stopped { run, .. } => (run, JobState::Ended),
        WorkerEvent::Started { .. } | WorkerEvent::Progress { .. } => return false,
    };
    let jobs = list.tasks.iter_mut().filter_map(|task| task.flow.as_mut());
    let found = jobs
        .flat_map(|flow| &mut flow.jobs)
        .find(|job| job.run == *run);
    let open = found.filter(|job| job.state == JobState::Open);
    open.map(|job| job.state = state).is_some()
}

/// After a restart nobody works on a job whose run is gone.
pub(super) fn lost(list: &mut TaskList, live: &[String]) -> usize {
    let jobs = list.tasks.iter_mut().filter_map(|task| task.flow.as_mut());
    let open = jobs
        .flat_map(|flow| &mut flow.jobs)
        .filter(|job| job.state == JobState::Open);
    open.filter(|job| !live.contains(&job.run))
        .map(|job| job.state = JobState::Ended)
        .count()
}

/// What a task with phases still needs before an agent closes it.
pub(super) fn check(task: &Task, flow: &Flow) -> Result<(), TaskError> {
    let refuse = |message: &str| Err(error("phase_open", format!("Nothing was saved. {message}")));
    flow.check_contract(task)?;
    let phases = flow.phases();
    if phases.is_empty() {
        return Ok(());
    }
    if phases.contains(&Phase::Plan) && !flow.finished(Phase::Plan) {
        return refuse("This feature has no approved plan yet. Save it with task_update first");
    }
    if flow.of(Phase::Execute).next().is_some() && !flow.executed() {
        return refuse("Execute is not finished: a worker still works or ended without a result. Wait for its report, or start another worker with phase execute");
    }
    if phases.contains(&Phase::Review) && !flow.finished(Phase::Review) {
        return refuse("Nobody has reviewed it since the latest change. Start a worker that did not do the work, with phase review, and wait for its report");
    }
    if flow.of(Phase::Test).any(|job| job.state == JobState::Open) {
        return refuse("A worker still tests it. Wait for its report");
    }
    let Some(summary) = &flow.summary else {
        return refuse(SUMMARY);
    };
    let planned = flow.plan.as_ref().map_or(1, |plan| plan.parts.len());
    if summary.parts.len() < planned {
        return refuse(&format!("The plan of task #{} has {planned} parts and summary.parts has {}. Say for each part, in the order of the plan, how it was done", task.id, summary.parts.len()));
    }
    flow.check_tests(summary)
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;

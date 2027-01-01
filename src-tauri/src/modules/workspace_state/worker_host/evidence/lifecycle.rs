//! Copy only the task facts the probe relies on. Compare them again under
//! the host lock before publishing a report, a start, or an agent closure.

use super::super::{placement::Summary, tasks::TaskLists, Team};
use super::{Candidate, Evidence, Outcome, Retry, Scope};
use crate::modules::workspace::WorkspaceRegistry;
use crate::modules::workspace_state::task_list::{
    flow::{self, CheckResult, Flow, JobState, Phase, TestPolicy},
    Status,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Combined {
    generation: u64,
    parts: BTreeMap<u32, String>,
    // Retain the run for a lost reply while sibling work is pending. These
    // receipts are never sources and disappear with the last pending part.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    unchanged: BTreeMap<u32, String>,
    #[serde(default)]
    proof: Evidence,
    target: Option<Summary>,
    tested: Option<(u32, u32)>,
}

impl Combined {
    pub fn replan(&mut self, revision: u64) {
        self.generation = revision;
        self.unchanged.clear();
        for run in self.parts.values_mut() {
            run.clear();
        }
        self.proof = Evidence::default();
        self.target = None;
        self.tested = None;
    }

    pub fn invalidate(&mut self) {
        self.proof.review = None;
        self.proof.test = None;
        self.target = None;
        self.tested = None;
    }

    pub fn checked(&self, phase: Phase, run: &str) -> bool {
        let slot = match phase {
            Phase::Review => &self.proof.review,
            Phase::Test => &self.proof.test,
            _ => return false,
        };
        slot.as_ref()
            .is_some_and(|s| s.run == run && s.outcome == Some(Outcome::Passed))
    }

    pub fn review_result(&self) -> Option<&'static str> {
        Some(match self.proof.review.as_ref()?.outcome? {
            Outcome::Passed => "passed",
            Outcome::Failed => "failed",
            Outcome::Unchecked => "unchecked",
        })
    }

    pub fn counts(&self) -> Option<(u32, u32)> {
        self.tested
    }

    pub fn acknowledged(&self, run: &str) -> bool {
        self.unchanged.values().any(|saved| saved == run)
    }

    fn source(&self, part: &u32, run: &str) -> Option<&str> {
        self.proof
            .sources
            .get(part)
            .filter(|(saved, _)| saved == run)
            .map(|(_, source)| source.commit())
    }

    pub fn ready(&self, planned: usize) -> bool {
        self.parts.len() >= planned
            && self
                .parts
                .iter()
                .all(|(id, run)| self.source(id, run).is_some())
    }

    // Individual commits do not establish a combined result. The parent
    // can report integration, or a verified check can bind the checkout.
    pub fn awaiting_integration(&self, last_run: &str) -> bool {
        self.target.is_none() && self.parts.values().any(|run| run == last_run)
    }

    pub fn sources(&self) -> serde_json::Value {
        self.parts
            .iter()
            .map(|(id, run)| {
                let commit = self.source(id, run);
                serde_json::json!({"task":id,"commit":commit})
            })
            .collect()
    }

    pub fn parts(&self) -> impl Iterator<Item = u32> + '_ {
        self.parts.keys().copied()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Frame {
    pub scope: Scope,
    epoch: u64,
    settings: (u32, bool, bool, bool),
    pub revision: u64,
    pub flow: Flow,
    children: Vec<(u32, u64, Status, Option<String>)>,
}

pub(in super::super) fn failure(retry: Retry) -> String {
    format!("candidate_required: {} Use phase execute on the parent worktree to integrate the part commits, then start independent review and test workers there.",retry.recovery())
}

impl Frame {
    pub fn get(
        lists: &TaskLists,
        space: &str,
        root: &str,
        epoch: u64,
        team: &Team,
        id: u32,
    ) -> Option<Self> {
        let tasks = lists.tasks(space);
        let task = flow::root(tasks, id)?;
        let flow = task.flow.as_ref()?;
        let combined = flow.combined.as_ref()?;
        let children = tasks
            .iter()
            .filter(|child| {
                combined.parts.contains_key(&child.id) || child.parent_task == Some(task.id)
            })
            .map(|c| (c.id, c.revision, c.status, c.current_run().cloned()))
            .collect();
        Some(Self {
            scope: Scope {
                space: space.into(),
                root: root.into(),
                task: task.id,
                generation: combined.generation,
            },
            epoch,
            settings: (team.revision, team.full_access(), team.mcp, team.plan_first),
            revision: task.revision,
            flow: flow.clone(),
            children,
        })
    }

    pub fn data(&self) -> &Combined {
        self.flow
            .combined
            .as_deref()
            .expect("frame has a combined result")
    }

    fn required(&self) -> Result<Vec<super::Attempt<'_>>, String> {
        let data = self.data();
        let planned = self.flow.plan.as_ref().map_or(1, |p| p.parts.len());
        if data.parts.len() < planned
            || self.children.iter().any(|(id, _, status, last)| {
                !data.parts.contains_key(id) && (*status != Status::Canceled || last.is_some())
            })
            || self
                .flow
                .jobs
                .iter()
                .any(|job| job.phase == Phase::Execute && job.state == JobState::Open)
        {
            return Err(failure(Retry::Parts));
        }
        data.parts
            .iter()
            .map(|(&part, run)| {
                if !self.children.iter().any(|(id, _, status, last)| {
                    *id == part && *status == Status::Done && last.as_ref() == Some(run)
                }) {
                    return Err(failure(Retry::Parts));
                }
                Ok(super::Attempt { part, run })
            })
            .collect()
    }

    pub fn save(&self, lists: &mut TaskLists, next: Combined) {
        lists.edit(&self.scope.space, |list| {
            let task = list
                .tasks
                .iter_mut()
                .find(|t| t.id == self.scope.task)
                .expect("revalidated task");
            task.flow.as_mut().expect("revalidated flow").combined =
                (!next.parts.is_empty()).then(|| Box::new(next));
        });
    }

    pub fn start(
        &self,
        registry: &WorkspaceRegistry,
        checkout: &Summary,
        phase: super::Phase<'_>,
    ) -> Result<Combined, String> {
        let mut next = self.data().clone();
        let required = self.required()?;
        let candidate = Candidate {
            scope: &self.scope,
            required: &required,
            checkout,
        };
        next.proof
            .start(registry, candidate, phase)
            .map_err(failure)?;
        if matches!(phase, super::Phase::Test(_)) {
            next.tested = None;
        }
        next.target = Some(checkout.clone());
        Ok(next)
    }

    pub fn report(
        &self,
        registry: &WorkspaceRegistry,
        run: &str,
        checkout: &Summary,
        args: &serde_json::Value,
    ) -> Result<(Combined, Result<(), String>), String> {
        let job = self
            .flow
            .jobs
            .iter()
            .find(|j| j.run == run)
            .ok_or("stale_context")?;
        let mut next = self.data().clone();
        if job.phase == Phase::Execute {
            let part = checkout.task.ok_or("stale_context")?;
            let retry =
                self.flow.non_code() && next.unchanged.get(&part).is_some_and(|saved| saved == run);
            if !retry && next.parts.get(&part).is_none_or(|r| r != run) {
                return Err("stale_context".into());
            }
            let source = next.proof.record(
                registry,
                &self.scope,
                super::Attempt { part, run },
                checkout,
            );
            match source {
                Err(Retry::Git(super::Problem::NoChanges)) if self.flow.non_code() => {
                    next.parts.remove(&part);
                    next.unchanged.insert(part, run.to_owned());
                }
                Ok(()) if self.flow.non_code() => return Err("test_policy: This part changed code. Save must_pass on the parent and check the combined result before done.".into()),
                other => other.map_err(failure)?,
            }
            return Ok((next, Ok(())));
        }
        let (phase, outcome) = match CheckResult::read(job.phase, args)? {
            CheckResult::Passed => (super::Phase::Review(run), Outcome::Passed),
            CheckResult::Failed => (super::Phase::Review(run), Outcome::Failed),
            CheckResult::Unchecked => (super::Phase::Review(run), Outcome::Unchecked),
            CheckResult::Tests(passed, total) => {
                if next.tested.is_some_and(|old| old != (passed, total)) {
                    return Err(failure(Retry::Test));
                }
                next.tested = Some((passed, total));
                let outcome = match total {
                    0 => Outcome::Unchecked,
                    n if n == passed => Outcome::Passed,
                    _ => Outcome::Failed,
                };
                (super::Phase::Test(run), outcome)
            }
        };
        let required = self.required()?;
        let candidate = Candidate {
            scope: &self.scope,
            required: &required,
            checkout,
        };
        let result = next
            .proof
            .finish(registry, candidate, phase, outcome)
            .map_err(|reason|format!("candidate_required: {} End this attempt with state failed and explain why the Coordinator must start a fresh check.",reason.recovery()));
        if result.is_err() && matches!(phase, super::Phase::Test(_)) {
            next.tested = None;
        }
        Ok((next, result))
    }

    pub fn close(&self, registry: &WorkspaceRegistry) -> Result<super::git::Version, String> {
        let data = self.data();
        let review = self
            .flow
            .current_check(Phase::Review)
            .ok_or_else(|| failure(Retry::Review))?;
        let test = self
            .flow
            .current_check(Phase::Test)
            .ok_or_else(|| failure(Retry::Test))?;
        let checkout = data.target.as_ref().ok_or_else(|| failure(Retry::Scope))?;
        let required = self.required()?;
        let candidate = Candidate {
            scope: &self.scope,
            required: &required,
            checkout,
        };
        let delivery = super::Delivery::Combined {
            candidate,
            review: &review.run,
            test: &test.run,
        };
        let version = data
            .proof
            .test
            .as_ref()
            .ok_or_else(|| failure(Retry::Test))?
            .checkout
            .version(registry, &self.scope.root)
            .map_err(|p| failure(Retry::Git(p)))?;
        match data.proof.done(registry, delivery).map_err(failure)? {
            super::Verdict::SameCandidate => Ok(version),
            super::Verdict::NotApplicable(_) => Err(failure(Retry::Scope)),
        }
    }
}

pub(in super::super) fn track(
    lists: &mut TaskLists,
    space: &str,
    id: u32,
    run: &str,
    checkout: &Summary,
) {
    let Some(task) = flow::root(lists.tasks(space), id) else {
        return;
    };
    let Some(flow) = task.flow.as_ref().filter(|_| task.phased()) else {
        return;
    };
    let Some(job) = flow
        .jobs
        .last()
        .filter(|j| j.run == run && j.phase == Phase::Execute)
    else {
        return;
    };
    let root = task.id;
    if flow.combined.is_none() && (id == root || checkout.branch.is_none()) {
        return;
    }
    let run = job.run.clone();
    lists.edit(space, |list| {
        let Some(flow) = list
            .tasks
            .iter_mut()
            .find(|t| t.id == root)
            .and_then(|t| t.flow.as_mut())
        else {
            return;
        };
        flow.test_policy.get_or_insert(TestPolicy::MustPass);
        let combined = flow.combined.get_or_insert_with(Default::default);
        combined.invalidate();
        if id != root {
            combined.unchanged.remove(&id);
            combined.parts.insert(id, run);
        }
    });
}

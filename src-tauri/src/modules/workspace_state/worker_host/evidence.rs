//! Host-owned snapshots. Work on a clone outside the Workers lock, then
//! compare revision, generation, permissions and attempts before saving it.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]

mod close;
mod lifecycle;
pub(in super::super) mod pulls;
mod report;
mod start;
use super::placement::Summary;
use crate::modules::git::task_worktree::evidence::{self as git, Checkout, Problem, Source};
use crate::modules::workspace::WorkspaceRegistry;
pub(in super::super) use close::Verified;
#[cfg(unix)]
pub(in super::super) use close::{flush_refusal, prepare_done, Close};
pub use lifecycle::Combined;
pub(super) use lifecycle::{track, Frame};
pub(super) use report::{guard_report, PreparedReport, Report};
use serde::{Deserialize, Serialize};
pub(super) use start::{prepare_start, Prepared, Start};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    pub space: String,
    pub root: String,
    pub task: u32,
    /// Stable for this plan across ordinary task updates.
    pub generation: u64,
}

#[derive(Clone, Copy)]
pub struct Attempt<'a> {
    pub part: u32,
    pub run: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct Candidate<'a> {
    pub scope: &'a Scope,
    /// From the current task and its required parts, never from saved receipts.
    pub required: &'a [Attempt<'a>],
    pub checkout: &'a Summary,
}

#[derive(Clone, Copy)]
pub enum Phase<'a> {
    Review(&'a str),
    Test(&'a str),
}

impl<'a> Phase<'a> {
    fn run(self) -> &'a str {
        match self {
            Self::Review(run) | Self::Test(run) => run,
        }
    }

    fn retry(self) -> Retry {
        match self {
            Self::Review(_) => Retry::Review,
            Self::Test(_) => Retry::Test,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Passed,
    Failed,
    Unchecked,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Check {
    run: String,
    checkout: Checkout,
    outcome: Option<Outcome>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    scope: Option<Scope>,
    sources: BTreeMap<u32, (String, Source)>,
    review: Option<Check>,
    test: Option<Check>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exemption {
    IndependentOutputs,
    NonCode,
}

pub(super) enum Delivery<'a> {
    Combined {
        candidate: Candidate<'a>,
        review: &'a str,
        test: &'a str,
    },
    Exempt(Exemption),
}

impl Delivery<'_> {
    /// Only the host's task structure determines whether a merge is relevant.
    /// This never grants credit for the task's own tests.
    pub(super) fn separate(flow: &super::task_list::flow::Flow) -> Option<Self> {
        if flow.combined.is_some() {
            return None;
        }
        let reason = if flow.non_code() {
            Exemption::NonCode
        } else {
            Exemption::IndependentOutputs
        };
        Some(Self::Exempt(reason))
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Verdict {
    SameCandidate,
    NotApplicable(Exemption),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retry {
    Scope,
    Parts,
    Git(Problem),
    Review,
    Test,
}

impl Retry {
    pub fn recovery(self) -> &'static str {
        match self {
            Self::Scope => "Reload this Space, plan and approved checkout before retrying.",
            Self::Parts => "Collect clean committed results from every required current attempt.",
            Self::Git(Problem::NotGit) => "Use a Git checkout for a combined code result. Outside Git the result is unverified.",
            Self::Git(Problem::Unavailable) => "Restore access to the local Git repository and retry verification.",
            Self::Git(Problem::WrongCheckout) => "Use the assigned checkout and branch in this Space.",
            Self::Git(Problem::Dirty) => "Use a clean committed checkout. Preserve all local edits.",
            Self::Git(Problem::HiddenChanges) => "Use a complete checkout without hidden index entries, submodules or conflicts.",
            Self::Git(Problem::NoChanges | Problem::WrongBase) => "Collect the committed changes on the assigned base.",
            Self::Git(Problem::MissingCommit) => "Verify an integration checkout containing every source commit. A squash alone cannot prove ancestry.",
            Self::Git(Problem::DifferentContent) => "Restore missing changes or obtain fresh part results for the resolved files.",
            Self::Git(Problem::Changed) => "Repeat verification on the stable integration checkout.",
            Self::Review => "Review the current combined checkout again.",
            Self::Test => "Run the required tests on the current combined checkout again.",
        }
    }
}

impl Evidence {
    /// Capture at acceptance of Execute, before the checkout can be reused.
    pub(super) fn record(
        &mut self,
        registry: &WorkspaceRegistry,
        scope: &Scope,
        attempt: Attempt<'_>,
        checkout: &Summary,
    ) -> Result<(), Retry> {
        if self.scope.as_ref().is_some_and(|old| old != scope)
            || scope.space.trim().is_empty()
            || scope.task == 0
            || checkout.root != scope.root
            || attempt.part == 0
            || checkout.task != Some(attempt.part)
            || checkout.path == scope.root
        {
            return Err(Retry::Scope);
        }
        if attempt.run.trim().is_empty()
            || self
                .sources
                .iter()
                .any(|(&part, (run, _))| part != attempt.part && run == attempt.run)
        {
            return Err(Retry::Parts);
        }
        let source = git::source(
            registry,
            &scope.root,
            &checkout.path,
            checkout.branch.as_deref().ok_or(Retry::Parts)?,
            checkout.base.as_deref().ok_or(Retry::Parts)?,
        )
        .map_err(Retry::Git)?;
        if let Some((_, saved)) = self
            .sources
            .get(&attempt.part)
            .filter(|(run, _)| run == attempt.run)
        {
            return (saved == &source).then_some(()).ok_or(Retry::Parts);
        }
        self.scope = Some(scope.clone());
        self.sources
            .insert(attempt.part, (attempt.run.to_owned(), source));
        self.review = None;
        self.test = None;
        Ok(())
    }

    fn validate(&self, candidate: Candidate<'_>) -> Result<(), Retry> {
        if self.sources.is_empty() {
            return Err(Retry::Parts);
        }
        let Candidate {
            scope,
            required,
            checkout,
        } = candidate;
        if self.scope.as_ref() != Some(scope)
            || checkout.root != scope.root
            || checkout.task != Some(scope.task)
            || (checkout.path != scope.root
                && (checkout.branch.is_none() || checkout.base.is_none()))
        {
            return Err(Retry::Scope);
        }
        let mut parts = HashSet::new();
        let missing = |attempt: &Attempt<'_>| {
            !parts.insert(attempt.part)
                || self
                    .sources
                    .get(&attempt.part)
                    .is_none_or(|(run, _)| run != attempt.run)
        };
        if required.is_empty()
            || required.len() != self.sources.len()
            || required.iter().any(missing)
        {
            return Err(Retry::Parts);
        }
        Ok(())
    }

    fn inspect(
        &self,
        registry: &WorkspaceRegistry,
        candidate: Candidate<'_>,
    ) -> Result<Checkout, Retry> {
        self.validate(candidate)?;
        let checkout = candidate.checkout;
        git::candidate(
            registry,
            &candidate.scope.root,
            &checkout.path,
            checkout.branch.as_deref(),
            checkout.base.as_deref(),
            self.sources.values().map(|(_, source)| source),
        )
        .map_err(Retry::Git)
    }

    fn slot(&mut self, phase: Phase<'_>) -> &mut Option<Check> {
        match phase {
            Phase::Review(_) => &mut self.review,
            Phase::Test(_) => &mut self.test,
        }
    }

    pub(super) fn start(
        &mut self,
        registry: &WorkspaceRegistry,
        candidate: Candidate<'_>,
        phase: Phase<'_>,
    ) -> Result<(), Retry> {
        let run = phase.run();
        if run.trim().is_empty() || self.sources.values().any(|(id, _)| id == run) {
            return Err(phase.retry());
        }
        let checkout = self.inspect(registry, candidate)?;
        let slot = self.slot(phase);
        if let Some(saved) = slot.as_ref().filter(|saved| saved.run == run) {
            return if saved.checkout == checkout {
                Ok(())
            } else {
                Err(phase.retry())
            };
        }
        *slot = Some(Check {
            run: run.into(),
            checkout,
            outcome: None,
        });
        Ok(())
    }

    /// Save the matching attempt even on a probe error. Replaying a report
    /// after restoring the original checkout cannot repair a broken check.
    pub(super) fn finish(
        &mut self,
        registry: &WorkspaceRegistry,
        candidate: Candidate<'_>,
        phase: Phase<'_>,
        outcome: Outcome,
    ) -> Result<(), Retry> {
        self.validate(candidate)?;
        let saved = self
            .slot(phase)
            .as_mut()
            .filter(|s| s.run == phase.run())
            .ok_or_else(|| phase.retry())?;
        // The start proved inclusion. The same immutable tree and sources
        // suffice here. Done independently repeats the inclusion proof.
        let previous = saved.outcome;
        saved.outcome.get_or_insert(Outcome::Unchecked);
        let target = candidate.checkout;
        let checkout = git::checkout(
            registry,
            &candidate.scope.root,
            &target.path,
            target.branch.as_deref(),
        )
        .map_err(Retry::Git)?;
        if saved.checkout != checkout || previous.is_some_and(|old| old != outcome) {
            return Err(phase.retry());
        }
        saved.outcome = Some(outcome);
        Ok(())
    }

    pub(super) fn done(
        &self,
        registry: &WorkspaceRegistry,
        delivery: Delivery<'_>,
    ) -> Result<Verdict, Retry> {
        let (candidate, review, test) = match delivery {
            Delivery::Exempt(reason) if self == &Self::default() => {
                return Ok(Verdict::NotApplicable(reason))
            }
            Delivery::Exempt(_) => return Err(Retry::Scope),
            Delivery::Combined {
                candidate,
                review,
                test,
            } => (candidate, review, test),
        };
        let current = self.inspect(registry, candidate)?;
        let passed = |check: &Option<Check>, run: &str| {
            check.as_ref().is_some_and(|saved| {
                saved.run == run
                    && saved.checkout == current
                    && saved.outcome == Some(Outcome::Passed)
            })
        };
        if !passed(&self.review, review) {
            return Err(Retry::Review);
        }
        if review == test || !passed(&self.test, test) {
            return Err(Retry::Test);
        }
        Ok(Verdict::SameCandidate)
    }
}

#[cfg(test)]
mod tests;

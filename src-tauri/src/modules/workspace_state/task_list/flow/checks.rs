use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckResult {
    Passed,
    Failed,
    Unchecked,
    Tests(u32, u32),
}

impl CheckResult {
    pub fn read(phase: Phase, args: &serde_json::Value) -> Result<Self, String> {
        match phase {
            Phase::Review => match args["reviewResult"].as_str() {
                Some("passed") => Ok(Self::Passed),
                Some("failed") => Ok(Self::Failed),
                Some("unchecked") => Ok(Self::Unchecked),
                _ => Err("incomplete_report: Send reviewResult (--review-result) passed, failed or unchecked.".into()),
            },
            Phase::Test => {
                let number = |key: &str| args[key].as_u64().and_then(|n| u32::try_from(n).ok());
                let Some((passed, total)) = number("passed")
                    .zip(number("total"))
                    .filter(|(p, t)| p <= t)
                else {
                    return Err("incomplete_report: Send the actual passed and total (--passed and --total), including failures.".into());
                };
                Ok(Self::Tests(passed, total))
            }
            _ => Err("stale_context".into()),
        }
    }
}

/// Only explicit worker reports can withdraw a result. A later PTY exit cannot.
pub fn record_report(
    list: &mut TaskList,
    run: &str,
    state: &str,
    args: &serde_json::Value,
) -> Result<(), String> {
    let Some(flow) = list
        .tasks
        .iter_mut()
        .filter(|t| !t.status.is_closed())
        .filter_map(|t| t.flow.as_mut())
        .find(|f| f.jobs.iter().any(|j| j.run == run))
    else {
        return Ok(());
    };
    // Identical deliveries already returned the original receipt in worker_call.
    if state == "done" && flow.combined.as_ref().is_some_and(|c| c.acknowledged(run)) {
        return Err("stale_context".into());
    }
    let Some(job) = flow
        .jobs
        .iter_mut()
        .find(|j| j.run == run && matches!(j.phase, Phase::Review | Phase::Test))
    else {
        return Ok(());
    };
    if state != "done" && job.state == JobState::Done {
        job.state = if state == "failed" {
            JobState::Ended
        } else {
            JobState::Open
        };
        flow.summary = None;
    }
    if state != "done" {
        return Ok(());
    }
    if job.state == JobState::Ended {
        return Err("phase_open: This check ended. Start a new worker for this phase.".into());
    }
    if flow.combined.is_some() {
        return Ok(());
    }
    if flow.test_policy.is_none()
        && args["reviewResult"].is_null()
        && args["passed"].is_null()
        && args["total"].is_null()
    {
        return Ok(());
    }
    let result = CheckResult::read(job.phase, args)?;
    if job.result.is_some_and(|previous| previous != result) {
        return Err("phase_open: The result of this attempt is already recorded. Start another worker to rerun this check.".into());
    }
    job.result = Some(result);
    Ok(())
}

impl Flow {
    fn latest(&self, phase: Phase) -> Option<&Job> {
        let last = self
            .jobs
            .iter()
            .rposition(|job| job.phase == Phase::Execute);
        let since = last
            .map_or(0, |at| at + 1)
            .max(self.checks_from.unwrap_or(0));
        self.jobs
            .get(since..)?
            .iter()
            .rev()
            .find(|job| job.phase == phase)
    }

    fn reported_check(&self, phase: Phase) -> Option<&Job> {
        if self.of(phase).any(|job| job.state == JobState::Open) {
            return None;
        }
        self.latest(phase).filter(|job| job.state == JobState::Done)
    }

    pub fn review_result(&self) -> Option<&'static str> {
        let job = self.reported_check(Phase::Review)?;
        if let Some(data) = &self.combined {
            return data.review_result();
        }
        match job.result? {
            CheckResult::Passed => Some("passed"),
            CheckResult::Failed => Some("failed"),
            CheckResult::Unchecked => Some("unchecked"),
            _ => None,
        }
    }

    pub fn counts(&self) -> Option<(u32, u32)> {
        let job = self.reported_check(Phase::Test)?;
        if let Some(data) = &self.combined {
            return data.counts();
        }
        match job.result? {
            CheckResult::Tests(p, t) => Some((p, t)),
            _ => None,
        }
    }

    pub fn current_check(&self, phase: Phase) -> Option<&Job> {
        let job = self.reported_check(phase)?;
        if let Some(data) = &self.combined {
            return data.checked(phase, &job.run).then_some(job);
        }
        let valid = match (phase, job.result) {
            (Phase::Review, Some(CheckResult::Passed)) => true,
            (Phase::Test, Some(CheckResult::Tests(p, t))) => match self.test_policy {
                Some(TestPolicy::Investigation) => true,
                Some(TestPolicy::NotApplicable) => p == 0 && t == 0,
                _ => p == t && t > 0,
            },
            (Phase::Review | Phase::Test, None) => self.test_policy.is_none(),
            _ => false,
        };
        valid.then_some(job)
    }

    pub(super) fn needs_tester(&self) -> bool {
        self.combined.is_some() || self.latest(Phase::Test).is_some()
    }
}

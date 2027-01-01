use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestPolicy {
    MustPass,
    Investigation,
    NotApplicable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestOutcome {
    Passed,
    Failed,
    Untested,
    NotApplicable,
}

impl Flow {
    pub fn non_code(&self) -> bool {
        self.kind == Kind::Question
            || matches!(
                self.test_policy,
                Some(TestPolicy::Investigation | TestPolicy::NotApplicable)
            )
    }

    pub(super) fn set_policy(
        &mut self,
        task: &Task,
        args: &serde_json::Value,
    ) -> Result<(), TaskError> {
        let old = task.flow.as_ref().and_then(|f| f.test_policy);
        if args["testPolicy"].is_null() {
            return Ok(());
        }
        let policy: TestPolicy = serde_json::from_value(args["testPolicy"].clone())
            .map_err(|_| error("invalid_input", "unknown testPolicy".into()))?;
        if self.kind == Kind::Question {
            return Err(error(
                "test_policy",
                "A question has no test phase. Omit testPolicy and give its result in note".into(),
            ));
        }
        if old.is_some_and(|saved| saved != policy) && policy != TestPolicy::MustPass {
            return Err(error(
                "test_policy",
                "Nothing was saved. Keep the recorded testPolicy and check the result against it"
                    .into(),
            ));
        }
        if old != Some(policy) {
            self.invalidate_checks();
        }
        self.test_policy = Some(policy);
        Ok(())
    }

    pub(super) fn check_tests(&self, summary: &Summary) -> Result<(), TaskError> {
        if let Some(data) = &self.combined {
            if self.test_policy != Some(TestPolicy::MustPass)
                || self.current_check(Phase::Test).is_none()
                || data.counts() != Some((summary.passed, summary.total))
            {
                return Err(error("candidate_required", "Run independent tests on the reviewed combined checkout and use the worker's actual passing counts.".into()));
            }
        }
        if self.needs_tester() && self.tester().is_none() {
            return Err(error("phase_open", "The last test did not meet the task policy. Fix any failures and start another worker with phase test.".into()));
        }
        match (self.test_policy, self.outcome(summary)) {
            (Some(TestPolicy::MustPass), TestOutcome::Failed) => Err(error("tests_failed", format!("Nothing was saved. Only {}/{} tests passed. Send failures back to the author, review any changes and rerun the required tests before done", summary.passed, summary.total))),
            (Some(TestPolicy::MustPass), TestOutcome::Untested) => Err(error("tests_missing", "Nothing was saved. Run the required tests on the current result and send nonzero passed and total in summary".into())),
            (Some(TestPolicy::NotApplicable), outcome) if outcome != TestOutcome::NotApplicable => Err(error("test_policy", "Nothing was saved. For not_applicable send zero counts and explain why tests do not apply in summary.unchecked".into())),
            _ if self.counts().is_some_and(|counts| counts != (summary.passed, summary.total)) => Err(error(
                "tests_failed",
                "Use the latest tester's exact passed and total counts.".into(),
            )),
            _ => Ok(()),
        }
    }

    pub(super) fn outcome(&self, summary: &Summary) -> TestOutcome {
        match (summary.passed, summary.total) {
            (0, 0)
                if self.test_policy == Some(TestPolicy::NotApplicable)
                    && !summary.unchecked.trim().is_empty() =>
            {
                TestOutcome::NotApplicable
            }
            (_, 0) => TestOutcome::Untested,
            (passed, total) if passed == total => TestOutcome::Passed,
            _ => TestOutcome::Failed,
        }
    }
}

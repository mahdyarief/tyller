use super::*;

const QUESTION: &str = "Should the work start with this plan?";
const APPROVE: &str = "Start with this plan";
const CHANGE: &str = "Change the plan";

impl Flow {
    pub fn ask_for_plan(&mut self, revision: u64) -> Option<Decision> {
        let plan = self
            .plan
            .as_mut()
            .filter(|plan| plan.approved != Some(true))?;
        plan.approved = Some(false);
        self.approval_revision = Some(revision);
        Some(Decision {
            questions: Vec::new(),
            revision,
            question: QUESTION.into(),
            choices: vec![APPROVE.into(), CHANGE.into()],
            recommended: Some(APPROVE.into()),
            confirm: false,
            answer: None,
            closed: false,
            next: None,
        })
    }

    pub fn asks_approval(&self, d: &Decision) -> bool {
        self.approval_revision == Some(d.revision) && plan_question(d) && self.needs_approval(false)
    }

    pub fn needs_approval(&self, plan_first: bool) -> bool {
        self.plan.as_ref().is_some_and(|plan| {
            plan.approved == Some(false) || plan_first && plan.approved.is_none()
        })
    }

    pub fn declined(&self, task: &Task) -> bool {
        self.needs_approval(false)
            && task
                .decision
                .as_ref()
                .is_some_and(|d| self.approval_revision == Some(d.revision) && d.answer.is_some())
    }

    pub fn check_contract(&self, old: &Task) -> Result<(), TaskError> {
        let saved = old.flow.as_ref().and_then(|flow| flow.plan.as_ref());
        if self.plan.as_ref() != saved {
            return Err(error("plan_changed", "Nothing was saved. Save the changed plan in a separate task_update, wait for approval if requested, then review and test the result again before done".into()));
        }
        if self.test_policy != old.flow.as_ref().and_then(|f| f.test_policy) {
            return Err(error("test_policy", "Nothing was saved. Save the testPolicy before checking the result, in a separate task_update".into()));
        }
        if old.flow.as_ref().is_some_and(|f| f.kind != self.kind) {
            return Err(error(
                "kind_fixed",
                "Nothing was saved. Save any change of kind separately before checking the result"
                    .into(),
            ));
        }
        Ok(())
    }
}

fn plan_question(d: &Decision) -> bool {
    d.question == QUESTION && d.choices == [APPROVE, CHANGE] && !d.confirm && d.next.is_none()
}

// Bind an already pending question from before we recorded its revision.
pub(in super::super) fn restore_approval(task: &mut Task) {
    let Some(d) = task
        .decision
        .as_ref()
        .filter(|d| task.pending() && plan_question(d))
    else {
        return;
    };
    if let Some(flow) = task.flow.as_mut().filter(|f| f.needs_approval(false)) {
        flow.approval_revision.get_or_insert(d.revision);
    }
}

pub(in super::super) fn answered(
    task: &mut Task,
    ask: &crate::modules::workspace_state::coordinator_bot::TaskAnswer,
) -> Result<(), String> {
    let invalid = "Select the start button on the current plan to approve it.";
    let d = task.decision.as_ref().ok_or(invalid)?;
    let plan = task
        .flow
        .as_mut()
        .filter(|f| f.asks_approval(d))
        .and_then(|f| f.plan.as_mut());
    if let Some(revision) = ask.approve_plan_revision {
        if revision != d.revision || ask.close || ask.text != APPROVE || !ask.images.is_empty() {
            return Err(invalid.into());
        }
        plan.ok_or(invalid)?.approved = Some(true);
    } else if plan.is_some() && d.answer.as_deref() == Some(APPROVE) {
        return Err(invalid.into());
    }
    Ok(())
}

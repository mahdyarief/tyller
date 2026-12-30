use super::*;

/// What a tool call says about the flow of `task`, merged with what it has.
pub fn merge(task: &Task, args: &serde_json::Value) -> Result<Option<Flow>, TaskError> {
    let bad = |_| error("invalid_input", "the plan or summary is incomplete".into());
    let mut flow = task.flow.clone();
    if !args["kind"].is_null() {
        let kind = serde_json::from_value(args["kind"].clone()).map_err(bad)?;
        match &mut flow {
            Some(old) if old.kind == kind => {}
            Some(old) if kind == Kind::Question && old.test_policy.is_some() => {
                return Err(error(
                    "kind_fixed",
                    "A task with required checks cannot become a question. Finish the checks first"
                        .into(),
                ));
            }
            Some(old) if !old.jobs.is_empty() || old.plan.is_some() => {
                return Err(error("kind_fixed", "Nothing was saved. A plan or worker is already recorded, so the task keeps its kind. For a fix that turned out risky start a worker with phase review".into()));
            }
            Some(old) if old.kind == Kind::Question => *old = Flow::new(kind),
            Some(old) => old.kind = kind,
            None => flow = Some(Flow::new(kind)),
        }
    }
    match &mut flow {
        Some(flow) => flow.set_policy(task, args)?,
        None if !args["testPolicy"].is_null() => {
            return Err(error(
                "test_policy",
                "Set a phased kind before testPolicy".into(),
            ))
        }
        None => {}
    }
    if !args["plan"].is_null() {
        let mut plan: Plan = serde_json::from_value(args["plan"].clone()).map_err(bad)?;
        let flow = flow.as_mut().filter(|flow| flow.kind == Kind::Feature).ok_or_else(|| {
            error("plan_not_used", "Nothing was saved. Only a task of kind feature has a plan. Send kind feature with it, or leave the plan out".into())
        })?;
        let old = flow.plan.as_ref().filter(|old| old.same(&plan));
        plan.approved = old.and_then(|old| old.approved);
        if old.is_none() {
            flow.approval_revision = None;
            if let Some(data) = flow.combined.as_mut() {
                data.replan(task.revision);
            }
            flow.invalidate_checks();
        }
        flow.plan = Some(plan);
    }
    if !args["summary"].is_null() {
        let flow = flow
            .as_mut()
            .filter(|flow| !flow.phases().is_empty())
            .ok_or_else(|| {
                error(
                    "summary_not_used",
                    "Nothing was saved. This task has no phases, so put the result in note".into(),
                )
            })?;
        let mut summary: Summary = serde_json::from_value(args["summary"].clone()).map_err(bad)?;
        summary.test_outcome = Some(flow.outcome(&summary));
        summary.tested_by = flow.tester().map(str::to_owned);
        flow.summary = Some(summary);
    }
    Ok(flow)
}

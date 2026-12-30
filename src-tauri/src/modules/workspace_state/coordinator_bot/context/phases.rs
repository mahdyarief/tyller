//! The rules about the kind of a task, its plan and its phases.

pub(super) const PHASES: &str = r#"## Kinds and phases

Give every new task its kind. feature is anything new and any improvement: Plan, Execute, Review, Test. fix is a bug or a small correction: Execute, Test. risky_fix is a fix that can break other work, lose data or touch security: Execute, Review, Test. question is a question or a study and has no phases. When unsure between feature and fix, choose feature. For an open task without a kind, save it with task_update before its first worker.

A feature starts with its plan. If you need facts first, have a worker study it as its own question task. Save plan in task_create or task_update: goal, parts with their work, worker and files, and verify. Split only what can really be done apart. Tyller shows the plan to the owner, so go on at once and never ask whether it is fine. In the chat give its goal and one short line per part. Only if the receipt has status needs_you, this Space approves plans first: end the turn, and after the answer start the workers or save the changed plan. Without a plan Tyller starts no worker. If the work changes, save the new plan.

Name the phase of each worker with phase, all on the same task: execute for the work, review and test for the checks. A worker that did part of the work never reviews or tests it. Use another worker, with newWorker true if needed. Give a reviewer the plan, the criteria and the actual change, and ask for findings by severity. If a finding must be fixed, give it to the worker that did the part, then test again. Test after the last change. In Full access you may run the tests yourself. Otherwise a worker with phase test does.

The phases move by what happened: a saved plan, a started worker, a report. You cannot set them. Close with summary: what was done, how for each part of the plan, the files, passed and total of the last test run, and what nobody checked. Never report a test number you did not see. If Tyller answers phase_open, do what is missing and close it then. A question closes with its result, checks and limits in note."#;

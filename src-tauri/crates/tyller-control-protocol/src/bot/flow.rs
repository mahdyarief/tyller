//! Kind, plan, phase and closing summary of a task: private to the chat Coordinator.

use serde_json::{Map, Value};

pub const KINDS: [&str; 4] = ["feature", "fix", "risky_fix", "question"];
/// What a worker can be started for. The plan is the Coordinator's own.
pub const PHASES: [&str; 3] = ["execute", "review", "test"];
pub const TEST_POLICIES: [&str; 3] = ["must_pass", "investigation", "not_applicable"];
/// When the host may end the worker that a new one replaces.
pub const SWITCHES: [&str; 2] = ["safe", "now"];
pub const MAX_PARTS: usize = 6;
pub const MAX_FILES: usize = 20;
pub const PLAN: [(&str, usize); 2] = [("goal", 240), ("verify", 240)];
pub const PART: [(&str, usize); 3] = [("work", 160), ("worker", 64), ("files", 160)];
pub const SUMMARY: [(&str, usize); 2] = [("done", 240), ("unchecked", 240)];
pub const HOW: usize = 160;
pub const FILE: usize = 120;

fn bad(problem: String) -> String {
    format!("invalid_params: {problem}")
}

fn text(value: &Value, called: &str, max: usize) -> Result<(), String> {
    let Some(text) = value.as_str().filter(|text| !text.trim().is_empty()) else {
        return Err(bad(format!("{called} is required")));
    };
    let count = text.chars().count();
    if count > max {
        return Err(bad(format!(
            "{called} has {count} characters, the limit is {max}. Shorten only {called} and send the rest unchanged"
        )));
    }
    if text.chars().any(crate::public::agents::forbidden) {
        return Err(bad(format!("{called} must be one line of plain text")));
    }
    Ok(())
}

fn fields(
    value: &Value,
    called: &str,
    texts: &[(&str, usize)],
    more: &[&str],
) -> Result<(), String> {
    let Some(map) = value.as_object() else {
        return Err(bad(format!("{called} must be an object")));
    };
    let known =
        |key: &String| texts.iter().any(|(name, _)| name == key) || more.contains(&key.as_str());
    if let Some(key) = map.keys().find(|key| !known(key)) {
        return Err(bad(format!("unexpected field: {called}.{key}")));
    }
    let mut texts = texts.iter();
    texts.try_for_each(|(name, max)| text(&value[*name], &format!("{called}.{name}"), *max))
}

fn items<'a>(
    value: &'a Value,
    called: &str,
    least: usize,
    most: usize,
) -> Result<&'a [Value], String> {
    let list = value
        .as_array()
        .filter(|list| (least..=most).contains(&list.len()));
    list.map(Vec::as_slice)
        .ok_or_else(|| bad(format!("{called} needs {least} to {most} entries")))
}

fn check(key: &str, value: &Value) -> Result<(), String> {
    let one_of = |words: &[&str]| {
        let known = value.as_str().is_some_and(|word| words.contains(&word));
        known
            .then_some(())
            .ok_or_else(|| bad(format!("{key} must be one of {}", words.join(", "))))
    };
    match key {
        "kind" => one_of(&KINDS),
        "phase" => one_of(&PHASES),
        "switch" => one_of(&SWITCHES),
        "testPolicy" => one_of(&TEST_POLICIES),
        "plan" => {
            fields(value, key, &PLAN, &["parts"])?;
            let parts = items(&value["parts"], "plan.parts", 1, MAX_PARTS)?;
            let mut parts = parts.iter().enumerate();
            parts.try_for_each(|(i, part)| fields(part, &format!("plan.parts[{i}]"), &PART, &[]))
        }
        _ => {
            fields(value, key, &SUMMARY, &["parts", "files", "passed", "total"])?;
            for (name, least, most, max) in
                [("parts", 1, MAX_PARTS, HOW), ("files", 0, MAX_FILES, FILE)]
            {
                let called = format!("summary.{name}");
                for (i, item) in items(&value[name], &called, least, most)?
                    .iter()
                    .enumerate()
                {
                    text(item, &format!("{called}[{i}]"), max)?;
                }
            }
            let count = |name: &str| value[name].as_u64().filter(|n| *n <= u64::from(u32::MAX));
            match (count("passed"), count("total")) {
                (Some(passed), Some(total)) if passed <= total => Ok(()),
                _ => Err(bad("summary.passed and summary.total are the tests that passed and all that ran, 0 and 0 without tests".into())),
            }
        }
    }
}

/// Takes the fields out that only this Coordinator may send, checked.
pub(super) fn take(op: &str, args: &mut Value) -> Result<Map<String, Value>, String> {
    let mut found = Map::new();
    let names: &[&str] = match op {
        "task_create" => &["kind", "plan", "testPolicy"],
        "task_update" => &["kind", "plan", "summary", "testPolicy"],
        "agent_spawn" => &["kind", "phase", "testPolicy", "switch"],
        "agent_assign" => &["kind", "phase", "testPolicy"],
        _ => return Ok(found),
    };
    let Some(map) = args.as_object_mut() else {
        return Ok(found);
    };
    for name in names {
        if let Some(value) = map.remove(*name) {
            check(name, &value)?;
            found.insert((*name).to_owned(), value);
        }
    }
    let has = |key: &str| map.contains_key(key);
    let kind = found.get("kind").and_then(Value::as_str);
    let has_policy = found.contains_key("testPolicy");
    match op {
        "agent_spawn" if found.contains_key("switch") && !(has("task") && has("provider")) => {
            Err(bad("switch needs the task whose worker is replaced and the provider of the new one".into()))
        }
        _ if has_policy && kind == Some("question") => Err(bad("a question has no testPolicy".into())),
        "task_create" | "agent_spawn" | "agent_assign" if has_policy && (kind.is_none() || has("task")) => {
            Err(bad("testPolicy needs a new task with kind feature, fix or risky_fix. For existing work use task_update".into()))
        }
        "task_create" if kind.is_none() && !has("parentTask") => {
            Err(bad(format!("kind is required: {}. Improving something that exists is a feature", KINDS.join(", "))))
        }
        "task_create" | "task_update" if found.contains_key("plan") && kind.is_some_and(|kind| kind != "feature") => {
            Err(bad("plan belongs to kind feature".into()))
        }
        "task_update" if found.contains_key("summary") && map.get("status") != Some(&"done".into()) => {
            Err(bad("summary needs status done".into()))
        }
        "agent_spawn" if kind.is_none() && !has("task") => {
            Err(bad(format!("kind is required without task: {}", KINDS.join(", "))))
        }
        "agent_spawn" | "agent_assign" if kind.is_some() && has("task") => {
            Err(bad("with task, leave out kind. Change it with task_update".into()))
        }
        "agent_spawn" | "agent_assign" if kind == Some("feature") => {
            Err(bad("a feature needs its plan first. Use task_create with kind feature and plan, then start its workers with that task number".into()))
        }
        _ => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use super::super::validate_task;
    use serde_json::{json, Value};

    fn plan() -> Value {
        json!({"goal":"Export as CSV","verify":"Open the file","parts":[
            {"work":"Write the export","worker":"oak","files":"src/export.rs"},
            {"work":"Add the button","worker":"elm","files":"web/Export.tsx"}]})
    }
    fn with(mut args: Value, key: &str, value: Value) -> Value {
        args[key] = value;
        args
    }
    fn refused(op: &str, args: Value, part: &str) {
        let error = validate_task(op, args).unwrap_err();
        assert!(
            error.starts_with("invalid_params") && error.contains(part),
            "{error}"
        );
    }

    #[test]
    fn a_new_task_names_its_kind_and_only_a_feature_has_a_plan() {
        let new = json!({"title":"Export","doneMeans":"It opens","requestId":"r"});
        refused("task_create", new.clone(), "kind is required");
        refused(
            "task_create",
            with(new.clone(), "kind", json!("epic")),
            "feature, fix",
        );
        let feature = with(with(new.clone(), "kind", json!("feature")), "plan", plan());
        assert_eq!(
            validate_task("task_create", feature.clone()).unwrap(),
            feature
        );
        refused(
            "task_create",
            with(feature.clone(), "kind", json!("fix")),
            "kind feature",
        );
        let part = with(new, "parentTask", json!(1));
        assert_eq!(validate_task("task_create", part.clone()).unwrap(), part);
        // Never offered to a terminal.
        assert!(crate::public::agents::validate("task_create", feature).is_err());
    }

    #[test]
    fn test_policy_belongs_to_the_private_task_contract() {
        let new =
            json!({"title":"Inspect","kind":"fix","doneMeans":"Get evidence","requestId":"r"});
        let update = json!({"task":1,"revision":2});
        for policy in super::TEST_POLICIES {
            for (op, args) in [
                ("task_create", new.clone()),
                ("task_update", update.clone()),
            ] {
                let args = with(args, "testPolicy", json!(policy));
                assert_eq!(validate_task(op, args.clone()).unwrap(), args);
                assert!(crate::public::agents::validate(op, args).is_err());
            }
        }
        for bad in [json!("pass"), json!(true), json!(null)] {
            refused(
                "task_update",
                with(update.clone(), "testPolicy", bad),
                "testPolicy",
            );
        }
        let question = with(new, "kind", json!("question"));
        refused(
            "task_create",
            with(question, "testPolicy", json!("must_pass")),
            "testPolicy",
        );
        let worker = json!({"name":"oak","provider":"codex","brief":"Check it","doneMeans":"Find cause","requestId":"r","testPolicy":"investigation","kind":"fix"});
        assert_eq!(
            validate_task("agent_spawn", worker.clone()).unwrap(),
            worker
        );
        refused("agent_spawn", with(worker, "task", json!(1)), "testPolicy");
    }

    #[test]
    fn a_switch_names_its_task_and_its_new_agent() {
        let start = json!({"name":"b","provider":"pi","brief":"x","requestId":"r","task":3});
        for when in super::SWITCHES {
            let args = with(start.clone(), "switch", json!(when));
            assert_eq!(validate_task("agent_spawn", args.clone()).unwrap(), args);
            // Only the chat's Coordinator may ask for it.
            assert!(crate::public::agents::validate("agent_spawn", args.clone()).is_err());
            for missing in ["task", "provider"] {
                let mut args = args.clone();
                args.as_object_mut().unwrap().remove(missing);
                refused("agent_spawn", args, "switch needs");
            }
        }
        for wrong in [json!(true), json!("later"), json!("")] {
            refused(
                "agent_spawn",
                with(start.clone(), "switch", wrong),
                "switch must be",
            );
        }
        let assign = json!({"name":"b","brief":"x","requestId":"r","task":3,"switch":"safe"});
        assert!(validate_task("agent_assign", assign).is_err());
    }

    #[test]
    fn a_plan_names_what_is_missing_or_too_long() {
        let save = |plan| json!({"task":1,"revision":1,"plan":plan});
        assert_eq!(
            validate_task("task_update", save(plan())).unwrap(),
            save(plan())
        );
        refused(
            "task_update",
            save(with(plan(), "parts", json!([]))),
            "plan.parts needs 1 to 6",
        );
        refused(
            "task_update",
            save(with(plan(), "steps", json!(1))),
            "plan.steps",
        );
        let mut long = plan();
        long["parts"][1]["files"] = json!("x".repeat(161));
        refused(
            "task_update",
            save(long),
            "plan.parts[1].files has 161 characters, the limit is 160",
        );
        let mut unnamed = plan();
        unnamed["parts"][0]["worker"] = json!(" ");
        refused(
            "task_update",
            save(unnamed),
            "plan.parts[0].worker is required",
        );
        refused("task_update", json!({"plan":plan()}), "");
    }

    #[test]
    fn a_summary_comes_with_done_and_counts_its_tests() {
        let summary = json!({"done":"Export works","parts":["Wrote it"],"files":["a.rs"],"passed":4,"total":4,"unchecked":"Nothing"});
        let done = json!({"task":1,"revision":1,"status":"done","summary":summary});
        assert_eq!(validate_task("task_update", done.clone()).unwrap(), done);
        refused(
            "task_update",
            with(done.clone(), "status", json!("waiting")),
            "status done",
        );
        for (key, value) in [
            ("total", json!(3)),
            ("passed", json!("all")),
            ("unchecked", json!("")),
            ("parts", json!([])),
            ("files", json!("a.rs")),
        ] {
            refused(
                "task_update",
                with(done.clone(), "summary", with(summary.clone(), key, value)),
                "summary",
            );
        }
        for field in ["testOutcome", "testPolicy"] {
            refused(
                "task_update",
                with(
                    done.clone(),
                    "summary",
                    with(summary.clone(), field, json!("passed")),
                ),
                field,
            );
        }
        let own = with(done, "summary", with(summary, "testedBy", json!("elm")));
        refused("task_update", own, "summary.testedBy");
    }

    #[test]
    fn a_worker_without_a_task_needs_a_kind_and_never_a_feature() {
        let new = json!({"name":"oak","provider":"codex","brief":"Fix it","doneMeans":"It works","requestId":"r"});
        refused("agent_spawn", new.clone(), "kind is required");
        refused(
            "agent_spawn",
            with(new.clone(), "kind", json!("feature")),
            "plan first",
        );
        let fix = with(new.clone(), "kind", json!("fix"));
        assert_eq!(validate_task("agent_spawn", fix.clone()).unwrap(), fix);
        let review = with(with(new, "task", json!(1)), "phase", json!("review"));
        assert_eq!(
            validate_task("agent_spawn", review.clone()).unwrap(),
            review
        );
        refused(
            "agent_spawn",
            with(review.clone(), "phase", json!("plan")),
            "phase must be",
        );
        refused(
            "agent_spawn",
            with(review, "kind", json!("fix")),
            "leave out kind",
        );
    }
}

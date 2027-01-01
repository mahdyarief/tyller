//! A done report says how the work was checked and what it changed.

use super::*;

/// The report as one text, with its parts after the message. A done report
/// without what the Coordinator checks by is refused with what is missing.
pub(in super::super) fn whole(op: &str, args: &Value) -> Result<Value, String> {
    let mut whole = args.clone();
    if op != "task_report" {
        return Ok(whole);
    }
    let said = |key: &str| args[key].as_str().map(str::trim).filter(|t| !t.is_empty());
    let done = args["state"] == "done";
    if done {
        let missing: Vec<&str> = ["verified", "files"]
            .into_iter()
            .filter(|key| said(key).is_none())
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "incomplete_report:{}",
                json!({"missing":missing,"advice":"Nothing was reported. Send the same report \
                    again with what is missing: verified is how you checked each part of what done \
                    means, files is the files you changed, or none. Add unchecked for what you \
                    did not check. On the command line: --verified, --files and --unchecked."})
            ));
        }
    }
    let Some(message) = args["message"].as_str() else {
        return Ok(whole);
    };
    let mut text = message.to_owned();
    if let Some(result) = said("reviewResult") {
        text.push_str(&format!("\nReview: {result}"));
    }
    if let Some((passed, total)) = args["passed"].as_u64().zip(args["total"].as_u64()) {
        text.push_str(&format!("\nTests passed: {passed}/{total}"));
    }
    for (key, label) in [
        ("verified", "Checked"),
        ("unchecked", "Not checked"),
        ("files", "Files changed"),
    ] {
        match said(key) {
            Some(part) => text.push_str(&format!("\n{label}: {part}")),
            None if done => text.push_str(&format!("\n{label}: not said")),
            None => {}
        }
    }
    whole["message"] = json!(text);
    Ok(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_done_report_without_its_parts_is_refused_with_what_is_missing() {
        let missing = |args: Value| {
            let error = whole("task_report", &args).err()?;
            let told = error.strip_prefix("incomplete_report:")?.to_owned();
            let told: Value = serde_json::from_str(&told).unwrap();
            assert!(told["advice"].as_str().unwrap().contains("--verified"));
            Some(told["missing"].clone())
        };
        let done = |more: Value| {
            let mut args = json!({"message":"Fixed","state":"done"});
            args.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            args
        };
        assert_eq!(missing(done(json!({}))), Some(json!(["verified", "files"])));
        assert_eq!(
            missing(done(json!({"verified":"Ran it","files":" "}))),
            Some(json!(["files"]))
        );
        let full = done(json!({"verified":"Ran it","files":"none"}));
        assert_eq!(missing(full), None);
        for state in ["progress", "question", "failed"] {
            assert_eq!(missing(json!({"message":"m","state":state})), None);
        }
        assert_eq!(missing(json!({"message":"m"})), None);
    }

    #[test]
    fn the_parts_stand_after_the_message_and_a_gap_is_named() {
        let text = |args: Value| whole("task_report", &args).unwrap()["message"].clone();
        assert_eq!(
            text(json!({"message":"Fixed","state":"done","verified":"Ran it","files":"a.rs"})),
            "Fixed\nChecked: Ran it\nNot checked: not said\nFiles changed: a.rs"
        );
        assert_eq!(text(json!({"message":"Half way"})), "Half way");
        let inbox = json!({});
        assert_eq!(whole("task_inbox", &inbox).unwrap(), inbox);
    }
}

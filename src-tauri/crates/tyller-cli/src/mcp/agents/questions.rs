use super::*;
pub(super) fn report_state() -> Value {
    json!({
        "type": "string",
        "enum": ["progress", "question", "done", "failed"],
        "description": "progress (default), question when you need an answer, done when you finished, or failed when you cannot go on.",
    })
}

pub(super) fn revision() -> Value {
    json!({ "type": "integer", "minimum": 0, "maximum": 4294967295u32 })
}

#[cfg(test)]
#[test]
fn directed_question_matches_cli_and_rejects_invalid_choices() {
    use tyller_control_protocol::public::agents::validate;

    let words = [
        "task",
        "report",
        "--message",
        "Which?",
        "--state",
        "question",
        "--recipient",
        "coordinator",
        "--choices",
        r#"["A","B"]"#,
        "--suggested-index",
        "1",
    ]
    .map(str::to_owned);
    let crate::agent_cli::Parsed::Call(_, args) = crate::agent_cli::parse(&words).unwrap() else {
        panic!()
    };
    assert_eq!(args["suggestedIndex"], 1);
    assert_eq!(args["choices"], json!(["A", "B"]));
    assert_eq!(validate("task_report", args.clone()).unwrap(), args);
    for bad in [
        json!([]),
        json!([""]),
        json!(["X"]),
        json!(["A", "B", "C", "D", "E"]),
        json!(["A", "x".repeat(81)]),
    ] {
        let mut input = args.clone();
        input["choices"] = bad;
        assert!(validate("task_report", input).is_err());
    }
    let mut wrong = args;
    wrong["state"] = json!("progress");
    assert!(validate("task_report", wrong).is_err());
}
